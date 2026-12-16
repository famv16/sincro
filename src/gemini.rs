//! Gemini integration: generate an SRT from raw lyrics via the REST API.

use serde_json::{Value, json};

pub const DEFAULT_MODEL: &str = "gemini-2.5-flash";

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
        ureq::Error::StatusCode(code) => format!("Gemini respondió con código {code}"),
        other => format!("no se pudo contactar a Gemini: {other}"),
    }
}

/// Call Gemini to generate an SRT file from `lyrics`.
pub fn generate_srt(
    api_key: &str,
    model: &str,
    lyrics: &str,
    prompt: &str,
) -> Result<String, String> {
    if api_key.trim().is_empty() {
        return Err("falta la API key de Gemini (Ajustes)".to_string());
    }
    if lyrics.trim().is_empty() {
        return Err("pegá la letra o el texto del audio".to_string());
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
        .map_err(http_error)?;
    let value: Value = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("respuesta inválida de Gemini: {e}"))?;
    let text = extract_text(&value)?;
    Ok(clean_srt_response(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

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
