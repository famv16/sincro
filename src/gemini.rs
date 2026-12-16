//! Gemini integration: generate an SRT from raw lyrics via the REST API.

use serde_json::{Value, json};

pub const DEFAULT_MODEL: &str = "gemini-2.5-flash";

/// Models tried in order when the preferred one fails.
pub const MODEL_CHAIN: &[&str] = &[
    "gemini-2.5-flash",
    "gemini-2.5-pro",
    "gemini-2.0-flash",
    "gemini-1.5-flash",
    "gemini-1.5-pro",
];

/// Ordered candidate models: the preferred one first, then the rest of the chain.
pub fn candidate_models(preferred: &str) -> Vec<String> {
    let preferred = preferred.trim();
    let mut out = Vec::new();
    if !preferred.is_empty() {
        out.push(preferred.to_string());
    }
    for m in MODEL_CHAIN {
        if !out.iter().any(|x| x == m) {
            out.push((*m).to_string());
        }
    }
    out
}

/// Try each candidate model until one returns a valid SRT.
pub fn generate_srt_with_fallback(
    api_key: &str,
    preferred_model: &str,
    lyrics: &str,
    prompt: &str,
) -> Result<String, String> {
    let mut last_err = String::new();
    for model in candidate_models(preferred_model) {
        match generate_srt(api_key, &model, lyrics, prompt) {
            Ok(srt) => return Ok(srt),
            Err(err) => last_err = format!("{model}: {err}"),
        }
    }
    Err(last_err)
}

/// Quick check that the API key works for `model`.
pub fn test_key(api_key: &str, model: &str) -> Result<String, String> {
    if api_key.trim().is_empty() {
        return Err("falta la API key".to_string());
    }
    let model = if model.trim().is_empty() {
        DEFAULT_MODEL
    } else {
        model.trim()
    };
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}");
    let mut response = ureq::get(&url)
        .header("x-goog-api-key", api_key.trim())
        .call()
        .map_err(http_error)?;
    let value: Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("respuesta inválida de Gemini: {e}"))?;
    let name = value
        .get("displayName")
        .and_then(|v| v.as_str())
        .unwrap_or(model)
        .to_string();
    Ok(name)
}

/// Default instruction prompt; `{lyrics}` is replaced with the user text.
pub const DEFAULT_PROMPT: &str = "Sos un asistente experto en subtítulos. Recibís la letra de una canción o el texto de un audio.\n\
Generá el archivo SRT completo con bloques numerados, timestamps de inicio y fin en formato \
`HH:MM:SS,mmm --> HH:MM:SS,mmm` y el texto de cada bloque en una o dos líneas. Distribuí los \
tiempos de forma proporcional y realista para una canción de entre 3 y 4 minutos.\n\
Respondé SOLO con el contenido SRT, sin explicaciones ni bloques de código Markdown.\n\nLetra:\n{lyrics}";

/// Build the instruction prompt for the model (uses `template` if non-empty).
pub fn build_prompt(template: &str, lyrics: &str) -> String {
    let template = if template.trim().is_empty() {
        DEFAULT_PROMPT
    } else {
        template
    };
    if template.contains("{lyrics}") {
        template.replace("{lyrics}", lyrics)
    } else {
        format!("{template}\n\n{lyrics}")
    }
}

/// Concatenate the text parts of the first candidate of a Gemini response.
pub fn extract_text(response: &Value) -> Result<String, String> {
    let parts = response
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .ok_or_else(|| "la respuesta de Gemini no tiene candidatos".to_string())?;
    let text: String = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("");
    if text.trim().is_empty() {
        Err("Gemini devolvió una respuesta vacía".to_string())
    } else {
        Ok(text)
    }
}

/// Strip Markdown code fences that the model may wrap around the SRT.
pub fn clean_srt_response(text: &str) -> String {
    let mut cleaned = text.trim().to_string();
    if let Some(rest) = cleaned.strip_prefix("```") {
        // drop the language tag line (```srt) and the closing fence
        let rest = rest.split_once('\n').map(|(_, r)| r).unwrap_or(rest);
        cleaned = rest
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(rest)
            .trim()
            .to_string();
    }
    cleaned
}

/// Human readable error from an HTTP error body if available.
fn http_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(code) => match code {
            429 => "Gemini está saturado (código 429, alta demanda)".to_string(),
            500 | 502 | 503 | 504 => format!("Gemini no está disponible ahora (código {code})"),
            other => format!("Gemini respondió con código {other}"),
        },
        other => format!("no se pudo contactar a Gemini: {other}"),
    }
}

fn is_overloaded(code: u16) -> bool {
    matches!(code, 429 | 500 | 502 | 503 | 504)
}

/// Igual que `generate_srt` pero indicando si el error es por saturación.
fn generate_srt_once(
    api_key: &str,
    model: &str,
    lyrics: &str,
    prompt: &str,
) -> Result<String, (bool, String)> {
    if api_key.trim().is_empty() {
        return Err((false, "falta la API key de Gemini (Ajustes)".to_string()));
    }
    if lyrics.trim().is_empty() {
        return Err((false, "pegá la letra o el texto del audio".to_string()));
    }
    let model = if model.trim().is_empty() {
        DEFAULT_MODEL
    } else {
        model.trim()
    };
    let url =
        format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let body = json!({
        "contents": [{ "parts": [{ "text": build_prompt(prompt, lyrics) }] }]
    });
    let mut response = ureq::post(&url)
        .header("x-goog-api-key", api_key.trim())
        .send_json(body)
        .map_err(|e| {
            let overload = matches!(&e, ureq::Error::StatusCode(code) if is_overloaded(*code));
            (overload, http_error(e))
        })?;
    let value: Value = response
        .body_mut()
        .read_json()
        .map_err(|e| (false, format!("respuesta inválida de Gemini: {e}")))?;
    let text = extract_text(&value).map_err(|e| (false, e))?;
    Ok(clean_srt_response(&text))
}

/// Proveedor alternativo gratis compatible con OpenAI: OpenRouter, Groq u
/// Ollama local (`http://localhost:11434/v1`). Devuelve el SRT limpio.
pub fn openai_compatible(
    base_url: &str,
    api_key: &str,
    model: &str,
    lyrics: &str,
    prompt: &str,
) -> Result<String, String> {
    if lyrics.trim().is_empty() {
        return Err("pegá la letra o el texto del audio".to_string());
    }
    let url = format!(
        "{}/chat/completions",
        base_url.trim().trim_end_matches('/')
    );
    let mut request = ureq::post(&url).header("Content-Type", "application/json");
    if !api_key.trim().is_empty() {
        request = request.header("Authorization", &format!("Bearer {}", api_key.trim()));
    }
    let body = json!({
        "model": model.trim(),
        "messages": [{ "role": "user", "content": build_prompt(prompt, lyrics) }],
        "temperature": 0.4
    });
    let mut response = request
        .send_json(body)
        .map_err(|e| format!("no se pudo contactar al respaldo: {e}"))?;
    let value: Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("respuesta inválida del respaldo: {e}"))?;
    let text = value
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| "el respaldo no devolvió contenido".to_string())?;
    if text.trim().is_empty() {
        return Err("el respaldo devolvió una respuesta vacía".to_string());
    }
    Ok(clean_srt_response(text))
}

/// Genera el SRT con Gemini (cadena de modelos, con un reintento si Google está
/// saturado) y, si falla o no hay key, prueba el respaldo compatible OpenAI.
pub fn generate_srt_multi(
    api_key: &str,
    preferred_model: &str,
    lyrics: &str,
    prompt: &str,
    extra_base_url: &str,
    extra_api_key: &str,
    extra_model: &str,
) -> Result<String, String> {
    let mut last_err = String::new();
    if !api_key.trim().is_empty() {
        for attempt in 0..2 {
            let mut overloaded = false;
            for model in candidate_models(preferred_model) {
                match generate_srt_once(api_key, &model, lyrics, prompt) {
                    Ok(srt) => return Ok(srt),
                    Err((over, err)) => {
                        last_err = format!("Gemini {model}: {err}");
                        if over {
                            overloaded = true;
                            break;
                        }
                    }
                }
            }
            if !overloaded || attempt == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
    }
    if !extra_base_url.trim().is_empty() && !extra_model.trim().is_empty() {
        match openai_compatible(extra_base_url, extra_api_key, extra_model, lyrics, prompt) {
            Ok(srt) => return Ok(srt),
            Err(err) => last_err = format!("Respaldo: {err}"),
        }
    }
    if last_err.is_empty() {
        last_err = "falta la API key de Gemini (Ajustes) o configurá un respaldo".to_string();
    }
    Err(last_err)
}

/// Call Gemini to generate an SRT file from `lyrics`.
pub fn generate_srt(
    api_key: &str,
    model: &str,
    lyrics: &str,
    prompt: &str,
) -> Result<String, String> {
    generate_srt_once(api_key, model, lyrics, prompt).map_err(|(_, err)| err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_models_prefers_requested_then_chain() {
        let c = candidate_models("gemini-2.0-flash");
        assert_eq!(c[0], "gemini-2.0-flash");
        assert!(c.contains(&"gemini-2.5-flash".to_string()));
        assert_eq!(c.iter().filter(|m| *m == "gemini-2.0-flash").count(), 1);
        assert_eq!(candidate_models("")[0], "gemini-2.5-flash");
    }

    #[test]
    fn prompt_replaces_lyrics_placeholder() {
        assert_eq!(
            build_prompt("Subtitulá:\n{lyrics}", "hola"),
            "Subtitulá:\nhola"
        );
        assert_eq!(
            build_prompt("", "hola"),
            build_prompt(DEFAULT_PROMPT, "hola").as_str()
        );
        assert!(build_prompt("Solo esto", "hola").ends_with("Solo esto\n\nhola"));
    }

    #[test]
    fn extracts_concatenated_text_parts() {
        let response = json!({
            "candidates": [{
                "content": { "parts": [{ "text": "1\n00:00:01,000" }, { "text": " --> 00:00:02,000\nHola\n" }] }
            }]
        });
        assert_eq!(
            extract_text(&response).unwrap(),
            "1\n00:00:01,000 --> 00:00:02,000\nHola\n"
        );
    }

    #[test]
    fn errors_without_candidates() {
        assert!(extract_text(&json!({"promptFeedback": {}})).is_err());
    }

    #[test]
    fn strips_markdown_fences() {
        let text = "```srt\n1\n00:00:01,000 --> 00:00:02,000\nHola\n```";
        assert_eq!(
            clean_srt_response(text),
            "1\n00:00:01,000 --> 00:00:02,000\nHola"
        );
    }

    #[test]
    fn leaves_plain_srt_untouched() {
        let text = "1\n00:00:01,000 --> 00:00:02,000\nHola\n";
        assert_eq!(clean_srt_response(text), text.trim());
    }
}
