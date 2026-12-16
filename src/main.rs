use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui;
use egui::{Color32, CornerRadius, RichText, Stroke};

use sincro::audio::load_mono_16k;
use sincro::domain::aligner::{AlignStats, align_srt_with_words};
use sincro::domain::srt::{SrtFile, ms_to_timestamp, parse_srt, serialize_srt};
use sincro::whisper::{DEFAULT_MODEL, ensure_model, transcribe_words};

const BG: Color32 = Color32::from_rgb(13, 14, 18);
const PANEL: Color32 = Color32::from_rgb(18, 20, 27);
const CARD: Color32 = Color32::from_rgb(24, 27, 36);
const CARD_ACTIVE: Color32 = Color32::from_rgb(30, 34, 51);
const BORDER: Color32 = Color32::from_rgb(42, 46, 58);
const ACCENT: Color32 = Color32::from_rgb(79, 70, 229);
const ACCENT_HOVER: Color32 = Color32::from_rgb(99, 102, 241);
const TEXT: Color32 = Color32::from_rgb(229, 231, 235);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const WARN: Color32 = Color32::from_rgb(245, 158, 11);
const OK: Color32 = Color32::from_rgb(52, 211, 153);

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.widgets.inactive.bg_fill = CARD;
    visuals.widgets.inactive.weak_bg_fill = CARD;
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
}

struct App {
    srt: Option<SrtFile>,
    path: Option<PathBuf>,
    audio: Option<PathBuf>,
    warnings: Vec<String>,
    selected: Option<usize>,
    status: String,
    progress: f32,
    stage: String,
    stats: Option<AlignStats>,
    rx: Option<Receiver<Msg>>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            srt: None,
            path: None,
            audio: None,
            warnings: Vec::new(),
            selected: None,
            status: "Abrí un archivo .SRT para empezar".to_string(),
            progress: 0.0,
            stage: String::new(),
            stats: None,
            rx: None,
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
                }
                Err(err) => self.status = format!("Error al leer el SRT: {err}"),
            },
            Err(err) => self.status = format!("No se pudo abrir el archivo: {err}"),
        }
    }

    fn open_audio(&mut self, path: PathBuf) {
        self.audio = Some(path.clone());
        self.status = format!("Audio cargado: {}", path.display());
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

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(Msg::Progress(p, stage)) => {
                    self.progress = p;
                    self.stage = stage;
                }
                Ok(Msg::Done(result)) => {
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
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.rx = None;
            self.progress = 0.0;
            self.stage.clear();
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn running(&self) -> bool {
        self.rx.is_some()
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        apply_theme(ui.ctx());
        self.poll_worker(ui.ctx());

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
                        RichText::new("· alineador de subtítulos")
                            .size(13.0)
                            .color(MUTED),
                    );
                    ui.add_space(18.0);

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
                                        RichText::new("Alinear con Whisper").strong().color(TEXT),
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
                        }
                    });
                });
            });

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
                                .desired_width(260.0)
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
                    if let Some(path) = &self.path {
                        ui.label(RichText::new("·").size(12.0).color(MUTED));
                        ui.label(
                            RichText::new(path.display().to_string())
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                    if let Some(audio) = &self.audio {
                        ui.label(RichText::new("·").size(12.0).color(MUTED));
                        ui.label(
                            RichText::new(format!("♪ {}", audio.display()))
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ui, |ui| {
                let has_content = self.srt.is_some();
                if !has_content {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(80.0);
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
                                ui.label(RichText::new(w).size(12.0).color(WARN));
                            }
                        });
                    ui.add_space(8.0);
                }

                let Some(srt) = self.srt.as_mut() else { return };
                let selected = &mut self.selected;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, cue) in srt.cues.iter_mut().enumerate() {
                        let is_selected = *selected == Some(i);
                        let fill = if is_selected { CARD_ACTIVE } else { CARD };
                        let stroke = if is_selected {
                            Stroke::new(1.0, ACCENT)
                        } else {
                            Stroke::new(1.0, BORDER)
                        };

                        egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(14, 10))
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
                                            .size(12.0)
                                            .color(MUTED),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} → {}",
                                                ms_to_timestamp(cue.start_ms),
                                                ms_to_timestamp(cue.end_ms)
                                            ))
                                            .size(12.0)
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

                        ui.add_space(6.0);
                    }
                });
            });
    }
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
    let initial_file = args.first().map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sincro")
            .with_inner_size([1040.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Sincro",
        options,
        Box::new(move |_cc| {
            let mut app = App::default();
            if let Some(path) = initial_file {
                app.open_srt(path);
            }
            Ok(Box::new(app))
        }),
    )
}
