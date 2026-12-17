//! Machine capabilities (CPU / RAM), Whisper model recommendations and
//! Demucs (vocal separation) detection / installation for Linux and Windows.

use std::process::Command;

/// Logical CPU threads available.
pub fn cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// Total physical memory in GiB when it can be read.
pub fn total_ram_gb() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
        return Some(kb * 1024.0 / 1_073_741_824.0);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut st = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 {
            return Some(st.ullTotalPhys as f64 / 1_073_741_824.0);
        }
        return None;
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

/// How well the machine can move a local Whisper model.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Recommended,
    Regular,
    NotRecommended,
}

impl Rating {
    pub fn label(self) -> &'static str {
        match self {
            Rating::Recommended => "recomendable",
            Rating::Regular => "regular",
            Rating::NotRecommended => "no recomendable",
        }
    }
}

/// Rough recommendation for a Whisper model given the machine.
pub fn model_rating(model: &str, threads: usize, ram_gb: Option<f64>) -> Rating {
    let ram = ram_gb.unwrap_or(8.0);
    match model {
        "tiny" => Rating::Recommended,
        "base" => {
            if threads >= 4 {
                Rating::Recommended
            } else {
                Rating::Regular
            }
        }
        "small" => {
            if threads >= 6 && ram >= 8.0 {
                Rating::Recommended
            } else if threads >= 4 && ram >= 4.0 {
                Rating::Regular
            } else {
                Rating::NotRecommended
            }
        }
        "medium" => {
            if threads >= 8 && ram >= 16.0 {
                Rating::Recommended
            } else if threads >= 6 && ram >= 8.0 {
                Rating::Regular
            } else {
                Rating::NotRecommended
            }
        }
        "large" | "large-v3" | "large-v3-turbo" => {
            if threads >= 12 && ram >= 32.0 {
                Rating::Regular
            } else {
                Rating::NotRecommended
            }
        }
        _ => Rating::Regular,
    }
}

/// How to invoke Demucs: `["demucs"]` or `["python3","-m","demucs"]`.
/// Empty when Demucs is not installed.
pub fn demucs_command() -> Vec<String> {
    let candidates: [&[&str]; 3] = [
        &["demucs"],
        &["python3", "-m", "demucs"],
        &["python", "-m", "demucs"],
    ];
    for cand in candidates {
        if let Some(first) = cand.first() {
            let status = Command::new(first).args(&cand[1..]).arg("--help").output();
            if let Ok(out) = status
                && out.status.success()
            {
                return cand.iter().map(|s| s.to_string()).collect();
            }
        }
    }
    Vec::new()
}

/// Python interpreter that runs pip (or a standalone pip) for installing Demucs.
fn python_pip() -> Option<(String, Vec<String>)> {
    let candidates: [&[&str]; 4] = [
        &["python3", "-m", "pip"],
        &["python", "-m", "pip"],
        &["py", "-m", "pip"],
        &["pip3", "install"],
    ];
    for cand in candidates {
        if let Some(first) = cand.first() {
            let prefix: Vec<&str> = cand[..cand.len() - 1].to_vec();
            let out = Command::new(first).args(&prefix).arg("--version").output();
            if let Ok(out) = out
                && out.status.success()
            {
                let rel: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
                return Some((first.to_string(), rel));
            }
        }
    }
    None
}

/// Install Demucs with the user's Python (`pip install --user demucs`).
/// Works on Linux and Windows as long as Python 3 is installed.
pub fn install_demucs() -> Result<(), String> {
    let (prog, mut args) = python_pip().ok_or_else(|| {
        "No se encontró Python con pip en el sistema (instalá Python 3 primero)".to_string()
    })?;
    args.push("install".to_string());
    args.push("--user".to_string());
    args.push("demucs".to_string());
    let out = Command::new(&prog)
        .args(&args)
        .output()
        .map_err(|e| format!("no se pudo ejecutar {prog}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.lines().rev().take(3).collect::<Vec<_>>().join(" · ");
        Err(format!("pip install demucs falló: {tail}"))
    }
}
