use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Sincro"),
        ..Default::default()
    };
    eframe::run_native("Sincro", options, Box::new(|_cc| Ok(Box::<App>::default())))
}

#[derive(Default)]
struct App;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("Sincro — alineador de subtítulos");
                    ui.add_space(12.0);
                    ui.label("Fase 0 — esqueleto de la app nativa (Rust + egui).");
                    ui.label(
                        "MVP pendiente (F1): abrir audio + SRT, alinear con Whisper y exportar.",
                    );
                });
            });
        });
    }
}
