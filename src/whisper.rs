//! Whisper integration: model download and word-level transcription with whisper-rs.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::domain::models::AlignedWord;

/// Default model ("base", multilingual, ~148 MB).
pub const DEFAULT_MODEL: &str = "base";

/// Cloud models offered for Groq transcription (id, description).
pub const GROQ_MODELS: &[(&str, &str)] = &[
    ("whisper-large-v3-turbo", "rápido y preciso (recomendado)"),
    ("whisper-large-v3", "más preciso, algo más lento"),
    ("distil-whisper-large-v3-en", "solo inglés, muy rápido"),
];

/// Local models offered in the UI with their approximate download size.
pub const MODEL_OPTIONS: &[(&str, &str)] = &[
    ("tiny", "~75 MB · el más rápido"),
    ("base", "~148 MB · equilibrado"),
    ("small", "~488 MB · mejor texto"),
    ("medium", "~1.5 GB · el más preciso (lento)"),
];

/// Transcribe with Whisper in the cloud (Groq free tier) requesting word
/// timestamps. Returns `AlignedWord`s in the same shape as the local model.
pub fn transcribe_groq(
    api_key: &str,
    model: &str,
    audio: &Path,
    language: Option<&str>,
) -> Result<Vec<AlignedWord>, String> {
    if api_key.trim().is_empty() {
        return Err("falta la API key de Groq (Ajustes › Whisper)".to_string());
    }
    let bytes = std::fs::read(audio).map_err(|e| format!("no se pudo leer el audio: {e}"))?;
    if bytes.len() > 24 * 1024 * 1024 {
        return Err(
            "el audio supera los 24 MB que acepta Groq: usá Whisper local o un audio más corto"
                .to_string(),
        );
    }
    let filename = audio
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("audio.mp3");
    let model = if model.trim().is_empty() {
        "whisper-large-v3-turbo"
    } else {
        model.trim()
    };
    let boundary = format!("----sincro{}", std::process::id());
    let mut body: Vec<u8> = Vec::new();
    let mut field = |name: &str, val: &str| {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n"
            )
            .as_bytes(),
        );
    };
    field("model", model);
    field("response_format", "verbose_json");
    field("timestamp_granularities[]", "word");
    field("temperature", "0");
    if let Some(lang) = language {
        field("language", lang);
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut response = ureq::post("https://api.groq.com/openai/v1/audio/transcriptions")
        .header("Authorization", &format!("Bearer {}", api_key.trim()))
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map_err(|e| format!("Groq no respondió: {e}"))?;
    let value: serde_json::Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("respuesta inválida de Groq: {e}"))?;
    let mut words = Vec::new();
    if let Some(arr) = value.get("words").and_then(|w| w.as_array()) {
        for w in arr {
            let text = w
                .get("word")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let start = w.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let end = w.get("end").and_then(|v| v.as_f64()).unwrap_or(start);
            words.push(AlignedWord::new(text, start, end, 0.9));
        }
    }
    if words.is_empty() {
        return Err("Groq no devolvió timestamps por palabra".to_string());
    }
    Ok(words)
}

/// Directory where ggml model files are stored.
pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("sincro").join("models")
}

pub fn model_path(name: &str) -> PathBuf {
    models_dir().join(format!("ggml-{name}.bin"))
}

/// Size in bytes when the model file is already downloaded.
pub fn installed_model_bytes(name: &str) -> Option<u64> {
    std::fs::metadata(model_path(name))
        .ok()
        .filter(|m| m.len() > 1_000_000)
        .map(|m| m.len())
}

/// Download the ggml model if it is missing. `progress(done_bytes, total_bytes)`.
pub fn ensure_model(
    name: &str,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    ensure_model_cancellable(name, progress, &AtomicBool::new(false))
}

/// Same as [`ensure_model`] but aborts between chunks when `cancel` is set.
pub fn ensure_model_cancellable(
    name: &str,
    mut progress: impl FnMut(u64, Option<u64>),
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("descarga cancelada".to_string());
    }
    let path = model_path(name);
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 1_000_000 {
            return Ok(path);
        }
    }
    std::fs::create_dir_all(models_dir())
        .map_err(|e| format!("no se pudo crear el directorio de modelos: {e}"))?;
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{name}.bin");
    let mut response = ureq::get(&url)
        .call()
        .map_err(|e| format!("no se pudo descargar el modelo {name}: {e}"))?;
    let total = response.body().content_length();
    let mut reader = response.body_mut().as_reader();
    let tmp_path = path.with_extension("bin.part");
    let mut file = std::fs::File::create(&tmp_path)
        .map_err(|e| format!("no se pudo crear {tmp_path:?}: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut done: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err("descarga cancelada".to_string());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("error descargando el modelo: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("error escribiendo el modelo: {e}"))?;
        done += n as u64;
        progress(done, total);
    }
    drop(file);
    std::fs::rename(&tmp_path, &path).map_err(|e| format!("error moviendo el modelo: {e}"))?;
    Ok(path)
}

/// Transcribe 16 kHz mono f32 samples into word-level `AlignedWord`s.
///
/// Word timestamps come from Whisper token timestamps (centiseconds in
/// whisper.cpp). `on_progress` receives whisper's progress percentage (0..100).
pub fn transcribe_words(
    samples: &[f32],
    model: &Path,
    on_progress: Arc<dyn Fn(i32) + Send + Sync>,
    initial_prompt: Option<&str>,
    language: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> Result<Vec<AlignedWord>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelado".to_string());
    }
    let ctx = WhisperContext::new_with_params(model, WhisperContextParameters::default())
        .map_err(|e| format!("no se pudo cargar el modelo de Whisper: {e}"))?;
    let mut state = ctx
        .create_state()
        .map_err(|e| format!("no se pudo iniciar Whisper: {e}"))?;

    let mut params = FullParams::new(SamplingStrategy::BeamSearch {
        beam_size: 5,
        patience: -1.0,
    });
    params.set_n_threads(num_threads());
    match language {
        Some(lang) if !lang.trim().is_empty() => params.set_language(Some(lang)),
        _ => params.set_language(None), // auto-detect
    }
    params.set_split_on_word(true);
    params.set_translate(false);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(true);
    params.set_suppress_blank(true);
    if let Some(prompt) = initial_prompt {
        params.set_initial_prompt(prompt);
    }
    let cb = on_progress.clone();
    params.set_progress_callback_safe(move |p: i32| cb(p));
    let cancel_cb = cancel.clone();
    params.set_abort_callback_safe(move || cancel_cb.load(Ordering::Relaxed));

    state.full(params, samples).map_err(|e| {
        if cancel.load(Ordering::Relaxed) {
            "Cancelado".to_string()
        } else {
            format!("Whisper falló: {e}")
        }
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelado".to_string());
    }

    let mut words: Vec<AlignedWord> = Vec::new();
    let mut current: Option<(String, f64, f64, f64, usize)> = None;

    for segment in state.as_iter() {
        for i in 0..segment.n_tokens() {
            let Some(token) = segment.get_token(i) else {
                continue;
            };
            let text = token
                .to_str_lossy()
                .map(|c| c.to_string())
                .unwrap_or_default();
            if text.is_empty() || text.starts_with("[_") {
                continue;
            }
            let data = token.token_data();
            // whisper.cpp token timestamps are in centiseconds.
            let start = data.t0 as f64 * 0.01;
            let end = data.t1 as f64 * 0.01;
            let prob = data.p as f64;

            let starts_word = text.starts_with(' ') || current.is_none();
            if starts_word {
                if let Some(w) = current.take() {
                    words.push(finish_word(w));
                }
                current = Some((text.trim_start().to_string(), start, end, prob, 1));
            } else if let Some(w) = current.as_mut() {
                w.0.push_str(&text);
                w.2 = w.2.max(end);
                w.3 += prob;
                w.4 += 1;
            }
        }
    }
    if let Some(w) = current.take() {
        words.push(finish_word(w));
    }

    words.retain(|w| w.text.chars().any(|c| c.is_alphanumeric()));
    Ok(words)
}

fn finish_word((text, start, end, prob_sum, count): (String, f64, f64, f64, usize)) -> AlignedWord {
    AlignedWord {
        text: text.trim().to_string(),
        start,
        end,
        confidence: prob_sum / count.max(1) as f64,
    }
}

fn num_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get().min(8) as i32)
        .unwrap_or(4)
}

/// Quick check that a Groq API key works and can reach the Whisper models.
/// Returns a short label on success.
pub fn test_groq_key(api_key: &str) -> Result<String, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("pegá primero tu API key de Groq".to_string());
    }
    let mut response = ureq::get("https://api.groq.com/openai/v1/models")
        .header("Authorization", &format!("Bearer {key}"))
        .call()
        .map_err(|e| format!("Groq rechazó la key o no respondió: {e}"))?;
    let value: serde_json::Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("respuesta inválida de Groq: {e}"))?;
    let models = value
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(|i| i.as_str()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if models.is_empty() {
        return Err("la key respondió pero la cuenta no tiene modelos disponibles".to_string());
    }
    let whisper_count = models.iter().filter(|id| id.contains("whisper")).count();
    if whisper_count == 0 {
        return Err("la key es válida pero la cuenta no tiene modelos Whisper".to_string());
    }
    Ok(format!("Groq · {whisper_count} modelos de Whisper"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_groq_key_requires_a_key() {
        let err = test_groq_key("   ").unwrap_err();
        assert!(err.contains("API key de Groq"), "unexpected: {err}");
    }
}
