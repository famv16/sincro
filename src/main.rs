use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, RichText, Sense, Stroke};

use sincro::audio::{compute_peaks, load_mono_16k};
use sincro::domain::aligner::{AlignStats, align_srt_with_words};
use sincro::domain::edit::{delete_cue, merge_with_next, split_cue};
use sincro::domain::srt::{SrtCue, SrtFile, ms_to_timestamp, parse_srt, serialize_srt};
use sincro::player::Player;
use sincro::whisper::{DEFAULT_MODEL, ensure_model, transcribe_words};

const BG: Color32 = Color32::from_rgb(12, 14, 20);
const PANEL: Color32 = Color32::from_rgb(21, 24, 33);
const CARD: Color32 = Color32::from_rgb(21, 24, 33);
const CARD_ACTIVE: Color32 = Color32::from_rgb(27, 31, 51);
const BORDER: Color32 = Color32::from_rgb(37, 42, 59);
const ACCENT: Color32 = Color32::from_rgb(99, 102, 241);
const ACCENT_HOVER: Color32 = Color32::from_rgb(129, 140, 248);
const TEXT: Color32 = Color32::from_rgb(241, 245, 249);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const DIM: Color32 = Color32::from_rgb(100, 116, 139);
const WARN: Color32 = Color32::from_rgb(245, 158, 11);
const OK: Color32 = Color32::from_rgb(52, 211, 153);
const BAD: Color32 = Color32::from_rgb(248, 113, 113);
const WAVE_BASE: Color32 = Color32::from_rgb(59, 69, 89);
const WAVE_PLAYED: Color32 = Color32::from_rgb(99, 102, 241);
const WAVE_REGION: Color32 = Color32::from_rgb(199, 210, 254);
const PLAYHEAD: Color32 = Color32::from_rgb(248, 113, 113);

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 34, 48);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(30, 34, 48);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = CARD_ACTIVE;
    visuals.widgets.hovered.weak_bg_fill = CARD_ACTIVE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(visuals);
}

enum Msg {
    Progress(f32, String),
    Done(Box<Result<(SrtFile, AlignStats), String>>),
    AudioLoaded(Box<Result<(Vec<f32>, Vec<f32>), String>>),
}

struct App {
    srt: Option<SrtFile>,
    path: Option<PathBuf>,
    audio: Option<PathBuf>,
    samples: Option<Arc<Vec<f32>>>,
    peaks: Vec<f32>,
    duration: f64,
    player: Option<Player>,
    local_pos: f64,
    loop_enabled: bool,
    warnings: Vec<String>,
    selected: Option<usize>,
    status: String,
    progress: f32,
    stage: String,
    stats: Option<AlignStats>,
    rx: Option<Receiver<Msg>>,
    undo: Vec<Vec<SrtCue>>,
    redo: Vec<Vec<SrtCue>>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            srt: None,
            path: None,
            audio: None,
            samples: None,
            peaks: Vec::new(),
            duration: 0.0,
            player: None,
            local_pos: 0.0,
            loop_enabled: false,
            warnings: Vec::new(),
            selected: None,
            status: "Abrí un archivo .SRT para empezar".to_string(),
            progress: 0.0,
            stage: String::new(),
            stats: None,
            rx: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl App {
    fn open_srt(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(content) => match parse_srt(&content, path.to_str()) {
                Ok(file) => {
                    self.warnings = file.validate();
                    self.status = format!("{} subtítulos cargados", file.cues.len());
                    self.srt = Some(file);
                    self.selected = None;
                    self.path = Some(path);
                    self.stats = None;
                    self.undo.clear();
                    self.redo.clear();
                }
                Err(err) => self.status = format!("Error al leer el SRT: {err}"),
            },
            Err(err) => self.status = format!("No se pudo abrir el archivo: {err}"),
        }
    }

    fn open_audio(&mut self, path: PathBuf) {
        self.audio = Some(path.clone());
        self.samples = None;
        self.peaks.clear();
        self.player = None;
        self.local_pos = 0.0;
        self.duration = 0.0;
        self.status = format!("Decodificando audio: {}", path.display());
        self.stage = "Decodificando audio…".to_string();
        let (tx, rx) = channel::<Msg>();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let result = load_mono_16k(&path).map(|samples| {
                let peaks = compute_peaks(&samples, 2000);
                (samples, peaks)
            });
            let _ = tx.send(Msg::AudioLoaded(Box::new(result)));
        });
    }

    fn install_audio(&mut self, samples: Vec<f32>, peaks: Vec<f32>) {
        self.duration = samples.len() as f64 / 16_000.0;
        let samples = Arc::new(samples);
        self.local_pos = 0.0;
        match Player::new(samples.as_ref().clone(), 16_000) {
            Ok(player) => {
                if self.loop_enabled {
                    player.set_loop(self.current_loop_range());
                }
                self.player = Some(player);
                self.status = format!("Audio listo: {:.0} s", self.duration);
            }
            Err(err) => {
                self.status = format!(
                    "Audio cargado ({:.0} s) — sin salida de audio: {err}",
                    self.duration
                );
                self.player = None;
            }
        }
        self.samples = Some(samples);
        self.peaks = peaks;
    }

    fn playhead(&self) -> f64 {
        match &self.player {
            Some(p) => p.position(),
            None => self.local_pos,
        }
    }

    fn seek(&mut self, seconds: f64) {
        let max = if self.duration > 0.0 {
            self.duration
        } else {
            0.0
        };
        let s = seconds.clamp(0.0, max);
        match &self.player {
            Some(p) => p.seek(s),
            None => self.local_pos = s,
        }
    }

    fn is_playing(&self) -> bool {
        self.player
            .as_ref()
            .map(|p| p.is_playing())
            .unwrap_or(false)
    }

    fn toggle_play(&mut self) {
        if let Some(p) = &self.player {
            p.toggle();
        }
    }

    fn current_loop_range(&self) -> Option<(f64, f64)> {
        if !self.loop_enabled {
            return None;
        }
        let cue = self
            .selected
            .and_then(|i| self.srt.as_ref().and_then(|s| s.cues.get(i)));
        match cue {
            Some(c) => Some((c.start_ms as f64 / 1000.0, c.end_ms as f64 / 1000.0)),
            None if self.duration > 0.0 => Some((0.0, self.duration)),
            None => None,
        }
    }

    fn refresh_loop(&mut self) {
        if let Some(p) = &self.player {
            p.set_loop(self.current_loop_range());
        }
    }

    fn export_to(&mut self, path: PathBuf) {
        let Some(srt) = &self.srt else { return };
        match std::fs::write(&path, serialize_srt(srt)) {
            Ok(()) => {
                self.status = format!("Exportado a {}", path.display());
                self.path = Some(path);
            }
            Err(err) => self.status = format!("No se pudo exportar: {err}"),
        }
    }

    fn start_alignment(&mut self) {
        let (Some(srt), Some(audio)) = (self.srt.clone(), self.audio.clone()) else {
            return;
        };
        let (tx, rx) = channel::<Msg>();
        self.rx = Some(rx);
        self.progress = 0.0;
        self.stage = "Decodificando audio…".to_string();
        self.stats = None;

        let model = std::env::var("SINCRO_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string());
        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let tx_send = tx.clone();
            let tx_whisper = tx.clone();
            let send = move |p: f32, s: &str| {
                let _ = tx_send.send(Msg::Progress(p, s.to_string()));
            };
            let result = (|| -> Result<(SrtFile, AlignStats), String> {
                let samples = load_mono_16k(&audio)?;
                send(0.05, "Preparando modelo de Whisper…");
                let model_path = ensure_model(&model, |done, total| {
                    let p = match total {
                        Some(total) if total > 0 => 0.05 + 0.10 * (done as f32 / total as f32),
                        _ => 0.10,
                    };
                    let _ = tx_whisper.clone().send(Msg::Progress(
                        p,
                        format!("Descargando modelo… {:.0} MB", done as f32 / 1_048_576.0),
                    ));
                })?;
                send(0.16, "Transcribiendo con Whisper…");
                let whisper_words = transcribe_words(
                    &samples,
                    &model_path,
                    Arc::new(move |pct: i32| {
                        let p = 0.16 + 0.60 * (pct.clamp(0, 100) as f32 / 100.0);
                        let _ =
                            tx.send(Msg::Progress(p, "Transcribiendo con Whisper…".to_string()));
                    }),
                )?;
                send(0.80, "Alineando subtítulos…");
                align_srt_with_words(&srt, &whisper_words)
            })();
            let _ = tx_progress.send(Msg::Done(Box::new(result)));
        });
    }

    fn undo(&mut self) {
        let Some(prev) = self.undo.pop() else { return };
        if let Some(srt) = &mut self.srt {
            self.redo.push(srt.cues.clone());
            srt.cues = prev;
            self.warnings = srt.validate();
            self.clamp_selection();
            self.status = "Deshacer aplicado".to_string();
        }
    }

    fn redo(&mut self) {
        let Some(next) = self.redo.pop() else { return };
        if let Some(srt) = &mut self.srt {
            self.undo.push(srt.cues.clone());
            srt.cues = next;
            self.warnings = srt.validate();
            self.clamp_selection();
            self.status = "Rehacer aplicado".to_string();
        }
    }

    fn clamp_selection(&mut self) {
        let len = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        if len == 0 {
            self.selected = None;
        } else if let Some(i) = self.selected {
            if i >= len {
                self.selected = Some(len - 1);
            }
        }
    }

    fn split_at_playhead(&mut self) {
        let Some(idx) = self.selected else {
            return;
        };
        let at_ms = (self.playhead() * 1000.0).round() as i64;
        let Some(srt) = self.srt.clone() else {
            return;
        };
        let mut cues = srt.cues.clone();
        match split_cue(&mut cues, idx, at_ms) {
            Ok(()) => {
                self.undo.push(srt.cues);
                self.redo.clear();
                if let Some(s) = &mut self.srt {
                    s.cues = cues;
                    self.warnings = s.validate();
                }
                self.selected = Some(idx + 1);
                self.status = "Subtítulo partido".to_string();
            }
            Err(err) => self.status = format!("No se pudo partir: {err}"),
        }
    }

    fn merge_selected(&mut self) {
        let (Some(idx), Some(srt)) = (self.selected, self.srt.clone()) else {
            return;
        };
        let mut cues = srt.cues.clone();
        match merge_with_next(&mut cues, idx) {
            Ok(()) => {
                self.undo.push(srt.cues);
                self.redo.clear();
                if let Some(s) = &mut self.srt {
                    s.cues = cues;
                    self.warnings = s.validate();
                }
                self.clamp_selection();
                self.status = "Subtítulo fusionado con el siguiente".to_string();
            }
            Err(err) => self.status = format!("No se pudo fusionar: {err}"),
        }
    }

    fn delete_selected(&mut self) {
        let (Some(idx), Some(srt)) = (self.selected, self.srt.clone()) else {
            return;
        };
        let mut cues = srt.cues.clone();
        match delete_cue(&mut cues, idx) {
            Ok(()) => {
                self.undo.push(srt.cues);
                self.redo.clear();
                if let Some(s) = &mut self.srt {
                    s.cues = cues;
                    self.warnings = s.validate();
                }
                self.clamp_selection();
                self.status = "Subtítulo borrado".to_string();
            }
            Err(err) => self.status = format!("No se pudo borrar: {err}"),
        }
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else { return };
        let mut events = Vec::new();
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(msg) => events.push(msg),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        let mut done = disconnected;
        for msg in events {
            match msg {
                Msg::Progress(p, stage) => {
                    self.progress = p;
                    self.stage = stage;
                }
                Msg::AudioLoaded(result) => {
                    done = true;
                    match *result {
                        Ok((samples, peaks)) => {
                            self.stage.clear();
                            self.install_audio(samples, peaks);
                        }
                        Err(err) => {
                            self.stage.clear();
                            self.status = format!("Error al cargar el audio: {err}");
                        }
                    }
                }
                Msg::Done(result) => {
                    done = true;
                    match *result {
                        Ok((srt, stats)) => {
                            self.warnings = srt.validate();
                            self.status = format!(
                                "Alineado: {} palabras, {} interpoladas ({} cues)",
                                stats.total_words,
                                stats.missed_words,
                                srt.cues.len()
                            );
                            self.srt = Some(srt);
                            self.stats = Some(stats);
                        }
                        Err(err) => {
                            self.status = format!("Error al alinear: {err}");
                        }
                    }
                }
            }
        }
        if done {
            self.progress = 0.0;
            self.stage.clear();
        } else {
            self.rx = Some(rx);
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn running(&self) -> bool {
        self.rx.is_some()
    }
}

fn draw_waveform(
    ui: &mut egui::Ui,
    peaks: &[f32],
    duration: f64,
    pos: f64,
    region: Option<(f64, f64)>,
) -> egui::Response {
    let width = ui.available_width();
    let height = 132.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let painter = ui.painter_at(rect);

    // center axis
    let mid = rect.center().y;
    painter.line_segment(
        [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
        Stroke::new(1.0, BORDER),
    );

    let dur = duration.max(0.001);
    let bar_w = 3.0;
    let pitch = 6.0;
    let max_half = height * 0.5 - 16.0;
    let cols = ((width - 8.0) / pitch).floor().max(1.0) as usize;
    let inner_left = rect.left() + 4.0;

    // region frame
    if let Some((a, b)) = region {
        let x1 = inner_left + (a / dur) as f32 * (width - 8.0);
        let x2 = inner_left + (b / dur) as f32 * (width - 8.0);
        let r = egui::Rect::from_min_max(
            egui::pos2(x1, rect.top() + 4.0),
            egui::pos2(x2.max(x1 + 2.0), rect.bottom() - 22.0),
        );
        painter.rect_filled(
            r,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(99, 102, 241, 26),
        );
        painter.rect_stroke(
            r,
            CornerRadius::same(6),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(165, 180, 252, 150)),
            egui::StrokeKind::Middle,
        );
    }

    // bars
    for c in 0..cols {
        let t = (c as f32 + 0.5) / cols as f32;
        let peak_idx = ((t * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
        let amp = peaks.get(peak_idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let half = (amp * max_half).max(2.0);
        let x = inner_left + c as f32 * pitch;
        let time_s = t as f64 * dur;
        let in_region = region.is_some_and(|(a, b)| time_s >= a && time_s <= b);
        let color = if in_region {
            WAVE_REGION
        } else if time_s <= pos {
            WAVE_PLAYED
        } else {
            WAVE_BASE
        };
        let r =
            egui::Rect::from_min_max(egui::pos2(x, mid - half), egui::pos2(x + bar_w, mid + half));
        painter.rect_filled(r, CornerRadius::same(2), color);
    }

    // time ticks
    let ticks = 5;
    for i in 0..=ticks {
        let t = dur * i as f64 / ticks as f64;
        let x = inner_left + (t / dur) as f32 * (width - 8.0);
        painter.line_segment(
            [
                egui::pos2(x, rect.bottom() - 16.0),
                egui::pos2(x, rect.bottom() - 4.0),
            ],
            Stroke::new(1.0, Color32::from_rgb(35, 40, 56)),
        );
        painter.text(
            egui::pos2(x, rect.bottom() - 2.0),
            Align2::CENTER_BOTTOM,
            format!("{:.0}:{:02}", (t / 60.0) as i64, (t % 60.0) as i64),
            FontId::monospace(10.0),
            DIM,
        );
    }

    // playhead
    let px = inner_left + (pos / dur).clamp(0.0, 1.0) as f32 * (width - 8.0);
    painter.line_segment(
        [
            egui::pos2(px, rect.top()),
            egui::pos2(px, rect.bottom() - 16.0),
        ],
        Stroke::new(2.0, PLAYHEAD),
    );
    let pill =
        egui::Rect::from_center_size(egui::pos2(px, rect.top() + 14.0), egui::vec2(64.0, 16.0));
    painter.rect_filled(pill, CornerRadius::same(8), Color32::from_black_alpha(215));
    painter.text(
        pill.center(),
        Align2::CENTER_CENTER,
        ms_to_timestamp((pos * 1000.0) as i64),
        FontId::monospace(10.0),
        Color32::from_rgb(254, 202, 202),
    );

    response
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        apply_theme(ui.ctx());
        self.poll_worker(ui.ctx());
        if self.is_playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }

        // Keyboard shortcuts (when not typing in a text field)
        let typing = ui.ctx().text_edit_focused();
        if !typing {
            let keys: Vec<egui::Key> = ui.ctx().input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key, pressed: true, ..
                        } => Some(*key),
                        _ => None,
                    })
                    .collect()
            });
            for key in keys {
                match key {
                    egui::Key::Space => self.toggle_play(),
                    egui::Key::ArrowUp => {
                        if let Some(srt) = &self.srt {
                            let n = srt.cues.len();
                            if n > 0 {
                                self.selected = Some(match self.selected {
                                    Some(i) if i > 0 => i - 1,
                                    _ => 0,
                                });
                                self.refresh_loop();
                            }
                        }
                    }
                    egui::Key::ArrowDown => {
                        if let Some(srt) = &self.srt {
                            let n = srt.cues.len();
                            if n > 0 {
                                self.selected = Some(match self.selected {
                                    Some(i) if i + 1 < n => i + 1,
                                    _ => n - 1,
                                });
                                self.refresh_loop();
                            }
                        }
                    }
                    egui::Key::L => {
                        self.loop_enabled = !self.loop_enabled;
                        self.refresh_loop();
                    }
                    _ => {}
                }
            }
        }

        // ---------------- Top toolbar ----------------
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sincro").size(20.0).strong().color(TEXT));
                    ui.label(
                        RichText::new("alineador de subtítulos")
                            .size(12.0)
                            .color(DIM),
                    );
                    if let Some(path) = &self.path {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        ui.label(
                            RichText::new(name)
                                .size(12.0)
                                .color(MUTED)
                                .background_color(Color32::from_rgb(30, 34, 48)),
                        );
                    }
                    ui.add_space(12.0);

                    if ui
                        .add(egui::Button::new(RichText::new("Abrir SRT").strong()).fill(ACCENT))
                        .clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Subtítulos SRT", &["srt"])
                            .pick_file()
                    {
                        self.open_srt(path);
                    }
                    if ui.button("Abrir audio…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Audio", &["wav", "mp3", "flac", "ogg", "m4a"])
                            .pick_file()
                    {
                        self.open_audio(path);
                    }
                    ui.add_enabled_ui(
                        self.srt.is_some() && self.audio.is_some() && !self.running(),
                        |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Alinear con Whisper").strong(),
                                    )
                                    .fill(Color32::from_rgb(30, 90, 70)),
                                )
                                .clicked()
                            {
                                self.start_alignment();
                            }
                        },
                    );
                    ui.add_enabled_ui(self.srt.is_some(), |ui| {
                        if ui.button("Exportar SRT…").clicked() {
                            let suggested = self
                                .path
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .and_then(|n| n.to_str())
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| "salida.srt".to_string());
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Subtítulos SRT", &["srt"])
                                .set_file_name(&suggested)
                                .save_file()
                            {
                                self.export_to(path);
                            }
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(srt) = &self.srt {
                            ui.label(
                                RichText::new(format!("{} cues", srt.cues.len()))
                                    .color(OK)
                                    .strong(),
                            );
                            ui.label(RichText::new("·").color(DIM));
                            ui.add_enabled_ui(!self.undo.is_empty(), |ui| {
                                if ui.button("Deshacer").clicked() {
                                    self.undo();
                                }
                            });
                            ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
                                if ui.button("Rehacer").clicked() {
                                    self.redo();
                                }
                            });
                        }
                    });
                });
            });

        // ---------------- Bottom status ----------------
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 6))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                if self.running() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&self.stage).size(12.0).color(TEXT));
                        ui.add(
                            egui::ProgressBar::new(self.progress)
                                .desired_width(240.0)
                                .animate(true),
                        );
                        ui.label(
                            RichText::new(format!("{:.0}%", self.progress * 100.0))
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status).size(12.0).color(MUTED));
                    if let Some(audio) = &self.audio {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("♪ {}", audio.display()))
                                    .size(12.0)
                                    .color(DIM),
                            );
                        });
                    }
                });
            });

        // ---------------- Right inspector ----------------
        let mut do_split = false;
        let mut do_merge = false;
        let mut do_delete = false;
        if self.srt.is_some() {
            egui::Panel::right("inspector")
                .resizable(false)
                .exact_size(280.0)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(16, 19, 27))
                        .inner_margin(egui::Margin::symmetric(14, 14)),
                )
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("SUBTÍTULO SELECCIONADO")
                            .size(10.0)
                            .color(DIM)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    if let Some(i) = self.selected
                        && let Some(srt) = &self.srt
                        && let Some(cue) = srt.cues.get(i)
                    {
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&cue.text).size(14.0).strong());
                                ui.add_space(6.0);
                                for (k, v) in [
                                    ("Inicio", ms_to_timestamp(cue.start_ms)),
                                    ("Fin", ms_to_timestamp(cue.end_ms)),
                                    ("Duración", format!("{} ms", cue.duration_ms())),
                                    (
                                        "Palabras",
                                        format!("{}", cue.text.split_whitespace().count()),
                                    ),
                                ] {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(k).size(11.0).color(DIM));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(v)
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(TEXT),
                                                );
                                            },
                                        );
                                    });
                                }
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(self.audio.is_some(), |ui| {
                                if ui.button("Partir aquí").clicked() {
                                    do_split = true;
                                }
                            });
                            if ui.button("Fusionar ↓").clicked() {
                                do_merge = true;
                            }
                            if ui.button("Borrar").clicked() {
                                do_delete = true;
                            }
                        });
                    } else {
                        ui.label(
                            RichText::new("Elegí un subtítulo de la lista")
                                .size(12.0)
                                .color(DIM),
                        );
                    }

                    ui.add_space(14.0);
                    ui.label(RichText::new("RESUMEN").size(10.0).color(DIM).strong());
                    ui.add_space(6.0);
                    if let Some(stats) = &self.stats {
                        ui.horizontal(|ui| {
                            stat_box(ui, &stats.total_words.to_string(), "palabras", TEXT);
                            stat_box(ui, &stats.matched_words.to_string(), "emparejadas", OK);
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            stat_box(ui, &stats.missed_words.to_string(), "interpoladas", WARN);
                            stat_box(ui, &self.warnings.len().to_string(), "advertencias", BAD);
                        });
                    } else {
                        ui.label(
                            RichText::new("Alinear con Whisper para ver estadísticas")
                                .size(12.0)
                                .color(DIM),
                        );
                    }

                    ui.add_space(14.0);
                    ui.label(RichText::new("ATAJOS").size(10.0).color(DIM).strong());
                    ui.add_space(4.0);
                    for (k, v) in [
                        ("Reproducir / pausar", "Espacio"),
                        ("Cue anterior / siguiente", "↑ ↓"),
                        ("Loop del cue", "L"),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(k).size(11.0).color(MUTED));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new(v).size(10.0).color(DIM));
                                },
                            );
                        });
                    }
                });
        }
        if do_split {
            self.split_at_playhead();
        }
        if do_merge {
            self.merge_selected();
        }
        if do_delete {
            self.delete_selected();
        }

        // ---------------- Central panel ----------------
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(14)))
            .show(ui, |ui| {
                if self.srt.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(70.0);
                            ui.label(RichText::new("Sincro").size(44.0).strong().color(TEXT));
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Alineá tus subtítulos con el audio. Nativo, rápido, sin navegador.")
                                    .size(15.0)
                                    .color(MUTED),
                            );
                            ui.add_space(28.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("  Abrir archivo .SRT  ").size(16.0).strong(),
                                    )
                                    .fill(ACCENT),
                                )
                                .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Subtítulos SRT", &["srt"])
                                    .pick_file()
                            {
                                self.open_srt(path);
                            }
                        });
                    });
                    return;
                }

                // ---- Waveform card ----
                let pos = self.playhead();
                let region = self
                    .selected
                    .and_then(|i| self.srt.as_ref().and_then(|s| s.cues.get(i)))
                    .map(|c| (c.start_ms as f64 / 1000.0, c.end_ms as f64 / 1000.0));

                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let badge = if self.stats.is_some() { "ALINEADO" } else { "SRT CARGADO" };
                            ui.label(
                                RichText::new(badge)
                                    .size(10.0)
                                    .strong()
                                    .color(Color32::from_rgb(165, 180, 253))
                                    .background_color(Color32::from_rgba_unmultiplied(99, 102, 241, 36)),
                            );
                            let dur = self.duration;
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    ms_to_timestamp((pos * 1000.0) as i64),
                                    ms_to_timestamp((dur * 1000.0) as i64)
                                ))
                                .size(12.0)
                                .monospace()
                                .color(TEXT),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if self.audio.is_some() {
                                    ui.label(
                                        RichText::new(
                                            self.audio
                                                .as_ref()
                                                .and_then(|p| p.file_name())
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("audio"),
                                        )
                                        .size(11.0)
                                        .color(DIM),
                                    );
                                }
                            });
                        });

                        ui.add_space(4.0);
                        if self.peaks.is_empty() {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 132.0),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(17, 20, 28));
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                if self.audio.is_some() {
                                    "Decodificando audio…"
                                } else {
                                    "Abrí un audio para ver la onda y reproducir"
                                },
                                FontId::proportional(13.0),
                                DIM,
                            );
                        } else {
                            let resp = draw_waveform(ui, &self.peaks, self.duration, pos, region);
                            if resp.clicked()
                                && let Some(p) = resp.interact_pointer_pos()
                            {
                                let rel = (p.x - (resp.rect.left() + 4.0)) / (resp.rect.width() - 8.0);
                                let t = rel.clamp(0.0, 1.0) as f64 * self.duration;
                                self.seek(t);
                            }
                        }

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let has_audio = self.player.is_some();
                            ui.add_enabled_ui(has_audio, |ui| {
                                if ui.button("« 2 s").clicked() {
                                    self.seek(self.playhead() - 2.0);
                                }
                                let label = if self.is_playing() { "⏸ Pausar" } else { "▶ Reproducir" };
                                if ui
                                    .add(egui::Button::new(RichText::new(label).strong()).fill(ACCENT))
                                    .clicked()
                                {
                                    self.toggle_play();
                                }
                                if ui.button("2 s »").clicked() {
                                    self.seek(self.playhead() + 2.0);
                                }
                            });
                            ui.add_enabled_ui(has_audio, |ui| {
                                let loop_text = if self.loop_enabled { "⟲ Loop ON" } else { "⟲ Loop" };
                                if ui.button(loop_text).clicked() {
                                    self.loop_enabled = !self.loop_enabled;
                                    self.refresh_loop();
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if self.duration > 0.0 {
                                    ui.label(
                                        RichText::new(format!("{:.1} s · 16 kHz mono", self.duration))
                                            .size(11.0)
                                            .color(DIM),
                                    );
                                }
                            });
                        });
                    });

                ui.add_space(8.0);

                // ---- warnings ----
                if !self.warnings.is_empty() {
                    egui::Frame::new()
                        .fill(Color32::from_rgb(40, 32, 12))
                        .stroke(Stroke::new(1.0, WARN))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "⚠ {} advertencias de formato en el SRT",
                                    self.warnings.len()
                                ))
                                .color(WARN)
                                .strong(),
                            );
                            for w in self.warnings.iter().take(3) {
                                ui.label(RichText::new(w).size(11.0).color(WARN));
                            }
                        });
                    ui.add_space(8.0);
                }

                // ---- cue list ----
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Subtítulos").size(13.0).strong());
                    let count = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
                    ui.label(RichText::new(format!("{} cues", count)).size(11.0).color(DIM));
                });
                ui.add_space(4.0);

                let Some(srt) = self.srt.as_mut() else { return };
                let selected = &mut self.selected;
                let play_s = pos;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, cue) in srt.cues.iter_mut().enumerate() {
                        let is_selected = *selected == Some(i);
                        let active = play_s >= cue.start_ms as f64 / 1000.0
                            && play_s <= cue.end_ms as f64 / 1000.0;
                        let fill = if is_selected { CARD_ACTIVE } else { CARD };
                        let stroke = if is_selected {
                            Stroke::new(1.0, ACCENT)
                        } else if active {
                            Stroke::new(1.0, Color32::from_rgb(99, 102, 241))
                        } else {
                            Stroke::new(1.0, BORDER)
                        };

                        let frame_resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_top(|ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(190.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "#{:03}  ·  {} ms",
                                                cue.index,
                                                cue.duration_ms()
                                            ))
                                            .size(11.0)
                                            .color(DIM),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} → {}",
                                                ms_to_timestamp(cue.start_ms),
                                                ms_to_timestamp(cue.end_ms)
                                            ))
                                            .size(11.0)
                                            .monospace()
                                            .color(TEXT),
                                        );
                                    });
                                    ui.add_space(12.0);
                                    ui.add(
                                        egui::TextEdit::multiline(&mut cue.text)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(2)
                                            .text_color(TEXT),
                                    );
                                });
                            });
                        // click on the tag/duration area selects the cue
                        let resp = frame_resp.response.interact(Sense::click());
                        if resp.clicked() && *selected != Some(i) {
                            *selected = Some(i);
                        }
                        ui.add_space(6.0);
                    }
                });
            });
    }
}

fn stat_box(ui: &mut egui::Ui, value: &str, label: &str, color: Color32) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(104.0);
                ui.label(RichText::new(value).size(17.0).strong().color(color));
                ui.label(RichText::new(label).size(10.0).color(DIM));
            });
        });
}

fn run_cli(args: &[String]) -> Result<(), String> {
    let (Some(audio), Some(srt_path), Some(out)) = (args.first(), args.get(1), args.get(2)) else {
        return Err("uso: sincro align <audio> <srt> <salida.srt>".to_string());
    };
    let content = std::fs::read_to_string(srt_path).map_err(|e| e.to_string())?;
    let srt = parse_srt(&content, None)?;
    eprintln!("decodificando audio {audio}…");
    let samples = load_mono_16k(Path::new(audio))?;
    eprintln!("audio: {:.1} s a 16 kHz", samples.len() as f32 / 16000.0);
    let model = std::env::var("SINCRO_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string());
    let model_path = ensure_model(&model, |done, total| {
        if let Some(total) = total {
            if done % (5 * 1_048_576) < 65_536 {
                eprintln!(
                    "modelo {:.0}/{:.0} MB",
                    done as f32 / 1_048_576.0,
                    total as f32 / 1_048_576.0
                );
            }
        }
    })?;
    eprintln!("transcribiendo con whisper ({model})…");
    let words = transcribe_words(
        &samples,
        &model_path,
        Arc::new(|pct| {
            if pct % 10 == 0 {
                eprintln!("  {pct}%");
            }
        }),
    )?;
    eprintln!("whisper devolvió {} palabras", words.len());
    let (aligned, stats) = align_srt_with_words(&srt, &words)?;
    std::fs::write(out, serialize_srt(&aligned)).map_err(|e| e.to_string())?;
    println!(
        "ok: {} palabras, {} emparejadas, {} interpoladas → {out}",
        stats.total_words, stats.matched_words, stats.missed_words
    );
    Ok(())
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|a| a == "align").unwrap_or(false) {
        if let Err(err) = run_cli(&args[1..]) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let initial_srt = args.first().map(PathBuf::from);
    let initial_audio = args.get(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sincro")
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Sincro",
        options,
        Box::new(move |_cc| {
            let mut app = App::default();
            if let Some(path) = initial_srt {
                app.open_srt(path);
            }
            if let Some(audio) = initial_audio {
                app.open_audio(audio);
            }
            Ok(Box::new(app))
        }),
    )
}
