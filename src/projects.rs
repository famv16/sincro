//! Project management: each project lives in
//! `~/.local/share/sincro/projects/<id>/` with `project.json` + `current.srt`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub srt_source: Option<String>,
    #[serde(default)]
    pub audio: Option<String>,
    #[serde(default)]
    pub video: Option<String>,
    #[serde(default)]
    pub modified: u64,
    #[serde(default)]
    pub aligned: bool,
}

pub fn projects_dir() -> PathBuf {
    crate::settings::app_data_dir().join("projects")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// URL-friendly id from a project name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in name.chars().flat_map(|c| c.to_lowercase()) {
        if ch.is_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "proyecto".to_string()
    } else {
        trimmed.chars().take(40).collect()
    }
}

/// Pick a unique id given the existing project ids.
pub fn unique_id(name: &str, existing: &[String]) -> String {
    let base = slug(name);
    if !existing.iter().any(|e| e == &base) {
        return base;
    }
    for n in 2..1000 {
        let candidate = format!("{base}-{n}");
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", now_secs())
}

fn project_dir_in(base: &Path, id: &str) -> PathBuf {
    base.join("projects").join(id)
}

/// Save the project metadata and its working SRT copy.
pub fn save_project_in(base: &Path, project: &Project, srt_content: &str) -> Result<(), String> {
    let dir = project_dir_in(base, &project.id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear {dir:?}: {e}"))?;
    let mut p = project.clone();
    p.modified = now_secs();
    let json = serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("project.json"), json).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("current.srt"), srt_content).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn save_project(project: &Project, srt_content: &str) -> Result<Project, String> {
    let base = crate::settings::app_data_dir();
    save_project_in(&base, project, srt_content)?;
    let mut p = project.clone();
    p.modified = now_secs();
    Ok(p)
}

pub fn load_project_srt_in(base: &Path, project: &Project) -> Result<String, String> {
    let path = project_dir_in(base, &project.id).join("current.srt");
    std::fs::read_to_string(&path).map_err(|e| format!("no se pudo leer el proyecto: {e}"))
}

pub fn load_project_srt(project: &Project) -> Result<String, String> {
    load_project_srt_in(&crate::settings::app_data_dir(), project)
}

pub fn list_projects_in(base: &Path) -> Vec<Project> {
    let root = base.join("projects");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<Project> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let raw = std::fs::read_to_string(e.path().join("project.json")).ok()?;
            serde_json::from_str::<Project>(&raw).ok()
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));
    out
}

pub fn list_projects() -> Vec<Project> {
    list_projects_in(&crate::settings::app_data_dir())
}

pub fn delete_project_in(base: &Path, id: &str) -> Result<(), String> {
    let dir = project_dir_in(base, id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("no se pudo borrar el proyecto: {e}"))?;
    }
    Ok(())
}

pub fn delete_project(id: &str) -> Result<(), String> {
    delete_project_in(&crate::settings::app_data_dir(), id)
}

/// Rename a project, keeping its id and updating its working SRT copy.
pub fn rename_project_in(
    base: &Path,
    project: &Project,
    new_name: &str,
    srt_content: &str,
) -> Result<Project, String> {
    let name = new_name.trim();
    if name.is_empty() {
        return Err("el nombre no puede estar vacío".to_string());
    }
    let mut p = project.clone();
    p.name = name.to_string();
    save_project_in(base, &p, srt_content)?;
    Ok(p)
}

/// Human-friendly modification label (YYYY-MM-DD HH:MM, UTC).

pub fn format_relative(secs: u64) -> String {
    if secs == 0 {
        return "—".to_string();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day = secs / 86_400;
    let today = now / 86_400;
    let rem = secs % 86_400;
    let hm = format!("{:02}:{:02}", rem / 3600, (rem % 3600) / 60);
    if day == today {
        format!("Hoy, {hm}")
    } else if today == day + 1 {
        format!("Ayer, {hm}")
    } else {
        let d = secs / 86_400;
        let rem2 = secs % 86_400;
        let _ = rem2;
        let z = d as i64 + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let dd = doy - (153 * mp + 2) / 5 + 1;
        let mm = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if mm <= 2 { y + 1 } else { y };
        let _ = y;
        format!("{dd:02}/{mm:02}")
    }
}

pub fn format_modified(secs: u64) -> String {
    if secs == 0 {
        return "—".to_string();
    }
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // civil date from days since epoch (Howard Hinnant's algorithm)
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sincro-projects-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn slug_builds_safe_ids() {
        assert_eq!(
            slug("Príncipe de una raza.srt"),
            "príncipe-de-una-raza-srt".replace('í', "í")
        );
        assert_eq!(slug("  ¿¿??  "), "proyecto");
        assert_eq!(slug("Príncipe de una raza.srt"), "príncipe-de-una-raza-srt");
        assert_eq!(slug("Mi Proyecto 2"), "mi-proyecto-2");
    }

    #[test]
    fn unique_id_appends_suffix_on_collision() {
        let existing = vec!["demo".to_string()];
        assert_eq!(unique_id("demo", &existing), "demo-2");
        assert_eq!(unique_id("otro", &existing), "otro");
    }

    fn sample_project() -> Project {
        Project {
            id: "demo".to_string(),
            name: "Demo".to_string(),
            srt_source: Some("/tmp/demo.srt".to_string()),
            audio: Some("/tmp/clip.wav".to_string()),
            video: None,
            modified: 0,
            aligned: false,
        }
    }

    #[test]
    fn save_list_load_delete_roundtrip() {
        let base = scratch("roundtrip");
        let p = sample_project();
        save_project_in(&base, &p, "1\n00:00:01,000 --> 00:00:02,000\nHola\n").unwrap();
        let listed = list_projects_in(&base);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "demo");
        assert!(listed[0].modified > 0);
        let content = load_project_srt_in(&base, &listed[0]).unwrap();
        assert!(content.contains("Hola"));
        delete_project_in(&base, "demo").unwrap();
        assert!(list_projects_in(&base).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_keeps_id_and_updates_name() {
        let base = scratch("rename");
        let p = sample_project();
        let renamed = rename_project_in(&base, &p, "Otro nombre", "srt").unwrap();
        assert_eq!(renamed.id, "demo");
        assert_eq!(renamed.name, "Otro nombre");
        assert!(rename_project_in(&base, &p, "  ", "srt").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn formats_modified_timestamp() {
        assert_eq!(format_modified(0), "—");
        // 2026-12-15 22:00:00 UTC = 1797372000
        assert_eq!(format_modified(1_797_372_000), "2026-12-15 22:00");
    }
}
