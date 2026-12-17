//! App settings (Gemini key, model, window transparency) and recent projects.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Data directory of the app: `$XDG_DATA_HOME/sincro` or `~/.local/share/sincro`.
pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("sincro")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub gemini_api_key: String,
    #[serde(default = "default_model")]
    pub gemini_model: String,
    #[serde(default = "default_true")]
    pub transparent_window: bool,
    #[serde(default)]
    pub gemini_prompt: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_opacity")]
    pub glass_opacity: f32,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_true")]
    pub glow_borders: bool,
    #[serde(default = "default_blur")]
    pub blur: f32,
    #[serde(default = "default_video_preview")]
    pub video_preview: String,
    #[serde(default)]
    pub whisper_align_groq: bool,
    #[serde(default = "default_whisper_language")]
    pub whisper_language: String,
    #[serde(default = "default_whisper_model")]
    pub whisper_model: String,
    #[serde(default)]
    pub groq_api_key: String,
    #[serde(default = "default_groq_model")]
    pub groq_model: String,
    #[serde(default)]
    pub extra_api_url: String,
    #[serde(default)]
    pub extra_api_key: String,
    #[serde(default)]
    pub extra_model: String,
    #[serde(default)]
    pub export_dir: String,
    #[serde(default = "default_true")]
    pub ask_export: bool,
}

fn default_theme() -> String {
    "midnight".to_string()
}

fn default_accent() -> String {
    "violet".to_string()
}

fn default_opacity() -> f32 {
    0.86
}

fn default_radius() -> f32 {
    16.0
}

fn default_blur() -> f32 {
    18.0
}

fn default_video_preview() -> String {
    "equilibrada".to_string()
}

fn default_whisper_language() -> String {
    "auto".to_string()
}

fn default_whisper_model() -> String {
    "base".to_string()
}

fn default_groq_model() -> String {
    "whisper-large-v3-turbo".to_string()
}

fn default_model() -> String {
    "gemini-2.5-flash".to_string()
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gemini_api_key: String::new(),
            gemini_model: default_model(),
            transparent_window: true,
            gemini_prompt: crate::gemini::DEFAULT_PROMPT.to_string(),
            theme: default_theme(),
            accent: default_accent(),
            glass_opacity: default_opacity(),
            radius: default_radius(),
            glow_borders: true,
            blur: default_blur(),
            video_preview: default_video_preview(),
            whisper_align_groq: false,
            whisper_language: default_whisper_language(),
            whisper_model: default_whisper_model(),
            groq_api_key: String::new(),
            groq_model: default_groq_model(),
            extra_api_url: String::new(),
            extra_api_key: String::new(),
            extra_model: String::new(),
            export_dir: String::new(),
            ask_export: true,
        }
    }
}

/// The Groq model is chosen from a fixed list; any other stored value
/// (for example a hand-typed typo) falls back to the default model.
pub fn normalize_groq_model(model: &str) -> String {
    let model = model.trim();
    if crate::whisper::GROQ_MODELS.iter().any(|(id, _)| *id == model) {
        model.to_string()
    } else {
        default_groq_model()
    }
}

pub fn load_settings() -> Settings {
    let path = app_data_dir().join("settings.json");
    let mut settings: Settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    settings.groq_model = normalize_groq_model(&settings.groq_model);
    if settings.gemini_prompt.trim().is_empty() {
        settings.gemini_prompt = crate::gemini::DEFAULT_PROMPT.to_string();
    }
    settings
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    let dir = app_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear {dir:?}: {e}"))?;
    let raw = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("settings.json"), raw)
        .map_err(|e| format!("no se pudo guardar la configuración: {e}"))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecentEntry {
    pub name: String,
    pub srt: String,
    #[serde(default)]
    pub audio: Option<String>,
}

/// Insert (or move) an entry at the front of the recents list.
pub fn upsert_recent(list: &mut Vec<RecentEntry>, entry: RecentEntry) {
    list.retain(|e| e.srt != entry.srt);
    list.insert(0, entry);
    list.truncate(12);
}

pub fn load_recent() -> Vec<RecentEntry> {
    let path = app_data_dir().join("recent.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_recent(list: &[RecentEntry]) -> Result<(), String> {
    let dir = app_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear {dir:?}: {e}"))?;
    let raw = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("recent.json"), raw).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, srt: &str) -> RecentEntry {
        RecentEntry {
            name: name.to_string(),
            srt: srt.to_string(),
            audio: None,
        }
    }

    #[test]
    fn upsert_moves_existing_to_front_without_duplicates() {
        let mut list = vec![entry("a", "/tmp/a.srt"), entry("b", "/tmp/b.srt")];
        upsert_recent(&mut list, entry("b", "/tmp/b.srt"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "b");
        assert_eq!(list[1].name, "a");
    }

    #[test]
    fn normalize_groq_model_keeps_listed_models_and_fixes_typos() {
        assert_eq!(normalize_groq_model("whisper-large-v3-turbo"), "whisper-large-v3-turbo");
        assert_eq!(normalize_groq_model(" whisper-large-v3 "), "whisper-large-v3");
        assert_eq!(normalize_groq_model("distil-whisper-large-v3-en"), "distil-whisper-large-v3-en");
        assert_eq!(normalize_groq_model("whisper-lajrge-v3-turbo"), "whisper-large-v3-turbo");
        assert_eq!(normalize_groq_model(""), "whisper-large-v3-turbo");
    }

    #[test]
    fn defaults_include_prompt_and_local_alignment() {
        let s = Settings::default();
        assert!(!s.gemini_prompt.trim().is_empty());
        assert!(s.gemini_prompt.contains("{lyrics}"));
        assert!(!s.whisper_align_groq);
    }

    #[test]
    fn upsert_caps_list_at_twelve() {
        let mut list = Vec::new();
        for i in 0..15 {
            upsert_recent(&mut list, entry(&format!("p{i}"), &format!("/tmp/{i}.srt")));
        }
        assert_eq!(list.len(), 12);
        assert_eq!(list[0].name, "p14");
    }
}
