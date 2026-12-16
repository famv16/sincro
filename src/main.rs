use std::path::PathBuf;

use eframe::egui;
use egui::{Color32, CornerRadius, RichText, Stroke};

use sincro::domain::srt::{SrtFile, ms_to_timestamp, parse_srt, serialize_srt};

const BG: Color32 = Color32::from_rgb(13, 14, 18);
const PANEL: Color32 = Color32::from_rgb(18, 20, 27);
const CARD: Color32 = Color32::from_rgb(24, 27, 36);
const CARD_ACTIVE: Color32 = Color32::from_rgb(30, 34, 51);
const BORDER: Color32 = Color32::from_rgb(42, 46, 58);
const ACCENT: Color32 = Color32::from_rgb(79, 70, 229);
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
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(visuals);
}

struct App {
    srt: Option<SrtFile>,
    path: Option<PathBuf>,
    warnings: Vec<String>,
    selected: Option<usize>,
    status: String,
}

impl Default for App {
    fn default() -> Self {
        Self {
            srt: None,
            path: None,
            warnings: Vec::new(),
            selected: None,
            status: "Abrí un archivo .SRT para empezar".to_string(),
        }
    }
}

impl App {
    fn open_path(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(content) => match parse_srt(&content, path.to_str()) {
                Ok(file) => {
                    self.warnings = file.validate();
                    self.status = format!("{} subtítulos cargados", file.cues.len());
                    self.srt = Some(file);
                    self.selected = None;
                    self.path = Some(path);
                }
                Err(err) => {
                    self.status = format!("Error al leer el SRT: {err}");
                }
            },
            Err(err) => {
                self.status = format!("No se pudo abrir el archivo: {err}");
            }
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
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        apply_theme(ui.ctx());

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
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Subtítulos SRT", &["srt"])
                            .pick_file()
                        {
                            self.open_path(path);
                        }
                    }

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
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status).size(12.0).color(MUTED));
                    if let Some(path) = &self.path {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .size(12.0)
                                    .color(MUTED),
                            );
                        });
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ui, |ui| {
                let Some(srt) = self.srt.as_mut() else {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(80.0);
                            ui.label(
                                RichText::new("Sincro")
                                    .size(44.0)
                                    .strong()
                                    .color(TEXT),
                            );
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
                            {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Subtítulos SRT", &["srt"])
                                    .pick_file()
                                {
                                    // borrow ends before mutating self
                                    let path = path;
                                    let content = std::fs::read_to_string(&path);
                                    match content {
                                        Ok(content) => match parse_srt(&content, path.to_str()) {
                                            Ok(file) => {
                                                self.warnings = file.validate();
                                                self.status = format!(
                                                    "{} subtítulos cargados",
                                                    file.cues.len()
                                                );
                                                self.srt = Some(file);
                                                self.selected = None;
                                                self.path = Some(path);
                                            }
                                            Err(err) => {
                                                self.status =
                                                    format!("Error al leer el SRT: {err}");
                                            }
                                        },
                                        Err(err) => {
                                            self.status =
                                                format!("No se pudo abrir el archivo: {err}");
                                        }
                                    }
                                }
                            }
                        });
                    });
                    return;
                };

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

                        let card = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_top(|ui| {
                                    // 30% metadata column
                                    ui.vertical(|ui| {
                                        ui.set_width(190.0);
                                        ui.label(
                                            RichText::new(format!("#{:03}  ·  {} ms", cue.index, cue.duration_ms()))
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
                                    // 70% editable text column
                                    ui.add(
                                        egui::TextEdit::multiline(&mut cue.text)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(2)
                                            .text_color(TEXT),
                                    );
                                });
                            });

                        let _ = card;
                        ui.add_space(6.0);
                    }
                });
            });
    }
}

fn main() -> eframe::Result {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);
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
                app.open_path(path);
            }
            Ok(Box::new(app))
        }),
    )
}
