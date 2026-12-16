//! Audio playback with cpal: plays 16 kHz mono f32 samples with position,
//! loop range and pause/seek control.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

struct Inner {
    samples: Vec<f32>,
    src_rate: u32,
    /// Playback position in seconds of source audio.
    pos: Mutex<f64>,
    playing: AtomicBool,
    /// Optional loop range in seconds.
    loop_range: Mutex<Option<(f64, f64)>>,
    /// Playback speed multiplier (1.0 = normal).
    rate: Mutex<f64>,
    /// Output volume 0.0..=1.0.
    volume: Mutex<f32>,
}

impl Inner {
    fn duration(&self) -> f64 {
        self.samples.len() as f64 / self.src_rate as f64
    }
}

/// Holds the audio output stream and playback state.
pub struct Player {
    inner: Arc<Inner>,
    _stream: cpal::Stream,
}

impl Player {
    /// Open the default output device for `samples` (mono f32 at `src_rate`).
    pub fn new(samples: Vec<f32>, src_rate: u32) -> Result<Self, String> {
        if samples.is_empty() {
            return Err("no hay audio para reproducir".to_string());
        }
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "no hay dispositivo de salida de audio".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("no hay configuración de salida de audio: {e}"))?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();

        let inner = Arc::new(Inner {
            samples,
            src_rate,
            pos: Mutex::new(0.0),
            playing: AtomicBool::new(false),
            loop_range: Mutex::new(None),
            rate: Mutex::new(1.0),
            volume: Mutex::new(1.0),
        });

        let stream = match format {
            SampleFormat::F32 => build_stream::<f32>(&device, config, inner.clone())?,
            SampleFormat::F64 => build_stream::<f64>(&device, config, inner.clone())?,
            SampleFormat::I16 => build_stream::<i16>(&device, config, inner.clone())?,
            SampleFormat::I32 => build_stream::<i32>(&device, config, inner.clone())?,
            SampleFormat::U16 => build_stream::<u16>(&device, config, inner.clone())?,
            SampleFormat::U8 => build_stream::<u8>(&device, config, inner.clone())?,
            other => {
                return Err(format!(
                    "formato de salida de audio no soportado: {other:?}"
                ));
            }
        };
        stream
            .play()
            .map_err(|e| format!("no se pudo iniciar la salida de audio: {e}"))?;

        Ok(Self {
            inner,
            _stream: stream,
        })
    }

    pub fn duration(&self) -> f64 {
        self.inner.duration()
    }

    pub fn play(&self) {
        // Restart from the beginning when the position reached the end.
        if self.position() >= self.duration() - 0.01 {
            self.seek(0.0);
        }
        self.inner.playing.store(true, Ordering::Relaxed);
    }

    pub fn pause(&self) {
        self.inner.playing.store(false, Ordering::Relaxed);
    }

    pub fn is_playing(&self) -> bool {
        self.inner.playing.load(Ordering::Relaxed)
    }

    pub fn toggle(&self) {
        if self.is_playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn position(&self) -> f64 {
        *self.inner.pos.lock().unwrap()
    }

    pub fn seek(&self, seconds: f64) {
        let max = self.duration();
        *self.inner.pos.lock().unwrap() = seconds.clamp(0.0, max);
    }

    pub fn set_loop(&self, range: Option<(f64, f64)>) {
        *self.inner.loop_range.lock().unwrap() = range;
    }

    pub fn set_speed(&self, rate: f64) {
        *self.inner.rate.lock().unwrap() = rate.clamp(0.25, 4.0);
    }

    pub fn speed(&self) -> f64 {
        *self.inner.rate.lock().unwrap()
    }

    pub fn set_volume(&self, volume: f32) {
        *self.inner.volume.lock().unwrap() = volume.clamp(0.0, 1.0);
    }

    pub fn volume(&self) -> f32 {
        *self.inner.volume.lock().unwrap()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    inner: Arc<Inner>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let out_rate = config.sample_rate as f64;
    let channels = config.channels as usize;

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                let mut pos = inner.pos.lock().unwrap();
                let lp = *inner.loop_range.lock().unwrap();
                let rate_speed = *inner.rate.lock().unwrap();
                let vol = *inner.volume.lock().unwrap();
                let mut playing = inner.playing.load(Ordering::Relaxed);
                let duration = inner.duration();
                let rate = inner.src_rate as f64;

                for frame in data.chunks_mut(channels) {
                    let value = if playing {
                        let src = *pos * rate;
                        let idx = src.floor() as usize;
                        let value = if idx + 1 < inner.samples.len() {
                            let frac = (src - idx as f64) as f32;
                            let a = inner.samples[idx];
                            let b = inner.samples[idx + 1];
                            a + (b - a) * frac
                        } else if idx < inner.samples.len() {
                            inner.samples[idx]
                        } else {
                            0.0
                        };

                        *pos += rate_speed / out_rate;
                        if let Some((start, end)) = lp {
                            if *pos >= end {
                                *pos = start;
                            }
                        } else if *pos >= duration {
                            *pos = duration;
                            playing = false;
                            inner.playing.store(false, Ordering::Relaxed);
                        }
                        value * vol
                    } else {
                        0.0
                    };
                    let sample: T = T::from_sample(value);
                    for ch in frame.iter_mut() {
                        *ch = sample;
                    }
                }
            },
            |err| eprintln!("error de salida de audio: {err}"),
            None,
        )
        .map_err(|e| format!("no se pudo abrir la salida de audio: {e}"))
}
