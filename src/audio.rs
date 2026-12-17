//! Audio decoding: decode any supported file to 16 kHz mono f32 samples.

use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Target sample rate expected by Whisper.
pub const TARGET_RATE: u32 = 16_000;

/// Decode `path` (WAV, MP3, FLAC, OGG, M4A/AAC or the audio track of a video)
/// into 16 kHz mono f32 samples. Tries symphonia first and falls back to
/// ffmpeg when the container/codec is not supported natively.
pub fn load_mono_16k(path: &Path) -> Result<Vec<f32>, String> {
    match load_mono_16k_native(path) {
        Ok(samples) => Ok(samples),
        Err(err) => match load_mono_16k_ffmpeg(path) {
            Ok(samples) => Ok(samples),
            Err(_) => Err(err),
        },
    }
}

fn load_mono_16k_ffmpeg(path: &Path) -> Result<Vec<f32>, String> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"])
        .output()
        .map_err(|e| format!("no se pudo ejecutar ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err("ffmpeg no pudo decodificar el audio".to_string());
    }
    let bytes = out.stdout;
    if bytes.len() < 4 {
        return Err("el archivo no tiene una pista de audio".to_string());
    }
    let samples: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    if samples.is_empty() {
        return Err("el archivo no tiene una pista de audio".to_string());
    }
    Ok(samples)
}

fn load_mono_16k_native(path: &Path) -> Result<Vec<f32>, String> {
    let file = File::open(path).map_err(|e| format!("no se pudo abrir el audio: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("formato de audio no reconocido: {e}"))?;

    let mut format = probed.format;
    // Prefer a real audio track (has a sample rate): video containers carry
    // a video track first, and only audio codec params expose the sample rate.
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .ok_or_else(|| "el archivo no tiene una pista de audio".to_string())?;
    let track_id = track.id;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| "frecuencia de muestreo desconocida".to_string())?;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("códec de audio no soportado: {e}"))?;

    let mut interleaved: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut channels: usize = 1;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(SymphoniaError::ResetRequired) => break,
            Err(SymphoniaError::IoError(_)) => break,
            Err(err) => return Err(format!("error leyendo el audio: {err}")),
        };
        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                channels = spec.channels.count().max(1);
                let frames = decoded.frames() as u64;
                let capacity = decoded.capacity() as u64;
                if capacity == 0 {
                    continue;
                }
                let buf =
                    sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(capacity, spec));
                // Grow the reusable buffer if a later packet needs more space.
                if frames > buf.capacity() as u64 {
                    *buf = SampleBuffer::<f32>::new(capacity, spec);
                }
                buf.copy_interleaved_ref(decoded);
                interleaved.extend_from_slice(buf.samples());
            }
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(format!("error decodificando el audio: {err}")),
        }
    }

    if interleaved.is_empty() {
        return Err("el audio está vacío o no se pudo decodificar".to_string());
    }

    let mono = downmix(&interleaved, channels);
    Ok(resample_linear(&mono, sample_rate))
}

fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

fn resample_linear(input: &[f32], src_rate: u32) -> Vec<f32> {
    if src_rate == TARGET_RATE || input.is_empty() {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / TARGET_RATE as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    out
}

/// Bucket the waveform into `buckets` peak amplitudes (0..1) for drawing.
pub fn compute_peaks(samples: &[f32], buckets: usize) -> Vec<f32> {
    if buckets == 0 || samples.is_empty() {
        return Vec::new();
    }
    let mut peaks = vec![0f32; buckets];
    for (i, &sample) in samples.iter().enumerate() {
        let bucket = ((i * buckets) / samples.len()).min(buckets - 1);
        let v = sample.abs();
        if v > peaks[bucket] {
            peaks[bucket] = v;
        }
    }
    // Normalize to the loudest peak so quiet files still fill the waveform.
    let max = peaks.iter().cloned().fold(0f32, f32::max);
    if max > 0.0 {
        for p in peaks.iter_mut() {
            *p = (*p / max).clamp(0.0, 1.0);
        }
    }
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_averages_channels() {
        let mixed = downmix(&[1.0, 3.0, 2.0, 4.0], 2);
        assert_eq!(mixed, vec![2.0, 3.0]);
    }

    #[test]
    fn resample_identity_when_target_rate() {
        let input = vec![0.1, 0.2, 0.3];
        assert_eq!(resample_linear(&input, TARGET_RATE), input);
    }

    #[test]
    fn resample_halves_sample_count_from_32k() {
        let input = vec![0.0; 3200];
        let out = resample_linear(&input, 32_000);
        assert_eq!(out.len(), 1600);
    }
}
