use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use deskbloom_shared::reactive::AudioFrame;
use wasapi::{
    DeviceEnumerator, DeviceEventCallbacks, Direction, Role, SampleType, StreamMode, WasapiError,
    WaveFormat,
};

use crate::spectrum::{Analysis, Analyzer};

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    analysis: Mutex<Analysis>,
    error: Mutex<Option<String>>,
}

/// Why a capture ended without an error.
enum End {
    Stopped,
    DeviceChanged,
}

/// Loopback capture of what the speakers play. It never opens a microphone.
pub struct Audio(Arc<Shared>);

impl Audio {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        thread::spawn(move || {
            // Loopback capture ends when the default device changes or the
            // audio stack resets; keep reconnecting so audio-reactive
            // wallpapers recover without a daemon restart.
            let mut backoff = Duration::from_millis(500);
            while !state.stop.load(Ordering::Acquire) {
                let attempt = Instant::now();
                match capture(&state) {
                    Ok(End::Stopped) => break,
                    Ok(End::DeviceChanged) => backoff = Duration::from_millis(500),
                    Err(error) => {
                        if state.stop.load(Ordering::Acquire) {
                            break;
                        }
                        if let Ok(mut value) = state.analysis.lock() {
                            *value = Analysis::default();
                        }
                        let msg = format!("{error:#}");
                        if let Ok(mut slot) = state.error.lock() {
                            // Do not spam a visible error banner if a laptop simply has no audio device attached.
                            *slot = if msg.contains("0x80070490")
                                || msg.contains("Element not found")
                            {
                                None
                            } else {
                                Some(format!("WASAPI loopback: {msg}"))
                            };
                        }
                        // Poll the stop flag in short slices so shutdown
                        // never waits longer than 100 ms.
                        let remaining = backoff.saturating_sub(attempt.elapsed());
                        let mut waited = Duration::ZERO;
                        while waited < remaining && !state.stop.load(Ordering::Acquire) {
                            let step = (remaining - waited).min(Duration::from_millis(100));
                            thread::sleep(step);
                            waited += step;
                        }
                        if attempt.elapsed() >= Duration::from_secs(10) {
                            backoff = Duration::from_millis(500);
                        } else {
                            backoff = (backoff * 2).min(Duration::from_secs(5));
                        }
                    }
                }
            }
        });
        Self(shared)
    }

    /// The latest analysis with the global reactivity gain applied.
    pub fn analysis(&self, gain: f32) -> Analysis {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 3.0)
        } else {
            1.0
        };
        let scale = |level: f32| {
            let scaled = level * gain;
            if scaled.is_finite() {
                scaled.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let latest = self
            .0
            .analysis
            .lock()
            .map_or_else(|_| Analysis::default(), |analysis| *analysis);
        Analysis {
            levels: latest.levels.map(scale),
            frame: AudioFrame {
                bands: latest.frame.bands.map(scale),
                loudness: scale(latest.frame.loudness),
                beats: latest.frame.beats,
            },
        }
    }

    pub fn error(&self) -> Option<String> {
        self.0.error.lock().ok().and_then(|detail| detail.clone())
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // The capture thread notices within 65 ms and ends by itself; waiting
        // for it here would stall the wallpaper.
        self.0.stop.store(true, Ordering::Release);
    }
}

fn capture(shared: &Shared) -> Result<End> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Balances MTA initialization on this thread.
            unsafe {
                wasapi::deinitialize();
            }
        }
    }
    wasapi::initialize_mta().ok()?;
    let _apartment = Apartment;
    let enumerator = DeviceEnumerator::new()?;
    // A stream on the old device keeps delivering silence after the user picks
    // another output, so watch for that and reconnect.
    let changed = Arc::new(AtomicBool::new(false));
    let flag = changed.clone();
    let mut callbacks = DeviceEventCallbacks::new();
    callbacks.set_default_device_callback(move |direction, role, _| {
        if matches!((direction, role), (Direction::Render, Role::Console)) {
            flag.store(true, Ordering::Release);
        }
    });
    let _registration = enumerator.register_notification_callback(callbacks).ok();
    let device = enumerator.get_default_device(Direction::Render)?;
    let mut client = device.get_iaudioclient()?;
    let preferred = WaveFormat::new(32, 32, SampleType::Float, 48000, 2, None);
    let (_, minimum) = client.get_device_period()?;
    let (format, channels, block_align, is_float, bits) = if client
        .initialize_client(
            &preferred,
            Direction::Capture,
            StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: minimum,
            },
            None,
        )
        .is_ok()
    {
        (preferred, 2usize, 8usize, true, 32u16)
    } else {
        // Fallback to the device's native mix format (handles spatial audio,
        // surround setups, and mono Bluetooth headsets cleanly).
        let mut client2 = device.get_iaudioclient()?;
        let mix = client2.get_mixformat()?;
        let ch = mix.get_nchannels().max(1) as usize;
        let align = mix.get_blockalign().max(1) as usize;
        let bps = mix.get_bitspersample();
        let float = matches!(mix.get_subformat(), Ok(SampleType::Float));
        client2.initialize_client(
            &mix,
            Direction::Capture,
            StreamMode::EventsShared {
                autoconvert: false,
                buffer_duration_hns: minimum,
            },
            None,
        )?;
        client = client2;
        (mix, ch, align, float, bps)
    };
    let events = client.set_get_eventhandle()?;
    let reader = client.get_audiocaptureclient()?;
    let mut data = vec![0; client.get_buffer_size()? as usize * block_align];
    let mut analyzer = Analyzer::new(format.get_samplespersec());
    let publish = |analysis: Analysis| {
        if let Ok(mut current) = shared.analysis.lock() {
            *current = analysis;
        }
    };
    client.start_stream()?;
    // The stream is live again; clear any stale failure report.
    if let Ok(mut slot) = shared.error.lock() {
        *slot = None;
    }
    while !shared.stop.load(Ordering::Acquire) {
        if changed.load(Ordering::Acquire) {
            return Ok(End::DeviceChanged);
        }
        match events.wait_for_event(65) {
            Ok(()) => {}
            Err(WasapiError::EventTimeout) => {
                publish(analyzer.silence());
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            let (count, info) = reader.read_from_device(&mut data)?;
            let byte_len = (count as usize).saturating_mul(block_align).min(data.len());
            for frame in data[..byte_len].chunks_exact(block_align) {
                let sample = if info.flags.silent {
                    0.0
                } else {
                    decode_mono_sample(frame, channels, is_float, bits)
                };
                if let Some(analysis) = analyzer.push(sample) {
                    publish(analysis);
                }
            }
        }
    }
    client.stop_stream()?;
    Ok(End::Stopped)
}

fn decode_mono_sample(frame: &[u8], channels: usize, is_float: bool, bits: u16) -> f32 {
    if channels == 0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    let mut count = 0usize;
    if is_float && bits == 32 {
        for ch in frame.chunks_exact(4).take(channels) {
            let v = f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
            if v.is_finite() {
                sum += v;
            }
            count += 1;
        }
    } else if bits == 16 {
        for ch in frame.chunks_exact(2).take(channels) {
            sum += f32::from(i16::from_le_bytes([ch[0], ch[1]])) / 32768.0;
            count += 1;
        }
    }
    if count == 0 { 0.0 } else { sum / count as f32 }
}
