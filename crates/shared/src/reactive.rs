//! Settings and per-display input state for mouse- and audio-reactive wallpapers.
//!
//! The daemon and Studio's preview both feed this with pointer samples and
//! audio analysis, and send the result to shaders as one uniform block. The
//! matching WGSL declaration is in `assets/shaders/reactive/common.wgsl`.

use serde::{Deserialize, Serialize};

pub const BANDS: usize = 16;
const CLICKS: usize = 4;
const TRAIL: usize = 8;
/// Number of `f32` values in the reactive uniform block (22 `vec4f`).
pub const REACTIVE_FLOATS: usize = 88;
/// Size of the reactive uniform block in bytes.
pub const REACTIVE_BYTES: u64 = REACTIVE_FLOATS as u64 * 4;

/// Age given to clicks and trail points that never happened.
const LONG_AGO: f32 = 1000.0;
/// Shader clocks run forwards, then backwards, over this many seconds. They stay
/// small enough for smooth `f32` motion and never jump.
const CLOCK_SPAN: f64 = 14_400.0;
/// Longest step to animate at once, so a paused wallpaper resumes where it was.
const MAX_STEP: f32 = 0.1;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Focus {
    Bass,
    #[default]
    Balanced,
    Treble,
}

impl Focus {
    pub const ALL: [Self; 3] = [Self::Bass, Self::Balanced, Self::Treble];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bass => "Bass",
            Self::Balanced => "Balanced",
            Self::Treble => "Treble",
        }
    }

    /// Gain for a position in the spectrum, from 0 (lowest) to 1 (highest).
    fn gain(self, position: f32) -> f32 {
        match self {
            Self::Bass => 1.35 - 0.95 * position,
            Self::Balanced => 1.0,
            Self::Treble => 0.4 + 0.95 * position,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Quality {
    #[default]
    Auto,
    Eco,
    Balanced,
    High,
}

impl Quality {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Eco, Self::Balanced, Self::High];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Eco => "Eco",
            Self::Balanced => "Balanced",
            Self::High => "High",
        }
    }

    /// Share of the normal render size and detail to use. Auto follows the
    /// governor's `automatic` value.
    pub fn detail(self, automatic: f32) -> f32 {
        match self {
            Self::Auto => automatic.clamp(0.5, 1.0),
            Self::Eco => 0.5,
            Self::Balanced => 0.75,
            Self::High => 1.0,
        }
    }
}

/// Reactive settings of one wallpaper.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Effects {
    pub mouse: bool,
    pub clicks: bool,
    pub mouse_strength: f32,
    /// Audio also needs the global `Config::audio_reactive` switch.
    pub audio: bool,
    pub sensitivity: f32,
    pub smoothing: f32,
    pub focus: Focus,
    pub strength: f32,
    pub particles: f32,
    pub speed: f32,
    pub quality: Quality,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            mouse: true,
            clicks: true,
            mouse_strength: 1.0,
            audio: true,
            sensitivity: 1.0,
            smoothing: 0.35,
            focus: Focus::Balanced,
            strength: 1.0,
            particles: 1.0,
            speed: 1.0,
            quality: Quality::Auto,
        }
    }
}

impl Effects {
    /// Replace values that are out of range or not finite.
    pub fn sanitized(mut self) -> Self {
        let fallback = Self::default();
        let clean = |value: f32, low: f32, high: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                fallback
            }
        };
        self.mouse_strength = clean(self.mouse_strength, 0.0, 2.0, fallback.mouse_strength);
        self.sensitivity = clean(self.sensitivity, 0.0, 2.0, fallback.sensitivity);
        self.smoothing = clean(self.smoothing, 0.0, 1.0, fallback.smoothing);
        self.strength = clean(self.strength, 0.0, 2.0, fallback.strength);
        self.particles = clean(self.particles, 0.0, 2.0, fallback.particles);
        self.speed = clean(self.speed, 0.1, 3.0, fallback.speed);
        self
    }
}

/// One audio analysis result. All levels are 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioFrame {
    pub bands: [f32; BANDS],
    pub loudness: f32,
    /// Beats counted since capture started; a change means a new beat.
    pub beats: u32,
}

impl AudioFrame {
    /// Made-up music, so previews move without listening to anything.
    pub fn demo(seconds: f32) -> Self {
        let beat = seconds * 1.9;
        let kick = (-(beat.fract()) * 5.0).exp();
        let hat = (-((beat * 2.0 + 0.5).fract()) * 7.0).exp();
        Self {
            bands: std::array::from_fn(|index| {
                let position = index as f32 / (BANDS - 1) as f32;
                let sway = 0.5
                    + 0.5
                        * (seconds * (1.1 + position * 2.3) + index as f32 * 1.7).sin()
                        * (seconds * 0.7 + index as f32).cos();
                let hit = kick * (1.0 - position).powi(3) + hat * position * position * 0.7;
                (sway * 0.42 * (1.1 - 0.5 * position) + hit * 0.75).clamp(0.0, 1.0)
            }),
            loudness: 0.45 + 0.3 * kick,
            beats: beat as u32,
        }
    }
}

/// Convert a physical screen position to 0..1 within a display. Displays left
/// of or above the primary one have a negative origin.
pub fn display_position(point: [i32; 2], origin: [i32; 2], size: [u32; 2]) -> ([f32; 2], bool) {
    let mut inside = true;
    let position = std::array::from_fn(|axis| {
        let offset = i64::from(point[axis]) - i64::from(origin[axis]);
        inside &= offset >= 0 && offset < i64::from(size[axis]);
        offset as f32 / size[axis].max(1) as f32
    });
    (position, inside)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PointerSample {
    /// 0..1 across and down the display.
    pub position: [f32; 2],
    /// Whether the pointer is on this display's visible desktop.
    pub active: bool,
    pub pressed: bool,
}

/// Exponential approach factor for a time constant, independent of frame rate.
fn ease(step: f32, time: f32) -> f32 {
    1.0 - (-step / time.max(0.001)).exp()
}

/// Animated input state of one display.
pub struct Reactive {
    pointer: [f32; 2],
    velocity: [f32; 2],
    presence: f32,
    idle: f32,
    press: f32,
    was_pressed: bool,
    clicks: [[f32; 4]; CLICKS],
    next_click: usize,
    trail: [[f32; 4]; TRAIL],
    since_trail: f32,
    bands: [f32; BANDS],
    loudness: f32,
    beats: Option<u32>,
    since_beat: f32,
    time: f64,
    flow: f64,
}

impl Default for Reactive {
    fn default() -> Self {
        Self {
            pointer: [0.5; 2],
            velocity: [0.0; 2],
            presence: 0.0,
            idle: LONG_AGO,
            press: 0.0,
            was_pressed: false,
            clicks: [[0.5, 0.5, LONG_AGO, 0.0]; CLICKS],
            next_click: 0,
            trail: [[0.5, 0.5, LONG_AGO, 0.0]; TRAIL],
            since_trail: 0.0,
            bands: [0.0; BANDS],
            loudness: 0.0,
            beats: None,
            since_beat: LONG_AGO,
            time: 0.0,
            flow: 0.0,
        }
    }
}

impl Reactive {
    /// Advance by `step` seconds. `None` means that input is switched off.
    pub fn advance(
        &mut self,
        step: f32,
        pointer: Option<PointerSample>,
        audio: Option<&AudioFrame>,
        effects: &Effects,
        speed: f32,
    ) {
        let step = if step.is_finite() {
            step.clamp(0.0, MAX_STEP)
        } else {
            0.0
        };
        self.advance_pointer(step, pointer.unwrap_or_default(), effects);
        self.advance_audio(step, audio, effects);
        let step = f64::from(step * speed);
        self.time += step;
        self.flow += step * f64::from(1.0 + 1.6 * self.loudness * effects.strength);
    }

    fn advance_pointer(&mut self, step: f32, sample: PointerSample, effects: &Effects) {
        let ages = self.clicks.iter_mut().chain(&mut self.trail);
        ages.for_each(|entry| entry[2] = (entry[2] + step).min(LONG_AGO));
        self.idle = (self.idle + step).min(LONG_AGO);
        self.since_trail += step;

        let previous = self.pointer;
        if sample.active {
            if self.presence < 0.02 {
                // Appear where the pointer is instead of sweeping across.
                self.pointer = sample.position;
            } else {
                let distance = (sample.position[0] - self.pointer[0])
                    .abs()
                    .max((sample.position[1] - self.pointer[1]).abs());
                if distance > 0.002 {
                    self.idle = 0.0;
                }
                for (value, target) in self.pointer.iter_mut().zip(sample.position) {
                    *value += (target - *value) * ease(step, 0.07);
                }
            }
        }
        if step > 0.0 {
            for axis in 0..2 {
                let measured = if self.presence < 0.02 {
                    0.0
                } else {
                    ((self.pointer[axis] - previous[axis]) / step).clamp(-4.0, 4.0)
                };
                self.velocity[axis] += (measured - self.velocity[axis]) * ease(step, 0.12);
            }
        }
        self.presence += (f32::from(sample.active) - self.presence) * ease(step, 0.25);
        if !sample.active && self.presence < 0.001 {
            self.presence = 0.0;
        }

        let pressed = sample.active && sample.pressed && effects.clicks;
        if pressed && !self.was_pressed {
            self.clicks[self.next_click] = [sample.position[0], sample.position[1], 0.0, 1.0];
            self.next_click = (self.next_click + 1) % CLICKS;
            self.idle = 0.0;
        }
        // Track the button everywhere, so dragging onto the desktop is no click.
        self.was_pressed = sample.pressed;
        self.press += (f32::from(pressed) - self.press) * ease(step, 0.09);

        let speed = self.speed();
        if sample.active && speed > 0.03 && self.since_trail >= 0.06 {
            self.trail.rotate_right(1);
            self.trail[0] = [self.pointer[0], self.pointer[1], 0.0, speed.min(2.0)];
            self.since_trail = 0.0;
        }
    }

    fn advance_audio(&mut self, step: f32, audio: Option<&AudioFrame>, effects: &Effects) {
        let silent = AudioFrame::default();
        let frame = audio.unwrap_or(&silent);
        let release = 0.07 + 0.9 * effects.smoothing;
        let follow = |value: &mut f32, target: f32| {
            let target = if target.is_finite() {
                target.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let time = if target > *value { 0.03 } else { release };
            *value += (target - *value) * ease(step, time);
            // Settle on exactly zero so silence looks like no audio at all.
            if target == 0.0 && *value < 0.002 {
                *value = 0.0;
            }
        };
        for (index, value) in self.bands.iter_mut().enumerate() {
            let position = index as f32 / (BANDS - 1) as f32;
            let gain = effects.sensitivity * effects.focus.gain(position);
            follow(value, frame.bands[index] * gain);
        }
        follow(&mut self.loudness, frame.loudness * effects.sensitivity);
        self.since_beat = (self.since_beat + step).min(LONG_AGO);
        if audio.is_some() {
            if self.beats.is_some_and(|beats| beats != frame.beats) {
                self.since_beat = 0.0;
            }
            self.beats = Some(frame.beats);
        } else {
            self.beats = None;
        }
    }

    fn speed(&self) -> f32 {
        self.velocity[0].hypot(self.velocity[1])
    }

    /// Whether the pointer was used recently enough to deserve smoother motion.
    pub fn pointer_moving(&self) -> bool {
        self.presence > 0.0 && self.idle < 1.5
    }

    /// Base and music-driven shader time in seconds.
    pub fn clocks(&self) -> [f32; 2] {
        [self.time, self.flow].map(fold_clock)
    }

    pub fn uniforms(&self, effects: &Effects, detail: f32) -> [f32; REACTIVE_FLOATS] {
        let mut data = [0.0; REACTIVE_FLOATS];
        let mut rows = data.chunks_exact_mut(4);
        let mut push = |row: [f32; 4]| {
            if let Some(slot) = rows.next() {
                slot.copy_from_slice(&row);
            }
        };
        let average = |range: std::ops::Range<usize>| {
            let count = range.len() as f32;
            self.bands[range].iter().sum::<f32>() / count
        };
        let beat = if self.since_beat < 3.0 {
            (-self.since_beat * 4.5).exp() * effects.sensitivity.min(1.0)
        } else {
            0.0
        };
        push([
            self.pointer[0],
            self.pointer[1],
            self.velocity[0],
            self.velocity[1],
        ]);
        push([self.presence, self.speed(), self.idle, self.press]);
        self.clicks.into_iter().for_each(&mut push);
        self.trail.into_iter().for_each(&mut push);
        push([
            beat,
            self.since_beat,
            self.loudness,
            f32::from(self.loudness == 0.0),
        ]);
        for bands in self.bands.chunks_exact(4) {
            push([bands[0], bands[1], bands[2], bands[3]]);
        }
        push([
            effects.strength,
            effects.particles,
            effects.mouse_strength,
            detail,
        ]);
        push([average(0..4), average(4..10), average(10..16), 0.0]);
        let [time, flow] = self.clocks();
        push([time, flow, 0.0, 0.0]);
        data
    }

    /// A lively still for library thumbnails.
    pub fn showcase(effects: &Effects) -> Self {
        let mut state = Self::default();
        state.time = 40.0;
        state.flow = 40.0;
        for index in 0..48 {
            let seconds = index as f32 / 30.0;
            let sample = PointerSample {
                position: [
                    0.40 + 0.24 * (seconds / 1.6),
                    0.60 - 0.10 * (seconds * 2.0).sin(),
                ],
                active: true,
                pressed: index == 28,
            };
            let audio = AudioFrame::demo(seconds);
            state.advance(1.0 / 30.0, Some(sample), Some(&audio), effects, 1.0);
        }
        state
    }
}

/// Keep a running clock small enough for smooth `f32` motion, without jumps.
pub fn fold_clock(seconds: f64) -> f32 {
    let phase = seconds.rem_euclid(CLOCK_SPAN * 2.0);
    (if phase > CLOCK_SPAN {
        CLOCK_SPAN * 2.0 - phase
    } else {
        phase
    }) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 30.0;

    fn at(x: f32, y: f32, pressed: bool) -> Option<PointerSample> {
        Some(PointerSample {
            position: [x, y],
            active: true,
            pressed,
        })
    }

    #[test]
    fn positions_map_across_displays() {
        let size = [2560, 1440];
        assert_eq!(
            display_position([-1280, -720], [-2560, -1440], size),
            ([0.5, 0.5], true)
        );
        assert_eq!(
            display_position([-2560, -1440], [-2560, -1440], size),
            ([0.0, 0.0], true)
        );
        // The first pixel right of a display belongs to its neighbour.
        assert!(!display_position([0, -720], [-2560, -1440], size).1);
        assert!(display_position([0, 0], [0, 0], [1920, 1080]).1);
        assert!(!display_position([-1, 10], [0, 0], [1920, 1080]).1);
        // One wallpaper spanning a 4K display left of a 1080p one.
        let (position, inside) = display_position([960, 540], [-3840, 0], [5760, 2160]);
        assert!(inside && (position[0] - 4800.0 / 5760.0).abs() < 1e-6);
        assert!(display_position([i32::MAX, 0], [i32::MIN, 0], [0, 0]).0[0].is_finite());
    }

    #[test]
    fn effects_correct_bad_values_and_fill_missing_ones() {
        let effects: Effects =
            serde_json::from_str(r#"{"mouse":false,"speed":99.0,"quality":"Eco"}"#).unwrap();
        let effects = Effects {
            sensitivity: f32::NAN,
            ..effects
        }
        .sanitized();
        assert!(!effects.mouse && effects.clicks);
        assert_eq!(effects.speed, 3.0);
        assert_eq!(effects.sensitivity, 1.0);
        assert_eq!(effects.quality, Quality::Eco);
        assert_eq!(Effects::default().sanitized(), Effects::default());
    }

    #[test]
    fn one_press_is_one_click_and_drags_from_apps_are_none() {
        let effects = Effects::default();
        let mut state = Reactive::default();
        for pressed in [false, true, true, true, false] {
            state.advance(FRAME, at(0.25, 0.75, pressed), None, &effects, 1.0);
        }
        let clicks = |state: &Reactive| state.clicks.iter().filter(|c| c[3] > 0.0).count();
        assert_eq!(clicks(&state), 1);
        assert_eq!(state.clicks[0][..2], [0.25, 0.75]);
        let over_app = PointerSample {
            pressed: true,
            ..Default::default()
        };
        state.advance(FRAME, Some(over_app), None, &effects, 1.0);
        state.advance(FRAME, at(0.5, 0.5, true), None, &effects, 1.0);
        assert_eq!(clicks(&state), 1);

        let mut quiet = Reactive::default();
        let no_clicks = Effects {
            clicks: false,
            ..effects
        };
        quiet.advance(FRAME, at(0.5, 0.5, true), None, &no_clicks, 1.0);
        assert_eq!(clicks(&quiet), 0);
    }

    #[test]
    fn pointer_appears_in_place_follows_and_fades() {
        let effects = Effects::default();
        let mut state = Reactive::default();
        state.advance(FRAME, at(0.9, 0.1, false), None, &effects, 1.0);
        assert_eq!(state.pointer, [0.9, 0.1]);
        for index in 0..30 {
            let x = 0.9 - index as f32 * 0.02;
            state.advance(FRAME, at(x, 0.1, false), None, &effects, 1.0);
        }
        assert!(state.pointer_moving() && state.velocity[0] < -0.2);
        assert!(state.trail.iter().filter(|p| p[2] < 1.0).count() >= 4);
        for _ in 0..120 {
            state.advance(FRAME, None, None, &effects, 1.0);
        }
        assert!(!state.pointer_moving());
        assert_eq!(state.presence, 0.0);
    }

    #[test]
    fn audio_rises_settles_on_zero_and_reports_beats() {
        let effects = Effects::default();
        let mut state = Reactive::default();
        let mut frame = AudioFrame {
            bands: [0.8; BANDS],
            loudness: 0.6,
            beats: 4,
        };
        state.advance(FRAME, None, Some(&frame), &effects, 1.0);
        // Joining in the middle of a song is not a beat.
        assert_eq!(state.since_beat, LONG_AGO);
        frame.beats = 5;
        state.advance(FRAME, None, Some(&frame), &effects, 1.0);
        assert_eq!(state.since_beat, 0.0);
        assert!(state.bands[0] > 0.6);
        for _ in 0..300 {
            state.advance(FRAME, None, Some(&AudioFrame::default()), &effects, 1.0);
        }
        assert_eq!(state.bands, [0.0; BANDS]);
        assert_eq!(state.loudness, 0.0);
        frame.bands = [f32::NAN; BANDS];
        frame.loudness = f32::INFINITY;
        state.advance(FRAME, None, Some(&frame), &effects, 1.0);
        assert!(state.uniforms(&effects, 1.0).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn clocks_never_jump() {
        let effects = Effects::default();
        let mut state = Reactive {
            time: CLOCK_SPAN - 0.5,
            flow: CLOCK_SPAN * 2.0 - 0.5,
            ..Default::default()
        };
        let mut last = state.clocks();
        for index in 0..60 {
            let speed = if index < 30 { 0.1 } else { 3.0 };
            state.advance(FRAME, None, None, &effects, speed);
            let now = state.clocks();
            assert!((0..2).all(|i| (now[i] - last[i]).abs() < 0.11));
            last = now;
        }
        // Waking after a long pause continues from the same place.
        state.advance(3600.0, None, None, &effects, 1.0);
        assert!((state.clocks()[0] - last[0]).abs() < 0.11);
    }

    #[test]
    fn block_layout_matches_the_shader_declaration() {
        let source = include_str!("../../../assets/shaders/reactive/common.wgsl");
        let body = source
            .split_once("struct Reactive {")
            .and_then(|(_, rest)| rest.split_once('}'))
            .unwrap()
            .0;
        let rows: usize = body
            .lines()
            .filter_map(|line| line.split("//").next()?.trim().split_once(": "))
            .map(|(_, kind)| match kind.trim_end_matches(',') {
                "vec4f" => 1,
                "array<vec4f, 4>" => 4,
                "array<vec4f, 8>" => 8,
                other => panic!("unexpected field type {other}"),
            })
            .sum();
        assert_eq!(rows * 4, REACTIVE_FLOATS);

        let state = Reactive {
            flow: 7.0,
            ..Default::default()
        };
        let effects = Effects {
            particles: 1.5,
            ..Default::default()
        };
        let data = state.uniforms(&effects, 0.75);
        assert_eq!(data[19 * 4 + 1], 1.5);
        assert_eq!(data[19 * 4 + 3], 0.75);
        assert_eq!(data[21 * 4 + 1], 7.0);
    }
}
