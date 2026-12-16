# sincro

Native desktop app (Linux and Windows) to align subtitle files (`.srt`) with audio/video soundtracks, written in Rust.

## What it does

Given an audio track and a subtitle file whose timing drifted (different frame rate, cut segments, re-encoded versions), `sincro` re-aligns each subtitle cue to the moment it is actually spoken, using speech recognition as the reference.

## Stack

- **Language**: Rust, no web stack (no browser, no HTTP server, no HTML).
- **GUI**: [`egui`](https://github.com/emilk/egui) / `eframe` — immediate-mode native UI.
- **Speech recognition (planned)**: [`whisper-rs`](https://github.com/tazz4843/whisper-rs) (Whisper bindings).
- **Alignment**: Needleman-Wunsch sequence alignment with gap interpolation and a per-cue timing policy.
- **Audio (planned)**: `symphonia` / `cpal` / `rodio`; formats `.wav`, `.mp3`, `.flac`, `.ogg`, `.m4a`.

## Roadmap

- **F0** — skeleton: native window that builds and runs.
- **F1** — MVP: open audio + SRT, cue table, align with Whisper (with progress), export SRT, algorithm tests.
- **F2** — editor: waveform, playback, split/merge/undo/reorder.
- **F3** — parity: Gemini generation, project history, optional vocal separation, VTT export, Linux (.deb/AppImage) and Windows (NSIS) installers.

## Run

```sh
cargo run
```
