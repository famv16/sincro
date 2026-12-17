//! Machine capabilities (CPU / RAM), Whisper model recommendations and
//! Demucs (vocal separation) detection / installation for Linux and Windows.

use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::path::{Path, PathBuf};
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

/// Carpeta administrada por Sincro para Demucs (instalador, Python portátil y venv).
pub fn demucs_dir() -> PathBuf {
    crate::settings::app_data_dir().join("demucs")
}

fn demucs_venv_python() -> PathBuf {
    let venv = demucs_dir().join("venv");
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

fn demucs_marker() -> PathBuf {
    demucs_dir().join("installed")
}

/// True cuando la instalación portátil propia de Demucs está completa.
pub fn managed_demucs_installed() -> bool {
    demucs_marker().exists() && demucs_venv_python().exists()
}

/// How to invoke Demucs: the app's own portable install when present, or a
/// system `demucs` / `python -m demucs`. Empty when Demucs is not installed.
pub fn demucs_command() -> Vec<String> {
    if managed_demucs_installed() {
        return vec![
            demucs_venv_python().to_string_lossy().to_string(),
            "-m".to_string(),
            "demucs".to_string(),
        ];
    }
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

fn uv_bin() -> PathBuf {
    let dir = demucs_dir().join("uv");
    if cfg!(windows) {
        dir.join("uv.exe")
    } else {
        dir.join("uv")
    }
}

fn uv_asset_name() -> Result<&'static str, String> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok("uv-x86_64-unknown-linux-gnu.tar.gz")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Ok("uv-aarch64-unknown-linux-gnu.tar.gz")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Ok("uv-x86_64-pc-windows-msvc.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Ok("uv-aarch64-pc-windows-msvc.zip")
    } else {
        Err("Tu sistema no está soportado para instalar Demucs automáticamente".to_string())
    }
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            return Some(path);
        }
    }
    None
}

fn download_to(
    url: &str,
    dest: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("instalación cancelada".to_string());
    }
    let mut response = ureq::get(url)
        .call()
        .map_err(|e| format!("no se pudo descargar el instalador: {e}"))?;
    let total = response.body().content_length();
    let mut reader = response.body_mut().as_reader();
    let part = dest.with_extension("part");
    let mut file =
        std::fs::File::create(&part).map_err(|e| format!("no se pudo crear {part:?}: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut done: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err("instalación cancelada".to_string());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("error descargando el instalador: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("error escribiendo el instalador: {e}"))?;
        done += n as u64;
        progress(done, total);
    }
    drop(file);
    std::fs::rename(&part, dest).map_err(|e| format!("error guardando el instalador: {e}"))?;
    Ok(())
}

fn uv_error_tail(out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(4)
        .collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" · ")
}

fn tail_of(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(4)
        .collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" · ")
}

fn run_uv(uv: &Path, args: &[&str], dir: &Path, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("instalación cancelada".to_string());
    }
    let log_path = dir.join("install.log");
    let log = File::create(&log_path).map_err(|e| format!("no se pudo crear el log: {e}"))?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    let mut child = Command::new(uv)
        .args(args)
        .current_dir(dir)
        .env("UV_PYTHON_INSTALL_DIR", dir.join("python"))
        .env("UV_CACHE_DIR", dir.join("cache"))
        .env("UV_PYTHON_PREFERENCE", "only-managed")
        .env("UV_LINK_MODE", "copy")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(log_err))
        .spawn()
        .map_err(|e| format!("no se pudo iniciar el instalador: {e}"))?;
    drop(log);
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("instalación cancelada".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let text = std::fs::read_to_string(&log_path).unwrap_or_default();
                let tail = tail_of(&text);
                return if tail.is_empty() {
                    Err(format!("falló la instalación ({:?})", status.code()))
                } else {
                    Err(format!("falló la instalación: {tail}"))
                };
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(120)),
            Err(e) => return Err(format!("falló la instalación: {e}")),
        }
    }
}

/// Instala Demucs dentro de la carpeta de Sincro, sin pedirle nada al usuario:
/// descarga un instalador portátil (uv), un Python propio y los paquetes
/// (PyTorch CPU + Demucs). No modifica el sistema ni necesita Python del sistema.
/// `report(texto, progreso 0..1)` informa cada etapa.
pub fn install_demucs(
    report: &dyn Fn(&str, Option<f32>),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let dir = demucs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear {dir:?}: {e}"))?;
    if cancel.load(Ordering::Relaxed) {
        return Err("instalación cancelada".to_string());
    }

    // 1) Instalador portátil uv (sólo se baja una vez).
    let uv = uv_bin();
    if !uv.exists() {
        let asset = uv_asset_name()?;
        let url = format!("https://github.com/astral-sh/uv/releases/latest/download/{asset}");
        report("Preparando el instalador…", Some(0.01));
        let archive = dir.join(asset);
        download_to(&url, &archive, |done, total| {
            let frac = total
                .filter(|t| *t > 0)
                .map(|t| 0.02 + 0.08 * (done as f32 / t as f32))
                .unwrap_or(0.05);
            report(
                &format!(
                    "Descargando instalador… {:.0} MB",
                    done as f32 / 1_048_576.0
                ),
                Some(frac),
            );
        }, cancel)?;
        report("Preparando el instalador…", Some(0.10));
        let extract = dir.join("uv-extract");
        let _ = std::fs::remove_dir_all(&extract);
        std::fs::create_dir_all(&extract)
            .map_err(|e| format!("no se pudo crear {extract:?}: {e}"))?;
        let flag = if asset.ends_with(".zip") { "-xf" } else { "-xzf" };
        let status = Command::new("tar")
            .arg(flag)
            .arg(&archive)
            .arg("-C")
            .arg(&extract)
            .status()
            .map_err(|e| format!("no se pudo extraer el instalador: {e}"))?;
        if !status.success() {
            return Err("no se pudo extraer el instalador".to_string());
        }
        let wanted = if cfg!(windows) { "uv.exe" } else { "uv" };
        let found = find_file(&extract, wanted)
            .ok_or_else(|| "el instalador descargado no trajo el ejecutable esperado".to_string())?;
        if let Some(parent) = uv.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("no se pudo crear {parent:?}: {e}"))?;
        }
        std::fs::rename(&found, &uv).or_else(|_| {
            std::fs::copy(&found, &uv)
                .map(|_| ())
                .map_err(|e| format!("no se pudo guardar el instalador: {e}"))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_file(&archive);
        let _ = std::fs::remove_dir_all(&extract);
    }

    // 2) Python portátil administrado por uv dentro de la carpeta de Sincro.
    report("Descargando Python portátil…", Some(0.14));
    run_uv(&uv, &["python", "install", "3.11"], &dir, cancel)
        .map_err(|e| format!("no se pudo preparar Python portátil ({e})"))?;
    report("Preparando el entorno de Demucs…", Some(0.24));
    let venv = dir.join("venv");
    if venv.exists() {
        let _ = std::fs::remove_dir_all(&venv);
    }
    let venv_arg = venv
        .to_str()
        .ok_or_else(|| "no se pudo usar la ruta de instalación".to_string())?;
    run_uv(
        &uv,
        &["venv", "--python", "3.11", venv_arg],
        &dir,
        cancel,
    )
    .map_err(|e| format!("no se pudo crear el entorno ({e})"))?;
    let py = demucs_venv_python();
    if !py.exists() {
        return Err("no se encontró el Python del entorno de Demucs".to_string());
    }
    let py_str = py
        .to_str()
        .ok_or_else(|| "no se pudo usar la ruta de instalación".to_string())?
        .to_string();

    // 3) PyTorch CPU (versión liviana, sin CUDA): ruedas +cpu fijadas para
    // que el resolvedor no elija la versión de PyPI con librerías NVIDIA.
    report(
        "Descargando componente de voz (PyTorch CPU, puede tardar)…",
        Some(0.30),
    );
    run_uv(
        &uv,
        &[
            "pip",
            "install",
            "--python",
            &py_str,
            "--no-deps",
            "--reinstall",
            "--index-url",
            "https://download.pytorch.org/whl/cpu",
            "torch==2.11.0+cpu",
            "torchaudio==2.11.0+cpu",
        ],
        &dir,
        cancel,
    )
    .map_err(|e| format!("no se pudo instalar PyTorch CPU ({e})"))?;
    report("Preparando dependencias de PyTorch…", Some(0.55));
    run_uv(
        &uv,
        &[
            "pip",
            "install",
            "--python",
            &py_str,
            "filelock",
            "typing-extensions",
            "sympy",
            "networkx",
            "jinja2",
            "fsspec",
            "numpy",
        ],
        &dir,
        cancel,
    )
    .map_err(|e| format!("no se pudieron instalar las dependencias de PyTorch ({e})"))?;

    // 4) Demucs.
    report("Descargando Demucs…", Some(0.70));
    run_uv(
        &uv,
        &["pip", "install", "--python", &py_str, "demucs"],
        &dir,
        cancel,
    )
    .map_err(|e| format!("no se pudo instalar Demucs ({e})"))?;

    if cancel.load(Ordering::Relaxed) {
        return Err("instalación cancelada".to_string());
    }
    // 5) Verificar y marcar la instalación como completa.
    report("Verificando la instalación…", Some(0.96));
    let out = Command::new(&py)
        .args(["-m", "demucs", "--help"])
        .output()
        .map_err(|e| format!("no se pudo ejecutar Demucs: {e}"))?;
    if !out.status.success() {
        let tail = uv_error_tail(&out);
        return Err(format!("Demucs se instaló pero no arrancó: {tail}"));
    }
    let _ = std::fs::remove_dir_all(dir.join("cache"));
    std::fs::write(demucs_marker(), "ok")
        .map_err(|e| format!("no se pudo guardar la marca de instalación: {e}"))?;
    report("Demucs instalado", Some(1.0));
    Ok(())
}
