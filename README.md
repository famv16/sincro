# Sincro

Native desktop app to align subtitle files (SRT) with audio using Whisper.
Written from scratch in Rust + egui — no browser, no web server, no Python runtime.

## Stack

- **UI**: egui/eframe 0.38 (custom titlebar, own theme, Inter + JetBrains Mono embedded)
- **Audio**: symphonia (decode WAV/MP3/FLAC/OGG/M4A → 16 kHz mono f32), cpal (playback with seek and loop)
- **Speech**: whisper-rs 0.16 (whisper.cpp) with token timestamps grouped into words; ggml model auto-downloaded to `~/.local/share/sincro/models` (default `base`, override with `SINCRO_MODEL=small|tiny|…`)
- **Alignment**: Needleman-Wunsch word matching, linear gap interpolation, cue timing policy (tail 120 ms, min gap 50 ms, min 700 ms, max 8 s)
- **Extras**: video preview (ffmpeg frame extraction + subtitle overlay), timeline with draggable cue blocks (move/resize timings), project manager (auto-save, rename, delete, reopen), Gemini SRT generation with model fallback chain + key test, SRT + WebVTT export, undo/redo (Ctrl+Z/Y), copy/paste cue (Ctrl+C/V), add/split at playhead (N), merge prev/next, volume/mute, playback speed (0.5×–2×), active cue preview strip, drag & drop files, optional Demucs vocal separation, Whisper guided-prompt fallback, glass theme (midnight palette, Inter + JetBrains Mono)

## Phases

- **F0** skeleton ✔ · **F1** domain + UI + Whisper pipeline ✔ · **F2** waveform, playback, editing ✔ · **F3** Gemini, history, VTT, packaging ✔ (vocal separation pending)

## Run

```bash
cargo run                          # GUI
cargo run -- file.srt audio.mp3    # GUI with files
cargo run -- align audio.mp3 file.srt out.srt   # headless CLI
cargo test                         # 68 unit tests
```

## Package

- Linux: `./build/package_linux.sh [--install]` → `dist/sincro-linux-x86_64.tar.gz` (+ `.desktop`, icon, `install.sh`)
- Windows: `cargo build --release && makensis build\installer_windows.nsi` (NSIS 3.x) → `dist\Sincro-0.1.0-windows-x64-setup.exe`

## Data

- `~/.local/share/sincro/models/` — ggml Whisper models
- `~/.local/share/sincro/settings.json` — Gemini API key/model, transparency
- `~/.local/share/sincro/recent.json` — recent projects
