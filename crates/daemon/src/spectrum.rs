//! Turns captured samples into the levels, bands, and beats shaders react to.

use std::sync::Arc;

use deskbloom_shared::reactive::{AudioFrame, BANDS};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};

const SIZE: usize = 2048;
/// Half-overlapping windows give about 47 updates a second at 48 kHz.
const HOP: usize = SIZE / 2;
const LOWEST_HZ: f32 = 40.0;
const HIGHEST_HZ: f32 = 14_000.0;
/// RMS below this counts as silence, so noise is never amplified.
const SILENCE: f32 = 0.0008;
/// Loudest band level that automatic gain treats as full scale.
const QUIETEST_PEAK: f32 = 0.003;
const PEAK_MEMORY: f32 = 8.0;
const BEAT_GAP: f32 = 0.22;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Analysis {
    /// Bass, mid, treble, and overall level for imported shaders.
    pub levels: [f32; 4],
    pub frame: AudioFrame,
}

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    samples: Vec<f32>,
    spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    position: usize,
    fresh: usize,
    rate: f32,
    peak: f32,
    bass: f32,
    since_beat: f32,
    result: Analysis,
}

impl Analyzer {
    pub fn new(rate: u32) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(SIZE);
        Self {
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            window: (0..SIZE)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos())
                .collect(),
            samples: vec![0.0; SIZE],
            spectrum: vec![Complex32::default(); SIZE],
            position: 0,
            fresh: 0,
            rate: rate.max(8000) as f32,
            peak: QUIETEST_PEAK,
            bass: 0.0,
            since_beat: BEAT_GAP,
            result: Analysis::default(),
        }
    }

    /// Add one mono sample. Returns a result each time enough new ones arrived.
    pub fn push(&mut self, sample: f32) -> Option<Analysis> {
        self.samples[self.position] = sample.clamp(-1.0, 1.0);
        self.position = (self.position + 1) % SIZE;
        self.fresh += 1;
        if self.fresh < HOP {
            return None;
        }
        self.fresh = 0;
        self.analyze();
        Some(self.result)
    }

    /// Windows delivers no packets at all while nothing plays.
    pub fn silence(&mut self) -> Analysis {
        self.samples.fill(0.0);
        self.fresh = 0;
        self.bass = 0.0;
        self.result.levels = self.result.levels.map(|level| level * 0.70);
        self.result.frame = AudioFrame {
            beats: self.result.frame.beats,
            ..AudioFrame::default()
        };
        self.result
    }

    fn analyze(&mut self) {
        let step = HOP as f32 / self.rate;
        self.since_beat += step;
        let (older, newer) = self.samples.split_at(self.position);
        let ordered = newer.iter().chain(older);
        let mut energy = 0.0;
        for ((slot, sample), window) in self.spectrum.iter_mut().zip(ordered).zip(&self.window) {
            energy += sample * sample;
            *slot = Complex32::new(sample * window, 0.0);
        }
        let rms = (energy / SIZE as f32).sqrt();
        self.fft
            .process_with_scratch(&mut self.spectrum, &mut self.scratch);

        let hz = self.rate / SIZE as f32;
        let bin = |frequency: f32| (frequency / hz) as usize;
        let power = |low: usize, high: usize| -> f32 {
            let high = high.clamp(1, SIZE / 2);
            let low = low.clamp(1, high);
            self.spectrum[low..=high]
                .iter()
                .map(Complex32::norm_sqr)
                .sum::<f32>()
                / (SIZE * SIZE) as f32
        };

        let fresh = [
            power(1, bin(240.0)).sqrt() * 12.0,
            power(bin(240.0) + 1, bin(1970.0)).sqrt() * 16.0,
            power(bin(1970.0) + 1, bin(11_950.0)).sqrt() * 22.0,
            power(1, bin(11_950.0)).sqrt() * 8.0,
        ];
        for (level, fresh) in self.result.levels.iter_mut().zip(fresh) {
            // Two of these steps match the previous 40/60 smoothing per window.
            *level = (*level * 0.632 + fresh * 0.368).clamp(0.0, 1.0);
        }

        // Music carries far less energy per band towards the top, so tilt it.
        let ratio = HIGHEST_HZ / LOWEST_HZ;
        let edge = |index: usize| LOWEST_HZ * ratio.powf(index as f32 / BANDS as f32);
        let raw: [f32; BANDS] = std::array::from_fn(|index| {
            let (low, high) = (bin(edge(index)), bin(edge(index + 1)) + 1);
            (power(low, high) / (high - low + 1) as f32).sqrt() * (1.0 + 0.9 * index as f32)
        });
        let top = raw.iter().copied().fold(0.0, f32::max);
        self.peak = top
            .max(self.peak * (-step / PEAK_MEMORY).exp())
            .max(QUIETEST_PEAK);
        let frame = &mut self.result.frame;
        if rms < SILENCE {
            frame.bands = [0.0; BANDS];
            frame.loudness = 0.0;
            self.bass = 0.0;
            return;
        }
        frame.bands = raw.map(|level| (level / self.peak).clamp(0.0, 1.0).powf(0.7));
        frame.loudness = (frame.bands.iter().sum::<f32>() / BANDS as f32 * 1.4).min(1.0);
        let bass = raw[..3].iter().sum::<f32>() / 3.0 / self.peak;
        if bass > self.bass * 1.3 + 0.05 && self.since_beat >= BEAT_GAP {
            frame.beats = frame.beats.wrapping_add(1);
            self.since_beat = 0.0;
        }
        self.bass += (bass - self.bass) * (1.0 - (-step / 0.12).exp());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(analyzer: &mut Analyzer, seconds: f32, wave: impl Fn(f32) -> f32) -> Analysis {
        let rate = analyzer.rate;
        let mut last = Analysis::default();
        for index in 0..(seconds * rate) as usize {
            if let Some(result) = analyzer.push(wave(index as f32 / rate)) {
                last = result;
            }
        }
        last
    }

    fn loudest(frame: &AudioFrame) -> usize {
        let bands = frame.bands.iter().enumerate();
        bands.max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0
    }

    #[test]
    fn tones_land_in_the_same_band_at_any_sample_rate() {
        for rate in [44_100, 48_000, 96_000] {
            for (hz, expected) in [(65.0, 1), (1000.0, 8), (9000.0, 14)] {
                let mut analyzer = Analyzer::new(rate);
                let result = play(&mut analyzer, 0.5, |t| {
                    0.4 * (std::f32::consts::TAU * hz * t).sin()
                });
                let band = loudest(&result.frame);
                assert!(
                    band.abs_diff(expected) <= 1,
                    "{hz} Hz at {rate}: band {band}"
                );
            }
        }
    }

    #[test]
    fn quiet_music_moves_as_much_as_loud_music() {
        let level = |volume: f32| {
            let mut analyzer = Analyzer::new(48_000);
            let wave = |t: f32| volume * (std::f32::consts::TAU * 300.0 * t).sin();
            play(&mut analyzer, 1.0, wave).frame.loudness
        };
        assert!((level(0.8) - level(0.05)).abs() < 0.05);
    }

    #[test]
    fn silence_and_noise_floor_give_exactly_nothing() {
        let mut analyzer = Analyzer::new(48_000);
        play(&mut analyzer, 0.5, |t| (t * 900.0).sin() * 0.5);
        let hiss = play(&mut analyzer, 0.5, |t| (t * 9000.0).sin() * 0.0002);
        assert_eq!(hiss.frame.bands, [0.0; BANDS]);
        play(&mut analyzer, 0.5, |t| (t * 900.0).sin() * 0.5);
        assert_eq!(analyzer.silence().frame.loudness, 0.0);
    }

    #[test]
    fn kicks_are_counted_once() {
        let mut analyzer = Analyzer::new(48_000);
        // Two kicks a second for four seconds, over a steady pad.
        let result = play(&mut analyzer, 4.0, |t| {
            let kick = (-(t * 2.0).fract() * 14.0).exp();
            0.6 * kick * (std::f32::consts::TAU * 60.0 * t).sin()
                + 0.03 * (std::f32::consts::TAU * 440.0 * t).sin()
        });
        assert!((7..=9).contains(&result.frame.beats), "{result:?}");
    }
}
