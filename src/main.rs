use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui;
use egui::{
    Align2, Color32, CornerRadius, FontFamily, FontId, RichText, Sense, Stroke, ViewportCommand,
};

use sincro::audio::{compute_peaks, load_mono_16k};
use sincro::domain::aligner::{AlignStats, align_srt_with_words};
use sincro::domain::edit::{delete_cue, merge_with_next, move_cue, split_cue};
use sincro::domain::srt::{SrtCue, SrtFile, ms_to_timestamp, parse_srt, serialize_srt};
use sincro::domain::vtt::serialize_vtt;
use sincro::gemini::generate_srt;
use sincro::player::Player;
use sincro::settings::{
    RecentEntry, Settings, load_recent, load_settings, save_recent, save_settings, upsert_recent,
};
use sincro::whisper::{DEFAULT_MODEL, ensure_model, transcribe_words};

const ACCENT: Color32 = Color32::from_rgb(99, 102, 241);
const ACCENT_HOVER: Color32 = Color32::from_rgb(129, 140, 248);
const TEXT: Color32 = Color32::from_rgb(241, 245, 249);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const DIM: Color32 = Color32::from_rgb(100, 116, 139);
const WARN: Color32 = Color32::from_rgb(245, 158, 11);
const OK: Color32 = Color32::from_rgb(52, 211, 153);
const BAD: Color32 = Color32::from_rgb(248, 113, 113);
const BORDER: Color32 = Color32::from_rgb(37, 42, 59);
const WAVE_BASE: Color32 = Color32::from_rgb(59, 69, 89);
const WAVE_PLAYED: Color32 = Color32::from_rgb(99, 102, 241);
const WAVE_REGION: Color32 = Color32::from_rgb(199, 210, 254);
const PLAYHEAD: Color32 = Color32::from_rgb(248, 113, 113);

fn glass(transparent: bool, r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    if transparent {
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    } else {
        Color32::from_rgb(r, g, b)
    }
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(
            name.to_owned(),
            Arc::new(egui::FontData::from_static(bytes)),
        );
    };
    add(
        "inter-medium",
        include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    );
    add(
        "inter-regular",
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    );
    add(
        "inter-semibold",
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    );
    add(
        "inter-bold",
        include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    );
    add(
        "jbm",
        include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    );
    add(
        "jbm-medium",
        include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
    );

    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        list.insert(0, "inter-medium".to_owned());
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        list.insert(0, "jbm".to_owned());
    }
    fonts.families.insert(
        FontFamily::Name("bold".into()),
        vec![
            "inter-bold".to_owned(),
            "inter-semibold".to_owned(),
            "inter-medium".to_owned(),
        ],
    );
    fonts.families.insert(
        FontFamily::Name("regular".into()),
        vec!["inter-regular".to_owned(), "inter-medium".to_owned()],
    );
    ctx.set_fonts(fonts);
}

fn apply_theme(ctx: &egui::Context, transparent: bool) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = glass(transparent, 21, 24, 33, 224);
    visuals.window_fill = glass(transparent, 19, 22, 31, 238);
    visuals.extreme_bg_color = glass(transparent, 14, 16, 24, 220);
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.widgets.inactive.bg_fill = glass(transparent, 30, 34, 48, 200);
    visuals.widgets.inactive.weak_bg_fill = glass(transparent, 30, 34, 48, 200);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(40, 46, 68);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(40, 46, 68);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    ctx.set_visuals(visuals);
}

fn card_frame(transparent: bool) -> egui::Frame {
    egui::Frame::new()
        .fill(glass(transparent, 21, 24, 33, 192))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(70),
        })
}

fn draw_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same((size * 0.28) as u8), ACCENT);
    let heights = [0.34, 0.62, 0.9, 0.58, 0.36];
    let w = size * 0.09;
    for (i, h) in heights.iter().enumerate() {
        let x = rect.left() + size * (0.18 + i as f32 * 0.155);
        let hh = size * 0.62 * h;
        let r = egui::Rect::from_center_size(
            egui::pos2(x + w * 0.5, rect.center().y),
            egui::vec2(w, hh),
        );
        p.rect_filled(
            r,
            CornerRadius::same((w * 0.5) as u8),
            Color32::from_rgb(238, 242, 255),
        );
    }
}

fn window_button(ui: &mut egui::Ui, glyph: &str, close: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 22.0), Sense::click());
    let hovered = resp.hovered();
    let bg = if close && hovered {
        Color32::from_rgb(220, 60, 60)
    } else if hovered {
        Color32::from_rgb(40, 46, 68)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(12.0),
        if close && hovered {
            Color32::WHITE
        } else {
            MUTED
        },
    );
    resp.clicked()
}

fn draw_waveform(
    ui: &mut egui::Ui,
    peaks: &[f32],
    duration: f64,
    pos: f64,
    region: Option<(f64, f64)>,
    view: (f64, f64),
) -> egui::Response {
    let width = ui.available_width();
    let height = 132.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let painter = ui.painter_at(rect);

    let mid = rect.center().y;
    painter.line_segment(
        [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
        Stroke::new(1.0, BORDER),
    );

    let dur = duration.max(0.001);
    let span = (view.1 - view.0).max(0.001);
    let bar_w = 3.0;
    let pitch = 6.0;
    let max_half = height * 0.5 - 16.0;
    let cols = ((width - 8.0) / pitch).floor().max(1.0) as usize;
    let inner_left = rect.left() + 4.0;
    let plot_w = (width - 8.0).max(1.0);
    let time_to_x = |t: f64| inner_left + ((t - view.0) / span).clamp(0.0, 1.0) as f32 * plot_w;

    // region frame
    if let Some((a, b)) = region {
        if b >= view.0 && a <= view.1 {
            let x1 = time_to_x(a);
            let x2 = time_to_x(b).max(x1 + 2.0);
            let r = egui::Rect::from_min_max(
                egui::pos2(x1, rect.top() + 4.0),
                egui::pos2(x2, rect.bottom() - 22.0),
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
    }

    // bars
    for c in 0..cols {
        let t = (c as f32 + 0.5) / cols as f32;
        let time_s = view.0 + t as f64 * span;
        let peak_idx =
            ((time_s / dur * peaks.len() as f64) as usize).min(peaks.len().saturating_sub(1));
        let amp = peaks.get(peak_idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let half = (amp * max_half).max(2.0);
        let x = inner_left + c as f32 * pitch;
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

    // time ticks with a nice step
    let raw = span / 5.0;
    let steps = [
        0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0,
    ];
    let step = steps.iter().copied().find(|s| *s >= raw).unwrap_or(600.0);
    let mut t = (view.0 / step).ceil() * step;
    while t <= view.1 + 1e-6 {
        let x = time_to_x(t);
        painter.line_segment(
            [
                egui::pos2(x, rect.bottom() - 16.0),
                egui::pos2(x, rect.bottom() - 4.0),
            ],
            Stroke::new(1.0, Color32::from_rgb(35, 40, 56)),
        );
        let label = if step < 1.0 {
            format!("{:.1}s", t)
        } else {
            format!("{:.0}:{:02}", (t / 60.0) as i64, (t % 60.0) as i32)
        };
        painter.text(
            egui::pos2(x, rect.bottom() - 2.0),
            Align2::CENTER_BOTTOM,
            label,
            FontId::monospace(10.0),
            DIM,
        );
        t += step;
    }

    // playhead
    if pos >= view.0 && pos <= view.1 {
        let px = time_to_x(pos);
        painter.line_segment(
            [
                egui::pos2(px, rect.top()),
                egui::pos2(px, rect.bottom() - 16.0),
            ],
            Stroke::new(2.0, PLAYHEAD),
        );
        let pill = egui::Rect::from_center_size(
            egui::pos2(
                px.clamp(rect.left() + 36.0, rect.right() - 36.0),
                rect.top() + 14.0,
            ),
            egui::vec2(66.0, 16.0),
        );
        painter.rect_filled(pill, CornerRadius::same(8), Color32::from_black_alpha(215));
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            ms_to_timestamp((pos * 1000.0) as i64),
            FontId::monospace(10.0),
            Color32::from_rgb(254, 202, 202),
        );
    }

    response
}

enum Msg {
    Progress(f32, String),
    Done(Box<Result<(SrtFile, AlignStats), String>>),
    AudioLoaded(Box<Result<(Vec<f32>, Vec<f32>), String>>),
}

struct App {
    srt: Option<SrtFile>,
    path: Option<PathBuf>,
    srt_source: Option<PathBuf>,
    audio: Option<PathBuf>,
    samples: Option<Arc<Vec<f32>>>,
    peaks: Vec<f32>,
    duration: f64,
    player: Option<Player>,
    local_pos: f64,
    loop_enabled: bool,
    zoom: f32,
    warnings: Vec<String>,
    selected: Option<usize>,
    status: String,
    progress: f32,
    stage: String,
    stats: Option<AlignStats>,
    rx: Option<Receiver<Msg>>,
    undo: Vec<Vec<SrtCue>>,
    redo: Vec<Vec<SrtCue>>,
    settings: Settings,
    applied_transparent: bool,
    recent: Vec<RecentEntry>,
    show_settings: bool,
    show_gemini: bool,
    gemini_lyrics: String,
    gemini_busy: bool,
    gemini_rx: Option<Receiver<Result<String, String>>>,
    separate_vocals: bool,
    has_demucs: bool,
    speed: f64,
}

impl Default for App {
    fn default() -> Self {
        let settings = load_settings();
        let recent = load_recent();
        Self {
            srt: None,
            path: None,
            srt_source: None,
            audio: None,
            samples: None,
            peaks: Vec::new(),
            duration: 0.0,
            player: None,
            local_pos: 0.0,
            loop_enabled: false,
            zoom: 1.0,
            warnings: Vec::new(),
            selected: None,
            status: "Abrí un archivo .SRT para empezar".to_string(),
            progress: 0.0,
            stage: String::new(),
            stats: None,
            rx: None,
            undo: Vec::new(),
            redo: Vec::new(),
            applied_transparent: settings.transparent_window,
            settings,
            recent,
            show_settings: false,
            show_gemini: false,
            gemini_lyrics: String::new(),
            gemini_busy: false,
            gemini_rx: None,
            separate_vocals: false,
            has_demucs: std::process::Command::new("demucs")
                .arg("--version")
                .output()
                .is_ok(),
            speed: 1.0,
        }
    }
}

impl App {
    fn remember_recent(&mut self) {
        let Some(srt) = &self.srt_source else { return };
        let name = srt
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("proyecto")
            .to_string();
        let entry = RecentEntry {
            name,
            srt: srt.to_string_lossy().to_string(),
            audio: self.audio.as_ref().map(|a| a.to_string_lossy().to_string()),
        };
        upsert_recent(&mut self.recent, entry);
        let _ = save_recent(&self.recent);
    }

    fn open_srt(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(content) => match parse_srt(&content, path.to_str()) {
                Ok(file) => {
                    self.warnings = file.validate();
                    self.status = format!("{} subtítulos cargados", file.cues.len());
                    self.srt = Some(file);
                    self.selected = None;
                    self.path = Some(path.clone());
                    self.srt_source = Some(path);
                    self.stats = None;
                    self.undo.clear();
                    self.redo.clear();
                    self.remember_recent();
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
        self.zoom = 1.0;
        self.status = format!("Decodificando audio: {}", path.display());
        self.stage = "Decodificando audio…".to_string();
        self.remember_recent();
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
                player.set_speed(self.speed);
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
        let max = self.duration.max(0.0);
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

    fn wave_view(&self) -> (f64, f64) {
        let dur = self.duration.max(0.001);
        if self.zoom <= 1.01 || self.duration <= 0.0 {
            return (0.0, dur);
        }
        let span = (dur / self.zoom as f64).min(dur);
        let center = self
            .selected
            .and_then(|i| self.srt.as_ref().and_then(|s| s.cues.get(i)))
            .map(|c| (c.start_ms + c.end_ms) as f64 / 2000.0)
            .unwrap_or(self.playhead());
        let start = (center - span / 2.0).clamp(0.0, dur - span);
        (start, start + span)
    }

    fn export_to(&mut self, path: PathBuf, vtt: bool) {
        let Some(srt) = &self.srt else { return };
        let content = if vtt {
            serialize_vtt(srt)
        } else {
            serialize_srt(srt)
        };
        match std::fs::write(&path, content) {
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
        let separate = self.separate_vocals && self.has_demucs;
        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let tx_send = tx.clone();
            let tx_whisper = tx.clone();
            let send = move |p: f32, s: &str| {
                let _ = tx_send.send(Msg::Progress(p, s.to_string()));
            };
            let result = (|| -> Result<(SrtFile, AlignStats), String> {
                let samples = if separate {
                    send(0.04, "Separando voz con Demucs…");
                    let out_dir =
                        std::env::temp_dir().join(format!("sincro-demucs-{}", std::process::id()));
                    let status = std::process::Command::new("demucs")
                        .args(["--two-stems", "vocals", "-n", "htdemucs", "-o"])
                        .arg(&out_dir)
                        .arg(&audio)
                        .status()
                        .map_err(|e| format!("no se pudo ejecutar demucs: {e}"))?;
                    if !status.success() {
                        return Err("Demucs falló al separar la voz".to_string());
                    }
                    let stem = audio
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("audio");
                    let vocals = out_dir.join("htdemucs").join(stem).join("vocals.wav");
                    send(0.12, "Cargando voz separada…");
                    load_mono_16k(&vocals)?
                } else {
                    load_mono_16k(&audio)?
                };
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

    fn with_snapshot(&mut self, f: impl FnOnce(&mut Vec<SrtCue>) -> Result<(), String>) {
        let (Some(idx_sel), Some(srt)) = (self.selected, self.srt.clone()) else {
            return;
        };
        let _ = idx_sel;
        let mut cues = srt.cues.clone();
        match f(&mut cues) {
            Ok(()) => {
                self.undo.push(srt.cues);
                self.redo.clear();
                if let Some(s) = &mut self.srt {
                    s.cues = cues;
                    self.warnings = s.validate();
                }
                self.clamp_selection();
            }
            Err(err) => self.status = err,
        }
    }

    fn split_at_playhead(&mut self) {
        let Some(idx) = self.selected else { return };
        let at_ms = (self.playhead() * 1000.0).round() as i64;
        let before = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        self.with_snapshot(|cues| split_cue(cues, idx, at_ms));
        if self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0) > before {
            self.selected = Some(idx + 1);
            self.status = "Subtítulo partido".to_string();
        }
    }

    fn merge_selected(&mut self) {
        let Some(idx) = self.selected else { return };
        let before = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        self.with_snapshot(|cues| merge_with_next(cues, idx));
        if self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0) < before {
            self.status = "Subtítulo fusionado con el siguiente".to_string();
        }
    }

    fn delete_selected(&mut self) {
        let Some(idx) = self.selected else { return };
        let before = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        self.with_snapshot(|cues| delete_cue(cues, idx));
        if self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0) < before {
            self.status = "Subtítulo borrado".to_string();
        }
    }

    fn move_selected(&mut self, delta: isize) {
        let Some(idx) = self.selected else { return };
        let before = self.srt.clone().map(|s| s.cues).unwrap_or_default();
        self.with_snapshot(|cues| move_cue(cues, idx, delta));
        let after = self.srt.clone().map(|s| s.cues).unwrap_or_default();
        if before != after {
            self.selected = Some((idx as isize + delta) as usize);
            self.status = "Subtítulo movido".to_string();
        }
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.gemini_rx.take() {
            match rx.try_recv() {
                Ok(Ok(text)) => {
                    self.gemini_busy = false;
                    match parse_srt(&text, None) {
                        Ok(file) => {
                            self.warnings = file.validate();
                            self.status = "SRT generado con Gemini — usá Alinear con Whisper para ajustar los tiempos".to_string();
                            self.srt = Some(file);
                            self.selected = None;
                            self.stats = None;
                            self.show_gemini = false;
                            self.undo.clear();
                            self.redo.clear();
                        }
                        Err(err) => {
                            self.status = format!("Gemini devolvió un SRT inválido: {err}");
                        }
                    }
                }
                Ok(Err(err)) => {
                    self.gemini_busy = false;
                    self.status = format!("Error de Gemini: {err}");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.gemini_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.gemini_busy = false;
                }
            }
        }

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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        apply_theme(&ctx, self.settings.transparent_window);
        if self.applied_transparent != self.settings.transparent_window {
            ctx.send_viewport_cmd(ViewportCommand::Transparent(
                self.settings.transparent_window,
            ));
            self.applied_transparent = self.settings.transparent_window;
        }
        self.poll_worker(&ctx);
        if self.is_playing() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        // Keyboard shortcuts (when not typing in a text field)
        if !ctx.text_edit_focused() {
            let keys: Vec<egui::Key> = ctx.input(|i| {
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
                    egui::Key::ArrowUp if !ctx.text_edit_focused() => {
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

        let transparent = self.settings.transparent_window;

        // ---------------- Custom title bar ----------------
        egui::Panel::top("titlebar")
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 21, 24, 33, 226))
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    draw_logo(ui, 22.0);
                    ui.add_space(4.0);
                    ui.label(RichText::new("Sincro").font(bold(15.0)).color(TEXT));
                    ui.label(RichText::new("v0.1").size(10.0).color(DIM));
                    ui.add_space(10.0);

                    let avail = (ui.available_width() - 100.0).max(0.0);
                    let (_, drag) =
                        ui.allocate_exact_size(egui::vec2(avail, 22.0), Sense::click_and_drag());
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag.double_clicked() {
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }

                    if window_button(ui, "—", false) {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if window_button(ui, "▢", false) {
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    if window_button(ui, "✕", true) {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            });

        // ---------------- Toolbar ----------------
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 17, 20, 28, 218))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(path) = &self.path {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        ui.label(
                            RichText::new(name)
                                .size(12.0)
                                .color(MUTED)
                                .background_color(Color32::from_rgb(30, 34, 48)),
                        );
                        ui.add_space(6.0);
                    }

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
                        ui.menu_button("Exportar…", |ui| {
                            if ui.button("SRT (.srt)").clicked() {
                                ui.close();
                                let base = self
                                    .srt_source
                                    .as_ref()
                                    .and_then(|p| p.file_stem())
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("subtitulos")
                                    .to_string();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Subtítulos SRT", &["srt"])
                                    .set_file_name(format!("{base}.srt"))
                                    .save_file()
                                {
                                    self.export_to(path, false);
                                }
                            }
                            if ui.button("WebVTT (.vtt)").clicked() {
                                ui.close();
                                let base = self
                                    .srt_source
                                    .as_ref()
                                    .and_then(|p| p.file_stem())
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("subtitulos")
                                    .to_string();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("WebVTT", &["vtt"])
                                    .set_file_name(format!("{base}.vtt"))
                                    .save_file()
                                {
                                    self.export_to(path, true);
                                }
                            }
                        });
                    });
                    let sep_resp = ui.add_enabled(
                        self.has_demucs,
                        egui::Checkbox::new(&mut self.separate_vocals, "Separar voz"),
                    );
                    if !self.has_demucs {
                        sep_resp.on_hover_text("Requiere Demucs instalado (pip install demucs)");
                    } else {
                        sep_resp.on_hover_text("Separa la voz del instrumental con Demucs antes de transcribir (más lento)");
                    }
                    if ui.button("Generar con IA…").clicked() {
                        self.show_gemini = true;
                    }
                    if ui.button("⚙ Ajustes").clicked() {
                        self.show_settings = true;
                    }

                });
            });

        // ---------------- Bottom status ----------------
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 17, 20, 28, 218))
                    .inner_margin(egui::Margin::symmetric(14, 6))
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
        let mut do_up = false;
        let mut do_down = false;
        if self.srt.is_some() {
            egui::Panel::right("inspector")
                .resizable(false)
                .exact_size(280.0)
                .frame(
                    egui::Frame::new()
                        .fill(glass(transparent, 16, 19, 27, 214))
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
                            .fill(glass(transparent, 21, 24, 33, 204))
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&cue.text).size(14.0).font(bold(14.0)));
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
                                if ui
                                    .button("Partir aquí")
                                    .on_hover_text("Parte el subtítulo en la posición del cabezal")
                                    .clicked()
                                {
                                    do_split = true;
                                }
                            });
                            if ui
                                .button("Fusionar ↓")
                                .on_hover_text("Une el texto con el subtítulo siguiente")
                                .clicked()
                            {
                                do_merge = true;
                            }
                            if ui
                                .button("Borrar")
                                .on_hover_text("Elimina este subtítulo")
                                .clicked()
                            {
                                do_delete = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mover").size(11.0).color(DIM));
                            if ui.button("↑ Subir").clicked() {
                                do_up = true;
                            }
                            if ui.button("↓ Bajar").clicked() {
                                do_down = true;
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
                            stat_box(
                                ui,
                                transparent,
                                &stats.total_words.to_string(),
                                "palabras",
                                TEXT,
                            );
                            stat_box(
                                ui,
                                transparent,
                                &stats.matched_words.to_string(),
                                "emparejadas",
                                OK,
                            );
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            stat_box(
                                ui,
                                transparent,
                                &stats.missed_words.to_string(),
                                "interpoladas",
                                WARN,
                            );
                            stat_box(
                                ui,
                                transparent,
                                &self.warnings.len().to_string(),
                                "advertencias",
                                BAD,
                            );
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
        if do_up {
            self.move_selected(-1);
        }
        if do_down {
            self.move_selected(1);
        }

        // ---------------- Central panel ----------------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 12, 14, 20, 196))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                if self.srt.is_none() {
                    let mut open_recent: Option<RecentEntry> = None;
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(50.0);
                            draw_logo(ui, 52.0);
                            ui.add_space(10.0);
                            ui.label(RichText::new("Sincro").font(bold(40.0)).color(TEXT));
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Alineá tus subtítulos con el audio. Nativo, rápido, sin navegador.")
                                    .size(14.0)
                                    .color(MUTED),
                            );
                            ui.add_space(22.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("  Abrir archivo .SRT  ").size(15.0).strong(),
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
                            if !self.recent.is_empty() {
                                ui.add_space(26.0);
                                ui.label(
                                    RichText::new("RECIENTES").size(10.0).color(DIM).strong(),
                                );
                                ui.add_space(6.0);
                                for entry in self.recent.clone() {
                                    let label = format!(
                                        "{}    ·    {}",
                                        entry.name,
                                        Path::new(&entry.srt)
                                            .parent()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_default()
                                    );
                                    if ui.add(egui::Button::new(RichText::new(label).size(12.0))).clicked() {
                                        open_recent = Some(entry);
                                    }
                                }
                            }
                        });
                    });
                    if let Some(entry) = open_recent {
                        self.open_srt(PathBuf::from(entry.srt));
                        if let Some(audio) = entry.audio {
                            if Path::new(&audio).exists() {
                                self.open_audio(PathBuf::from(audio));
                            }
                        }
                    }
                    return;
                }

                // ---- Waveform card ----
                let pos = self.playhead();
                let region = self
                    .selected
                    .and_then(|i| self.srt.as_ref().and_then(|s| s.cues.get(i)))
                    .map(|c| (c.start_ms as f64 / 1000.0, c.end_ms as f64 / 1000.0));
                let view = self.wave_view();

                card_frame(transparent).show(ui, |ui| {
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
                            ui.add_enabled_ui(self.audio.is_some(), |ui| {
                                if ui.button("Ajustar").clicked() {
                                    self.zoom = 1.0;
                                }
                                if ui.button("＋").clicked() {
                                    self.zoom = (self.zoom * 1.5).clamp(1.0, 16.0);
                                }
                                ui.label(
                                    RichText::new(format!("{:.1}×", self.zoom)).size(11.0).color(MUTED),
                                );
                                if ui.button("−").clicked() {
                                    self.zoom = (self.zoom / 1.5).clamp(1.0, 16.0);
                                }
                            });
                        });
                    });

                    ui.add_space(4.0);
                    if self.peaks.is_empty() {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(ui.available_width(), 132.0), Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(8),
                            Color32::from_rgb(17, 20, 28),
                        );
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
                        let resp = draw_waveform(ui, &self.peaks, self.duration, pos, region, view);
                        if resp.clicked()
                            && let Some(p) = resp.interact_pointer_pos()
                        {
                            let rel =
                                (p.x - (resp.rect.left() + 4.0)) / (resp.rect.width() - 8.0);
                            let t = view.0 + rel.clamp(0.0, 1.0) as f64 * (view.1 - view.0);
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
                            let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
                            let speed_label = format!("Vel. {:.2}×", self.speed);
                            if ui
                                .button(speed_label)
                                .on_hover_text("Velocidad de reproducción")
                                .clicked()
                            {
                                let idx = speeds
                                    .iter()
                                    .position(|s| (*s - self.speed).abs() < 0.01)
                                    .unwrap_or(2);
                                self.speed = speeds[(idx + 1) % speeds.len()];
                                if let Some(p) = &self.player {
                                    p.set_speed(self.speed);
                                }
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
                        .fill(glass(transparent, 40, 32, 12, 215))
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
                    ui.label(RichText::new("Subtítulos").size(13.0).font(bold(13.0)));
                    let count = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
                    ui.label(RichText::new(format!("{count} cues")).size(11.0).color(DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.redo.is_empty(), egui::Button::new("Rehacer"))
                            .on_hover_text("Rehacer el último cambio")
                            .clicked()
                        {
                            self.redo();
                        }
                        if ui
                            .add_enabled(!self.undo.is_empty(), egui::Button::new("Deshacer"))
                            .on_hover_text("Deshacer el último cambio")
                            .clicked()
                        {
                            self.undo();
                        }
                    });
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
                        let fill = if is_selected {
                            glass(transparent, 27, 31, 51, 225)
                        } else {
                            glass(transparent, 21, 24, 33, 200)
                        };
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
                        let resp = frame_resp.response.interact(Sense::click());
                        if resp.clicked() && *selected != Some(i) {
                            *selected = Some(i);
                        }
                        ui.add_space(6.0);
                    }
                });
            });

        // ---------------- Settings window ----------------
        if self.show_settings {
            let mut open = true;
            egui::Window::new("Ajustes")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(360.0)
                .show(&ctx, |ui| {
                    ui.label(RichText::new("Gemini API key").size(11.0).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.gemini_api_key)
                            .password(true)
                            .desired_width(f32::INFINITY)
                            .hint_text("AIza…"),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("Modelo").size(11.0).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.gemini_model)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Prompt de Gemini (usá {lyrics} donde va la letra; vacío = por defecto)")
                            .size(11.0)
                            .color(MUTED),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut self.settings.gemini_prompt)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .hint_text(sincro::gemini::DEFAULT_PROMPT),
                    );
                    ui.add_space(10.0);
                    ui.checkbox(
                        &mut self.settings.transparent_window,
                        "Ventana translúcida (efecto glass en toda la app)",
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::Button::new(RichText::new("Guardar").strong()).fill(ACCENT))
                            .clicked()
                        {
                            match save_settings(&self.settings) {
                                Ok(()) => {
                                    self.status = "Ajustes guardados".to_string();
                                    self.show_settings = false;
                                }
                                Err(err) => self.status = err,
                            }
                        }
                        if ui.button("Cerrar").clicked() {
                            self.show_settings = false;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new("Sincro 0.1.0 · Rust + egui + whisper-rs").size(10.0).color(DIM));
                        });
                    });
                });
            if !open {
                self.show_settings = false;
            }
        }

        // ---------------- Gemini window ----------------
        if self.show_gemini {
            let mut open = true;
            egui::Window::new("Generar SRT con Gemini")
                .open(&mut open)
                .collapsible(false)
                .default_width(480.0)
                .show(&ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "Pegá la letra o el texto del audio y Gemini propone un SRT:",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut self.gemini_lyrics)
                            .desired_rows(9)
                            .desired_width(f32::INFINITY)
                            .hint_text("Letra de la canción…"),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let ready = !self.gemini_busy && !self.settings.gemini_api_key.is_empty();
                        ui.add_enabled_ui(ready, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("Generar SRT").strong())
                                        .fill(ACCENT),
                                )
                                .clicked()
                            {
                                self.gemini_busy = true;
                                self.status = "Generando SRT con Gemini…".to_string();
                                let (tx, rx) = channel();
                                self.gemini_rx = Some(rx);
                                let key = self.settings.gemini_api_key.clone();
                                let model = self.settings.gemini_model.clone();
                                let lyrics = self.gemini_lyrics.clone();
                                let prompt = self.settings.gemini_prompt.clone();
                                std::thread::spawn(move || {
                                    let _ = tx.send(generate_srt(&key, &model, &lyrics, &prompt));
                                });
                            }
                        });
                        if self.gemini_busy {
                            ui.spinner();
                            ui.label(RichText::new("Generando…").size(12.0).color(MUTED));
                        } else if self.settings.gemini_api_key.is_empty() {
                            ui.label(
                                RichText::new("Configurá la API key en ⚙ Ajustes")
                                    .size(11.0)
                                    .color(WARN),
                            );
                        }
                    });
                });
            if !open {
                self.show_gemini = false;
            }
        }
    }
}

fn stat_box(ui: &mut egui::Ui, transparent: bool, value: &str, label: &str, color: Color32) {
    egui::Frame::new()
        .fill(glass(transparent, 21, 24, 33, 200))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(104.0);
                ui.label(RichText::new(value).font(bold(17.0)).color(color));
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
    let settings = load_settings();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sincro")
            .with_decorations(false)
            .with_transparent(settings.transparent_window)
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Sincro",
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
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
