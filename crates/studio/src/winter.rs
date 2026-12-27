//! Winter decorations: falling snow, snow resting on panels, a snowman and a
//! snowbank. Everything here only paints. Nothing takes part in layout or input.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Id, Mesh, Painter, Pos2, Rect, Ui, pos2, vec2};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetWindowRect, IsIconic, IsWindowVisible, SPI_GETCLIENTAREAANIMATION,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WindowFromPoint,
    },
};
use windows::core::BOOL;

use crate::art::{Art, paint};

const CREST: Color32 = Color32::from_rgb(255, 255, 255);
const BODY: Color32 = Color32::from_rgb(244, 240, 255);
const SHADE: Color32 = Color32::from_rgb(200, 189, 226);
/// Frame time while Studio has the focus, and while it is only visible.
const FOCUSED: Duration = Duration::from_millis(33);
const BACKGROUND: Duration = Duration::from_millis(66);
/// Snow on the panels grows to its full depth over this many seconds.
const SETTLE_SECONDS: f32 = 12.0;

/// How deep the snow on panels is now; 0 while the effects are off.
#[derive(Clone, Copy, Default)]
struct Settled(f32);

pub struct Winter {
    window: isize,
    enabled: bool,
    /// Windows is set to show no animations.
    pub reduced_motion: bool,
    visible: bool,
    checked: Option<Instant>,
    ticked: Option<Instant>,
    clock: f32,
}

impl Winter {
    pub fn new(window: isize) -> Self {
        Self {
            window,
            enabled: false,
            reduced_motion: false,
            visible: true,
            checked: None,
            ticked: None,
            clock: 0.0,
        }
    }

    /// Call once per frame, before anything is painted.
    pub fn begin(&mut self, ctx: &Context, enabled: bool) {
        self.enabled = enabled;
        if enabled
            && self
                .checked
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
        {
            self.checked = Some(Instant::now());
            self.reduced_motion = !window_animations();
            self.visible = window_visible(self.window);
        }
        let now = Instant::now();
        if self.animating() {
            // A long gap means Studio was paused; continue where the snow was.
            let step = self.ticked.map_or(0.0, |at| (now - at).as_secs_f32());
            self.clock += step.min(0.1);
        }
        self.ticked = Some(now);
        let depth = match (enabled, self.reduced_motion) {
            (false, _) => 0.0,
            (true, true) => 1.0,
            (true, false) => 0.45 + 0.55 * ease(self.clock / SETTLE_SECONDS),
        };
        ctx.data_mut(|data| data.insert_temp(Id::NULL, Settled(depth)));
    }

    /// Ask for the next frame of falling snow, but only if somebody can see it.
    pub fn schedule(&self, ctx: &Context) {
        if self.animating() {
            let focused = ctx.input(|input| input.focused);
            ctx.request_repaint_after(if focused { FOCUSED } else { BACKGROUND });
        }
    }

    fn animating(&self) -> bool {
        self.enabled && self.visible && !self.reduced_motion
    }

    /// Snow behind the panels.
    pub fn far_snow(&self, painter: &Painter, area: Rect) {
        self.flakes(painter, area, 0, 110.0, 0.55..1.5, 150);
    }

    /// A few larger flakes in front, faint enough to read through.
    pub fn near_snow(&self, painter: &Painter, area: Rect) {
        self.flakes(painter, area, 1000, 26.0, 1.2..2.1, 120);
    }

    fn flakes(
        &self,
        painter: &Painter,
        area: Rect,
        salt: u32,
        amount: f32,
        radius: std::ops::Range<f32>,
        alpha: u8,
    ) {
        if !self.enabled || self.reduced_motion {
            return;
        }
        // The amounts are for the default window; keep the density when it changes.
        let amount = amount * (area.area() / (1120.0 * 680.0)).clamp(0.2, 3.0);
        for index in 0..amount as u32 {
            let random = |channel: u32| hash(salt + index, channel);
            // Larger flakes are nearer, so they also fall faster and look brighter.
            let depth = random(0);
            let size = radius.start + (radius.end - radius.start) * depth;
            let speed = 11.0 + 20.0 * depth + 5.0 * random(1);
            let height = area.height() + 12.0;
            let y = (random(2) * height + self.clock * speed) % height;
            let sway = (self.clock * (0.25 + 0.5 * random(3)) + random(4) * 6.28).sin();
            let x = random(5) * area.width() + sway * (6.0 + 12.0 * random(6));
            let color = Color32::from_white_alpha((alpha as f32 * (0.35 + 0.65 * depth)) as u8);
            painter.circle_filled(area.min + vec2(x, y - 6.0), size, color);
        }
    }

    /// A low snowbank inside the bottom edge of the window.
    pub fn snowbank(&self, painter: &Painter, area: Rect) {
        if !self.enabled {
            return;
        }
        let columns = columns(area.width(), 9.0);
        let crest = |x: f32| {
            let t = x / area.width().max(1.0);
            // Higher in the corners, like snow blown against a wall.
            let corner = (1.0 - t * 5.0).max(0.0).powi(2) + (t * 5.0 - 4.0).max(0.0).powi(2);
            let height =
                10.5 + 3.4 * drift(x * 0.011, 3) + 1.4 * drift(x * 0.034, 9) + 8.0 * corner;
            pos2(area.left() + x, area.bottom() - height)
        };
        let points = (0..=columns).map(|i| crest(area.width() * i as f32 / columns as f32));
        let rows = points.map(|top| {
            let bottom = pos2(top.x, area.bottom());
            [
                (top - vec2(0.0, 7.0), Color32::TRANSPARENT),
                (top - vec2(0.0, 0.8), Color32::from_black_alpha(70)),
                (top, CREST),
                (top.lerp(bottom, 0.4), BODY),
                (bottom, SHADE),
            ]
        });
        painter.add(egui::Shape::mesh(strip(rows)));
    }
}

/// Snow resting on the top edge of a panel with this corner radius. `depth` is
/// the height of a typical mound, and `seed` keeps neighbours from matching.
pub fn cap(ui: &Ui, panel: Rect, radius: f32, depth: f32, seed: u32) {
    let settled = settled(ui.ctx());
    if settled == 0.0 || panel.width() < 24.0 || !ui.is_rect_visible(panel.expand(depth)) {
        return;
    }
    // Snow rises above the panel. Let it leave a scroll area only while the
    // panel's own top edge is still inside.
    let mut clip = ui.clip_rect();
    if panel.top() >= clip.top() - 1.0 {
        clip.min.y -= depth * 2.0;
    }
    let depth = depth * settled;
    // End on the rounded corners, not at the bottom of them.
    let inset = radius * 0.3;
    let length = panel.width() - 2.0 * inset;
    let columns = columns(length, 3.5);
    let outline = (0..=columns).map(|i| {
        let x = inset + length * i as f32 / columns as f32;
        let side = x.min(panel.width() - x);
        let corner = (radius - side).max(0.0);
        let edge = panel.top() + radius - (radius * radius - corner * corner).max(0.0).sqrt();
        // Rounded ends instead of a cut-off strip.
        let taper = ((side - inset).max(0.0) / (depth * 1.4 + 2.0))
            .min(1.0)
            .sqrt();
        let (above, below) = profile(x, panel.width(), seed);
        (
            pos2(panel.left() + x, edge - depth * above * taper),
            pos2(panel.left() + x, edge + (1.0 + depth * below) * taper),
        )
    });
    let rows = outline.map(|(top, bottom)| {
        [
            (top - vec2(0.0, 0.8), Color32::TRANSPARENT),
            (top, CREST),
            (top.lerp(bottom, 0.45), BODY),
            (bottom, SHADE),
            (bottom + vec2(0.0, 0.6), Color32::from_black_alpha(105)),
            (bottom + vec2(0.0, 5.0), Color32::TRANSPARENT),
        ]
    });
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(clip);
    painter.add(egui::Shape::mesh(strip(rows)));
}

/// The snowman, standing in the snow on top of a panel.
pub fn snowman(ui: &Ui, panel: Rect, x: f32) {
    if settled(ui.ctx()) == 0.0 {
        return;
    }
    // The artwork is 180 × 230 and its body ends 197 from the top.
    let size = vec2(180.0, 230.0) * 0.185;
    let feet = size.y * 197.0 / 230.0;
    let at = pos2(x - size.x * 0.5, panel.top() - feet - 1.5);
    paint(ui, Art::Snowman, Rect::from_min_size(at, size), 0);
}

fn settled(ctx: &Context) -> f32 {
    ctx.data(|data| data.get_temp::<Settled>(Id::NULL))
        .unwrap_or_default()
        .0
}

/// Snow height above and below the panel edge, as a share of the depth.
fn profile(x: f32, width: f32, seed: u32) -> (f32, f32) {
    let shift = hash(seed, 0) * 900.0;
    let mut above =
        0.42 + 0.13 * drift((x + shift) * 0.045, 1) + 0.06 * drift((x + shift) * 0.13, 5);
    // A few soft mounds at uneven distances.
    let mounds = (width / 110.0).ceil().max(1.0);
    for index in 0..mounds as u32 {
        let center = (index as f32 + 0.15 + 0.7 * hash(seed, 10 + index)) / mounds * width;
        let spread = 13.0 + 20.0 * hash(seed, 40 + index);
        let distance = (x - center) / spread;
        above += (0.3 + 0.55 * hash(seed, 70 + index)) * (-distance * distance).exp();
    }
    let below = 0.24 + 0.16 * drift((x + shift) * 0.06, 7) + 0.07 * drift((x + shift) * 0.19, 2);
    (above.max(0.18), below.max(0.04))
}

fn columns(width: f32, spacing: f32) -> u32 {
    ((width / spacing).ceil() as u32).clamp(8, 480)
}

/// A mesh from columns of coloured points, listed from top to bottom.
fn strip<const ROWS: usize>(columns: impl Iterator<Item = [(Pos2, Color32); ROWS]>) -> Mesh {
    let mut mesh = Mesh::default();
    for (index, column) in columns.enumerate() {
        for (at, color) in column {
            mesh.colored_vertex(at, color);
        }
        if index > 0 {
            let start = ((index - 1) * ROWS) as u32;
            for row in start..start + ROWS as u32 - 1 {
                let next = row + ROWS as u32;
                mesh.add_triangle(row, next, row + 1);
                mesh.add_triangle(next, next + 1, row + 1);
            }
        }
    }
    mesh
}

/// Smooth, irregular values between -1 and 1.
fn drift(x: f32, seed: u32) -> f32 {
    let phase = seed as f32 * 1.7;
    ((x + phase).sin() + (x * 1.73 + phase * 2.1).sin() + (x * 0.61 + phase * 0.7).sin()) / 3.0
}

fn ease(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

/// A fixed random value from 0 up to 1.
fn hash(value: u32, channel: u32) -> f32 {
    let mut x = value.wrapping_mul(0x9E37_79B1) ^ channel.wrapping_mul(0x85EB_CA77) ^ 0x5bd1_e995;
    x = (x ^ (x >> 15)).wrapping_mul(0x2C1B_3C6D);
    x = (x ^ (x >> 12)).wrapping_mul(0x297A_2D39);
    ((x ^ (x >> 15)) >> 8) as f32 / 16_777_216.0
}

/// The "Animation effects" switch in Windows accessibility settings.
fn window_animations() -> bool {
    let mut enabled = BOOL(1);
    // SAFETY: This query writes one BOOL, which outlives the call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || enabled.as_bool()
}

/// Whether any part of the window can be seen: not minimized, not on another
/// virtual desktop, and not completely behind other windows.
fn window_visible(window: isize) -> bool {
    if window == 0 {
        return true;
    }
    let hwnd = HWND(window as *mut _);
    // SAFETY: These calls only read window state and accept a stale handle.
    // Every output lives on this stack.
    unsafe {
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4).is_ok()
            && cloaked != 0
        {
            return false;
        }
        let mut bounds = RECT::default();
        if GetWindowRect(hwnd, &mut bounds).is_err() {
            return true;
        }
        const STEPS: i32 = 6;
        (0..STEPS * STEPS).any(|index| {
            let along =
                |from: i32, to: i32, step: i32| from + (to - from) * (2 * step + 1) / (2 * STEPS);
            let at = POINT {
                x: along(bounds.left, bounds.right, index % STEPS),
                y: along(bounds.top, bounds.bottom, index / STEPS),
            };
            GetAncestor(WindowFromPoint(at), GA_ROOT) == hwnd
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_is_uneven_and_stays_shallow() {
        for width in [60.0, 240.0, 1400.0] {
            for seed in 0..40 {
                let heights: Vec<_> = (0..=200)
                    .map(|i| profile(width * i as f32 / 200.0, width, seed))
                    .collect();
                let highest = heights.iter().map(|h| h.0).fold(0.0, f32::max);
                let lowest = heights.iter().map(|h| h.0).fold(9.0, f32::min);
                assert!(highest <= 2.0, "{highest} at width {width}, seed {seed}");
                assert!(
                    highest - lowest > 0.15,
                    "flat at width {width}, seed {seed}"
                );
                // Must not reach the text of a 34 point search field.
                assert!(heights.iter().all(|h| (0.04..0.5).contains(&h.1)));
            }
        }
    }

    #[test]
    fn a_snow_mesh_has_only_valid_triangles() {
        let column = |x: f32| {
            [
                (pos2(x, 0.0), CREST),
                (pos2(x, 1.0), BODY),
                (pos2(x, 2.0), SHADE),
            ]
        };
        let mesh = strip((0..5).map(|x| column(x as f32)));
        assert!(mesh.is_valid());
        assert_eq!(
            (mesh.vertices.len(), mesh.indices.len()),
            (15, 4 * 2 * 2 * 3)
        );
    }

    #[test]
    fn random_values_cover_their_range() {
        let values: Vec<_> = (0..500).map(|i| hash(i, 3)).collect();
        assert!(values.iter().all(|v| (0.0..1.0).contains(v)));
        let mean = values.iter().sum::<f32>() / 500.0;
        assert!((0.42..0.58).contains(&mean), "{mean}");
    }

    #[test]
    fn nothing_animates_while_off_reduced_or_hidden() {
        let mut winter = Winter::new(0);
        assert!(!winter.animating());
        winter.enabled = true;
        assert!(winter.animating());
        winter.visible = false;
        assert!(!winter.animating());
        winter.visible = true;
        winter.reduced_motion = true;
        assert!(!winter.animating());
    }
}
