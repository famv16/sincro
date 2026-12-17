# Sincro

Native desktop app to align subtitle files (SRT) with audio using Whisper.
Written from scratch in Rust + egui — no browser, no web server, no Python runtime.

## Stack

- **UI**: egui/eframe 0.38 (custom titlebar, own theme, Inter + JetBrains Mono embedded)
- **Audio**: symphonia + ffmpeg fallback (decode WAV/MP3/FLAC/OGG/M4A or a video's audio → 16 kHz mono f32), cpal (playback with seek, loop, volume, speed)
- **Speech**: whisper-rs 0.16 (whisper.cpp) with token timestamps; ggml models are downloaded on demand to `~/.local/share/sincro/models` (only the chosen model; default `base`)
- **Cloud (optional)**: Groq Whisper for transcription or for aligning an existing SRT (`Configuración › Whisper › Alinear tu SRT usando Groq`); Gemini or an OpenAI-compatible backup for text SRT generation
- **Alignment**: Needleman-Wunsch word matching with accent/punctuation normalization and fuzzy tolerance, linear gap interpolation, cue timing policy; guided by the SRT text and optional language (auto/es/en/pt)
- **Extras**: project manager (auto-save, rename, delete, reopen), timeline with draggable/resizable cue blocks (no overlaps), editable cue times, notifications with progress and cancel, self-contained Demucs installer (uv + portable Python + CPU PyTorch), SRT + WebVTT export, undo/redo, copy/paste, drag & drop, glass theme
- **No video preview**: video files are used by their audio track; the editor is focused on subtitles + audio

## Run

```bash
cargo run                          # GUI
cargo run -- file.srt audio.mp3    # GUI with files
cargo run -- align audio.mp3 file.srt out.srt   # headless CLI
cargo test                         # unit tests
```

## Install and package

### Linux (x86_64)
```bash
./build/package_linux.sh --install
```
Installs for the current user (no root) and leaves the app in the applications menu with its icon:
- binary `~/.local/bin/sincro`
- launcher `~/.local/share/applications/sincro.desktop` (Icon=sincro, StartupWMClass=Sincro)
- icons in `~/.local/share/icons/hicolor/` (SVG + 16..256 PNG)
- uninstaller `~/.local/bin/sincro-uninstall` (keeps projects/models in `~/.local/share/sincro`)

Without `--install` it only builds `dist/sincro-linux-x86_64.tar.gz` (portable folder with `install.sh`, `README.txt`, icons and launcher). Requires `cargo`, `cmake`, `pkg-config`, `libasound2-dev` (ALSA headers) and optionally `rsvg-convert`/pre-generated PNGs in `assets/icons/`.

### Windows (x64)
The installer is an NSIS package that installs per-user (no admin/UAC), with Start Menu and Desktop shortcuts and icon:
```powershell
# On Windows with Rust (MSVC toolchain) and NSIS 3.x installed:
powershell -ExecutionPolicy Bypass -File build\package_windows.ps1
# or double-click:
build\run_windows_package.bat
```
Outputs:
- `dist\Sincro-1.0.2-windows-x64-setup.exe` — double-click installer (installs to `%LOCALAPPDATA%\Programs\Sincro`)
- `dist\Sincro-1.0.2-windows-x64-portable.zip` — portable folder (exe + icon + README)

NSIS can be installed with `winget install NSIS.NSIS`. The installer script is `build/installer_windows.nsi` and uses `assets/icon.ico`.

### Automated builds and downloads (GitHub Actions)
`.github/workflows/build.yml` builds and tests on real Linux and Windows runners and uploads both artifacts (`Sincro-linux-x64`, `Sincro-windows-x64`). When a `v*` tag is pushed, the `release` job publishes a GitHub Release with the Linux tarball, the Windows installer, the portable zip and `SHA256SUMS.txt`.

The source repository is private; the installers are also mirrored to the public downloads repository `famv16/sincro-releases` (via the `RELEASE_TOKEN` secret):

- Downloads: <https://github.com/famv16/sincro-releases/releases/latest>

### How to test on Windows
1. Easiest: run the **Build installers** workflow on GitHub and download the `Sincro-windows-x64` artifact (installer + portable zip).
2. On a Windows 10/11 machine (or VM): double-click `Sincro-1.0.2-windows-x64-setup.exe` → Next/Install → run Sincro from Start Menu. Load an SRT + audio from "Nuevo proyecto", press "Generar SRT con Whisper" or "Alinear con Groq/Whisper", and check notifications/progress.
3. Models are not bundled: the first transcription/alignment downloads only the selected model (with progress + cancel), so the installer stays small (~15 MB). Demucs is installed inside the app data folder on demand (no Python needed on the system).

## Models and data
- Models: `~/.local/share/sincro/models/` (Linux) or `%LOCALAPPDATA%` sibling `sincro\models` on Windows; downloaded on first use of the selected Whisper model.
- Projects/settings: `~/.local/share/sincro/` (`settings.json`, `projects/`, `cache/peaks/`, `demucs/`).
- No API keys are included; Groq/Gemini are optional and stored locally in `settings.json`.
