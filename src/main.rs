use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui;
use egui::{
    Align2, Color32, CornerRadius, FontFamily, FontId, RichText, Sense, Stroke, ViewportCommand,
};

use sincro::audio::{compute_peaks, load_mono_16k};
use sincro::domain::aligner::{AlignStats, align_srt_with_words};
use sincro::domain::edit::{
    ResizeMode, add_cue_at, delete_cue, merge_with_next, merge_with_prev, move_cue, paste_cue,
    resize_cue, split_cue,
};
use sincro::domain::srt::{SrtCue, SrtFile, ms_to_timestamp, parse_srt, serialize_srt};
use sincro::domain::vtt::serialize_vtt;
use sincro::gemini::{generate_srt_multi, test_key};
use sincro::srt_gen;
use sincro::player::Player;
use sincro::projects::{
    self, Project, delete_project, format_modified, format_relative, list_projects, load_project_srt,
};
use sincro::settings::{Settings, load_settings, save_settings};
use sincro::whisper::{
    DEFAULT_MODEL, MODEL_OPTIONS, ensure_model, transcribe_groq, transcribe_words,
};

const WARN: Color32 = Color32::from_rgb(251, 191, 36);
const OK: Color32 = Color32::from_rgb(92, 242, 184);
const BAD: Color32 = Color32::from_rgb(251, 113, 133);
const WAVE_BASE: Color32 = Color32::from_rgb(59, 74, 102);
const WAVE_PLAYED: Color32 = Color32::from_rgb(139, 124, 246);
const PLAYHEAD: Color32 = Color32::from_rgb(251, 113, 133);

static P_ACCENT: AtomicU32 = AtomicU32::new(0x7C6CF6);
static P_ACCENT_HOVER: AtomicU32 = AtomicU32::new(0x9385FF);
static P_TEXT: AtomicU32 = AtomicU32::new(0xEEF1F8);
static P_MUTED: AtomicU32 = AtomicU32::new(0x94A3B8);
static P_DIM: AtomicU32 = AtomicU32::new(0x64748B);
static P_BORDER: AtomicU32 = AtomicU32::new(0x2B3144);
static P_SURFACE: AtomicU32 = AtomicU32::new(0x101420);
static P_SURFACE2: AtomicU32 = AtomicU32::new(0x161B2A);
static P_OPACITY: AtomicUsize = AtomicUsize::new(86);
static P_RADIUS: AtomicUsize = AtomicUsize::new(16);
static P_GLOW: AtomicBool = AtomicBool::new(true);
static P_LIGHT: AtomicBool = AtomicBool::new(false);

fn is_light() -> bool {
    P_LIGHT.load(Ordering::Relaxed)
}

fn unpack_color(v: u32) -> Color32 {
    Color32::from_rgb(((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8)
}
fn unpack_rgb(v: u32) -> (u8, u8, u8) {
    (((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8)
}
fn accent() -> Color32 {
    unpack_color(P_ACCENT.load(Ordering::Relaxed))
}
fn accent_hover() -> Color32 {
    unpack_color(P_ACCENT_HOVER.load(Ordering::Relaxed))
}
fn text() -> Color32 {
    unpack_color(P_TEXT.load(Ordering::Relaxed))
}
fn muted() -> Color32 {
    unpack_color(P_MUTED.load(Ordering::Relaxed))
}
fn dim() -> Color32 {
    unpack_color(P_DIM.load(Ordering::Relaxed))
}
fn border() -> Color32 {
    unpack_color(P_BORDER.load(Ordering::Relaxed))
}
fn surface_rgb() -> (u8, u8, u8) {
    unpack_rgb(P_SURFACE.load(Ordering::Relaxed))
}

fn apply_palette(s: &Settings) {
    let (acc, acc_h) = match s.accent.as_str() {
        "mint" => (0x2FBF8F, 0x5CF2B8),
        "amber" => (0xD99A1E, 0xFBBF24),
        "rose" => (0xE5618A, 0xFB7185),
        "sky" => (0x2C9FD6, 0x38BDF8),
        _ => (0x7C6CF6, 0x9385FF),
    };
    let (tx, mu, di, bo, su, su2) = match s.theme.as_str() {
        "light" => (0x0F172A, 0x475569, 0x64748B, 0xD5DCEA, 0xFFFFFF, 0xEFF2FA),
        "aurora" => (0xEAF7F2, 0x8FB3A8, 0x5F7E75, 0x2A3D3A, 0x10201F, 0x142B29),
        "neon" => (0xF6EAFB, 0xB48BC7, 0x7E5C8F, 0x3A2A4A, 0x1A1024, 0x231430),
        _ => (0xEEF1F8, 0x94A3B8, 0x64748B, 0x2B3144, 0x101420, 0x161B2A),
    };
    P_ACCENT.store(acc, Ordering::Relaxed);
    P_ACCENT_HOVER.store(acc_h, Ordering::Relaxed);
    P_TEXT.store(tx, Ordering::Relaxed);
    P_MUTED.store(mu, Ordering::Relaxed);
    P_DIM.store(di, Ordering::Relaxed);
    P_BORDER.store(bo, Ordering::Relaxed);
    P_SURFACE.store(su, Ordering::Relaxed);
    P_SURFACE2.store(su2, Ordering::Relaxed);
    P_OPACITY.store(
        (s.glass_opacity.clamp(0.35, 1.0) * 100.0).round() as usize,
        Ordering::Relaxed,
    );
    P_RADIUS.store(
        s.radius.clamp(6.0, 24.0).round() as usize,
        Ordering::Relaxed,
    );
    P_GLOW.store(s.glow_borders, Ordering::Relaxed);
    P_LIGHT.store(s.theme == "light", Ordering::Relaxed);
}

/// En el tema claro las superficies oscuras se pintan claras: se invierte la
/// luminosidad de los tonos de superficie conservando el tinte.
fn light_inverse(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    if !is_light() {
        return (r, g, b);
    }
    let maxc = r.max(g).max(b);
    if maxc > 84 {
        return (r, g, b);
    }
    let luma = r as f32 * 0.30 + g as f32 * 0.59 + b as f32 * 0.11;
    let target = 255.0 - (luma / 84.0).clamp(0.0, 1.0) * 26.0;
    let t = |c: u8| -> u8 { (target + (c as f32 - luma) * 0.55).clamp(0.0, 255.0) as u8 };
    (t(r), t(g), t(b))
}

fn hover_overlay(alpha: u8) -> Color32 {
    if is_light() {
        Color32::from_rgba_unmultiplied(15, 23, 42, alpha)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
    }
}

fn glass(transparent: bool, r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    let (r, g, b) = light_inverse(r, g, b);
    if transparent {
        let op = P_OPACITY.load(Ordering::Relaxed) as f32 / 100.0;
        Color32::from_rgba_unmultiplied(r, g, b, (alpha as f32 * op).clamp(0.0, 255.0) as u8)
    } else {
        Color32::from_rgb(r, g, b)
    }
}

fn surface(transparent: bool) -> Color32 {
    let (r, g, b) = surface_rgb();
    glass(transparent, r, g, b, 215)
}

fn surface2(transparent: bool) -> Color32 {
    let (r, g, b) = unpack_rgb(P_SURFACE2.load(Ordering::Relaxed));
    glass(transparent, r, g, b, 220)
}

fn window_resize_grips(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let edge = 6.0;
    let corner = 12.0;
    use egui::CursorIcon;
    use egui::ResizeDirection as RD;
    let grips: [(egui::Rect, RD, CursorIcon); 8] = [
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.left() + corner, screen.top()),
                egui::pos2(screen.right() - corner, screen.top() + edge),
            ),
            RD::North,
            CursorIcon::ResizeVertical,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.left() + corner, screen.bottom() - edge),
                egui::pos2(screen.right() - corner, screen.bottom()),
            ),
            RD::South,
            CursorIcon::ResizeVertical,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.top() + corner),
                egui::pos2(screen.left() + edge, screen.bottom() - corner),
            ),
            RD::West,
            CursorIcon::ResizeHorizontal,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - edge, screen.top() + corner),
                egui::pos2(screen.right(), screen.bottom() - corner),
            ),
            RD::East,
            CursorIcon::ResizeHorizontal,
        ),
        (
            egui::Rect::from_min_max(screen.min, screen.min + egui::vec2(corner, corner)),
            RD::NorthWest,
            CursorIcon::ResizeNwSe,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - corner, screen.top()),
                egui::pos2(screen.right(), screen.top() + corner),
            ),
            RD::NorthEast,
            CursorIcon::ResizeNeSw,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.bottom() - corner),
                egui::pos2(screen.left() + corner, screen.bottom()),
            ),
            RD::SouthWest,
            CursorIcon::ResizeNeSw,
        ),
        (
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - corner, screen.bottom() - corner),
                screen.max,
            ),
            RD::SouthEast,
            CursorIcon::ResizeNwSe,
        ),
    ];
    for (i, (rect, dir, cursor)) in grips.iter().enumerate() {
        let id = egui::Id::unique(("resize_grip", i));
        let resp = ui.interact(*rect, id, Sense::drag());
        if resp.hovered() || resp.dragged() {
            ctx.set_cursor_icon(*cursor);
        }
        let pressed = resp.hovered() && ctx.input(|i| i.pointer.primary_pressed());
        if resp.drag_started() || pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(*dir));
        }
    }
}

fn sidebar_fill(transparent: bool, light: bool) -> Color32 {
    let (sr, sg, sb) = surface_rgb();
    if light {
        // Un gris un poco más oscuro que el papel blanco del tema claro.
        glass(
            transparent,
            sr.saturating_sub(16),
            sg.saturating_sub(13),
            sb.saturating_sub(8),
            235,
        )
    } else {
        // En temas oscuros el panel queda claramente más oscuro que la página.
        glass(
            transparent,
            sr.saturating_sub(9),
            sg.saturating_sub(7),
            sb.saturating_sub(10),
            235,
        )
    }
}

fn side_action(ui: &mut egui::Ui, label: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), Sense::click());
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(9), hover_overlay(14));
    }
    p.text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        if resp.hovered() { accent_hover() } else { accent() },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn side_option(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    transparent: bool,
    dot: Option<Color32>,
    count: Option<usize>,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), Sense::click());
    let p = ui.painter_at(rect);
    if active {
        p.rect_filled(
            rect,
            CornerRadius::same(10),
            glass(transparent, accent().r(), accent().g(), accent().b(), 64),
        );
        p.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, accent()),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(10), hover_overlay(12));
    }
    let mut x = rect.left() + 10.0;
    if let Some(c) = dot {
        p.circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.0, c);
        x += 12.0;
    }
    p.text(
        egui::pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.5),
        if active { Color32::WHITE } else { muted() },
    );
    if let Some(n) = count {
        p.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            n.to_string(),
            egui::FontId::proportional(11.0),
            if active {
                Color32::from_rgb(207, 199, 255)
            } else {
                dim()
            },
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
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

fn apply_theme(ctx: &egui::Context, settings: &Settings) {
    apply_palette(settings);
    let transparent = settings.transparent_window;
    let light = settings.theme == "light";
    let (sr, sg, sb) = surface_rgb();
    let mut visuals = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = glass(transparent, sr, sg, sb, 232);
    visuals.window_fill = glass(transparent, sr, sg, sb, 246);
    visuals.extreme_bg_color = glass(transparent, sr.saturating_sub(4), sg, sb, 230);
    visuals.faint_bg_color = glass(transparent, 20, 25, 38, 200);
    visuals.override_text_color = Some(text());
    visuals.selection.bg_fill = accent().gamma_multiply(0.45).linear_multiply(1.0);
    visuals.selection.stroke = Stroke::new(1.0, accent_hover());
    visuals.hyperlink_color = accent_hover();

    let r = CornerRadius::same(9);
    visuals.widgets.inactive.bg_fill = glass(transparent, 23, 28, 43, 210);
    visuals.widgets.inactive.weak_bg_fill = glass(transparent, 23, 28, 43, 210);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, border());
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, text());
    visuals.widgets.inactive.corner_radius = r;
    visuals.widgets.hovered.bg_fill = glass(transparent, 34, 41, 62, 230);
    visuals.widgets.hovered.weak_bg_fill = glass(transparent, 34, 41, 62, 230);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, accent_hover());
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, text());
    visuals.widgets.hovered.corner_radius = r;
    visuals.widgets.active.bg_fill = accent();
    visuals.widgets.active.weak_bg_fill = accent();
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, accent_hover());
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = r;
    visuals.widgets.open.bg_fill = glass(transparent, 30, 36, 55, 230);
    visuals.widgets.open.weak_bg_fill = glass(transparent, 30, 36, 55, 230);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, accent_hover());
    visuals.widgets.open.corner_radius = r;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, border());
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.window_stroke = Stroke::new(1.0, border());
    visuals.window_shadow = egui::Shadow {
        offset: [0, 14],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.popup_shadow = visuals.window_shadow;
    visuals.menu_corner_radius = CornerRadius::same(10);

    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.text_styles.insert(
            egui::TextStyle::Body,
            FontId::new(13.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            FontId::new(12.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            FontId::new(10.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            FontId::new(11.5, FontFamily::Monospace),
        );
    });
}

fn card_frame(transparent: bool) -> egui::Frame {
    let (r, g, b) = surface_rgb();
    let glow = P_GLOW.load(Ordering::Relaxed);
    let radius = P_RADIUS.load(Ordering::Relaxed) as u8;
    egui::Frame::new()
        .fill(glass(transparent, r, g, b, 200))
        .stroke(Stroke::new(
            1.0,
            if glow {
                border()
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 16)
            },
        ))
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .shadow(egui::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(80),
        })
}

fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let font = FontId::new(10.0, FontFamily::Name("bold".into()));
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), fg);
    let size = egui::vec2(galley.size().x + 18.0, galley.size().y + 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(255), bg);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font, fg);
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).font(bold(12.5)).color(Color32::WHITE))
            .fill(accent())
            .stroke(Stroke::new(1.0, accent_hover()))
            .corner_radius(CornerRadius::same(15)),
    )
}

fn ghost_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(text()))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, border()))
            .corner_radius(CornerRadius::same(15))
            .min_size(egui::vec2(0.0, 28.0)),
    )
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgb(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
    )
}

fn draw_accent_card(painter: &egui::Painter, rect: egui::Rect, hovered: bool) {
    let top = if hovered {
        Color32::from_rgb(165, 152, 255)
    } else {
        Color32::from_rgb(150, 137, 255)
    };
    let bottom = accent();
    // Tarjeta sólida con esquinas redondeadas y un leve degradado vertical
    // pintado como dos mitades redondeadas para respetar el radio.
    painter.rect_filled(rect, CornerRadius::same(16), bottom);
    let upper = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.max.x, rect.min.y + rect.height() * 0.55),
    );
    painter.rect_filled(upper, CornerRadius::same(16), lerp_color(top, bottom, 0.55));
}


fn glass_slider_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    value_text: impl Fn(f32) -> String,
) {
    ui.horizontal(|ui| {
        let (lrect, _) = ui.allocate_exact_size(egui::vec2(130.0, 18.0), Sense::hover());
        ui.painter().text(
            egui::pos2(lrect.left(), lrect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.5),
            muted(),
        );
        let avail = ui.available_width();
        let val_w = 58.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail, 20.0), Sense::click_and_drag());
        let cy = rect.center().y;
        let x0 = rect.left() + 6.0;
        let x1 = (rect.right() - val_w).max(x0 + 40.0);
        let lo = *range.start();
        let hi = *range.end();
        if resp.dragged() || resp.clicked() {
            if let Some(pos) = ui.ctx().pointer_interact_pos() {
                let t = ((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                *value = lo + t * (hi - lo);
            }
        }
        let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
        let kx = x0 + t * (x1 - x0);
        let rail = egui::Rect::from_min_max(egui::pos2(x0, cy - 2.0), egui::pos2(x1, cy + 2.0));
        let rail_col = if is_light() {
            Color32::from_rgb(219, 225, 238)
        } else {
            Color32::from_rgb(27, 34, 51)
        };
        ui.painter().rect_filled(rail, 999.0, rail_col);
        let fill = egui::Rect::from_min_max(
            egui::pos2(x0, cy - 2.0),
            egui::pos2((kx).max(x0 + 2.0), cy + 2.0),
        );
        ui.painter().rect_filled(fill, 999.0, accent());
        ui.painter().circle_filled(egui::pos2(kx, cy), 6.0, Color32::WHITE);
        let glow = Color32::from_rgba_unmultiplied(accent().r(), accent().g(), accent().b(), 70);
        ui.painter()
            .circle_stroke(egui::pos2(kx, cy), 9.0, Stroke::new(1.5, glow));
        let galley = ui
            .painter()
            .layout_no_wrap(value_text(*value), FontId::proportional(11.0), text());
        ui.painter().galley(
            egui::pos2(rect.right() - galley.size().x, cy - galley.size().y / 2.0),
            galley,
            text(),
        );
    });
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(9.5).color(dim()).strong());
}

fn draw_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same((size * 0.28) as u8), accent());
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

fn method_header(ui: &mut egui::Ui, number: &str, title: &str, desc: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
        ui.painter().circle_filled(
            r.center(),
            13.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 45),
        );
        ui.painter()
            .text(r.center(), Align2::CENTER_CENTER, number, bold(12.5), color);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(bold(13.5)).color(text()));
            ui.label(RichText::new(desc).size(10.5).color(muted()));
        });
    });
}

fn inspector_btn(ui: &mut egui::Ui, label: &str, hint: &str, danger: bool) -> bool {
    let (fg, fill, stroke) = if danger {
        (
            BAD,
            Color32::from_rgba_unmultiplied(251, 113, 133, 22),
            Color32::from_rgba_unmultiplied(251, 113, 133, 110),
        )
    } else {
        (text(), Color32::TRANSPARENT, border())
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(11.0).color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(9))
            .min_size(egui::vec2(0.0, 26.0))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
    .on_hover_text(hint)
    .clicked()
}

fn file_badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            30,
        ))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(egui::Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(8.5).color(color).strong());
        });
}

fn mini_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(10.0).color(muted()))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, border()))
            .corner_radius(CornerRadius::same(8))
            .min_size(egui::vec2(0.0, 22.0)),
    )
}

fn panel_toggle_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), hover_overlay(24));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if active {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(8),
            Color32::from_rgba_unmultiplied(124, 108, 246, 46),
        );
    }
    let col = if active || hovered { text() } else { muted() };
    let c = rect.center();
    let p = ui.painter();
    let outline = egui::Rect::from_center_size(c, egui::vec2(14.0, 12.0));
    p.rect_stroke(
        outline,
        CornerRadius::same(2),
        Stroke::new(1.4, col),
        egui::StrokeKind::Inside,
    );
    let split_x = outline.right() - 4.5;
    p.line_segment(
        [
            egui::pos2(split_x, outline.top()),
            egui::pos2(split_x, outline.bottom()),
        ],
        Stroke::new(1.2, col),
    );
    resp
}

fn paint_bell(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let r = size * 0.5;
    let pt = |x: f32, y: f32| egui::pos2(center.x + x * r, center.y + y * r);
    let pts = vec![
        pt(-0.80, 0.58),
        pt(-0.56, 0.46),
        pt(-0.52, 0.12),
        pt(-0.46, -0.26),
        pt(-0.30, -0.60),
        pt(0.0, -0.74),
        pt(0.30, -0.60),
        pt(0.46, -0.26),
        pt(0.52, 0.12),
        pt(0.56, 0.46),
        pt(0.80, 0.58),
    ];
    painter.add(egui::Shape::closed_line(
        pts,
        Stroke::new((size * 0.115).max(1.2), color),
    ));
    painter.circle_filled(
        center + egui::vec2(0.0, size * 0.46),
        (size * 0.10).max(1.2),
        color,
    );
}

fn bell_button(ui: &mut egui::Ui, notices: &[Notice], open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 26.0), Sense::click());
    let hovered = resp.hovered();
    let bg = if open {
        Color32::from_rgba_unmultiplied(124, 108, 246, 70)
    } else if hovered {
        Color32::from_rgb(40, 46, 68)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    let color = if open || hovered {
        text()
    } else if notices.is_empty() {
        dim()
    } else {
        text()
    };
    let center = egui::pos2(rect.center().x, rect.center().y + 0.6);
    paint_bell(ui.painter(), center, 15.0, color);
    let active = notices.iter().filter(|n| n.active).count();
    if active > 0 {
        let badge = egui::pos2(rect.right() - 6.5, rect.top() + 5.5);
        ui.painter().circle_filled(badge, 6.0, accent());
        let label = if active > 9 {
            "9+".to_string()
        } else {
            active.to_string()
        };
        ui.painter()
            .text(badge, Align2::CENTER_CENTER, label, bold(8.5), Color32::WHITE);
    } else if !notices.is_empty() {
        ui.painter().circle_filled(
            egui::pos2(rect.right() - 7.0, rect.top() + 6.5),
            3.0,
            WARN,
        );
    }
    resp
}

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let a = a.to_srgba_unmultiplied();
    let b = b.to_srgba_unmultiplied();
    let ch = |i: usize| -> u8 {
        (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8
    };
    Color32::from_rgba_unmultiplied(ch(0), ch(1), ch(2), ch(3))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WinControl {
    Minimize,
    Maximize,
    Close,
}

fn win_control(ui: &mut egui::Ui, kind: WinControl, maximized: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 24.0), Sense::click());
    let hovered = resp.hovered() || resp.is_pointer_button_down_on();
    let t = ui.ctx().animate_bool_with_time(resp.id, hovered, 0.12);
    let press = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.06);
    let p = ui.painter();
    match kind {
        WinControl::Close if t > 0.005 => {
            p.circle_filled(
                rect.center(),
                15.0,
                Color32::from_rgba_unmultiplied(239, 68, 68, (t * 40.0) as u8),
            );
            p.rect_filled(
                rect,
                CornerRadius::same(9),
                mix_color(
                    Color32::TRANSPARENT,
                    Color32::from_rgb(226, 74, 84),
                    t,
                ),
            );
        }
        WinControl::Maximize if t > 0.005 => {
            p.rect_filled(
                rect,
                CornerRadius::same(9),
                mix_color(
                    Color32::TRANSPARENT,
                    Color32::from_rgba_unmultiplied(124, 108, 246, 130),
                    t,
                ),
            );
        }
        WinControl::Minimize if t > 0.005 => {
            p.rect_filled(
                rect,
                CornerRadius::same(9),
                mix_color(
                    Color32::TRANSPARENT,
                    Color32::from_rgba_unmultiplied(148, 163, 184, 80),
                    t,
                ),
            );
        }
        _ => {}
    }
    let hover_icon = match kind {
        WinControl::Close => Color32::WHITE,
        _ => text(),
    };
    let col = mix_color(muted(), hover_icon, t);
    let c = rect.center() + egui::vec2(0.0, press * 0.5);
    let stroke = Stroke::new(1.65, col);
    match kind {
        WinControl::Minimize => {
            let y = c.y + 0.5;
            p.line_segment(
                [egui::pos2(c.x - 4.4, y), egui::pos2(c.x + 4.4, y)],
                stroke,
            );
        }
        WinControl::Close => {
            let s = 3.9;
            p.line_segment(
                [egui::pos2(c.x - s, c.y - s), egui::pos2(c.x + s, c.y + s)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x - s, c.y + s), egui::pos2(c.x + s, c.y - s)],
                stroke,
            );
        }
        WinControl::Maximize => {
            let thin = Stroke::new(1.5, col);
            if maximized {
                // Restaurar: ventana delante + bordes visibles de la del fondo.
                let front = egui::Rect::from_center_size(
                    c + egui::vec2(1.0, 1.0),
                    egui::vec2(6.6, 6.6),
                );
                p.rect_stroke(
                    front,
                    CornerRadius::same(2),
                    thin,
                    egui::StrokeKind::Inside,
                );
                let x0 = c.x - 3.6;
                let y0 = c.y - 3.6;
                p.line_segment(
                    [egui::pos2(x0 + 2.2, y0), egui::pos2(c.x + 0.6, y0)],
                    thin,
                );
                p.line_segment(
                    [egui::pos2(x0, y0 + 2.2), egui::pos2(x0, c.y + 0.6)],
                    thin,
                );
            } else {
                let sq = egui::Rect::from_center_size(c, egui::vec2(8.2, 8.2));
                p.rect_stroke(
                    sq,
                    CornerRadius::same(2),
                    thin,
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
    let tip = match kind {
        WinControl::Minimize => "Minimizar",
        WinControl::Maximize if maximized => "Restaurar",
        WinControl::Maximize => "Maximizar",
        WinControl::Close => "Cerrar",
    };
    resp.on_hover_text(tip)
}

fn window_controls(
    ui: &mut egui::Ui,
    maximized: bool,
    transparent: bool,
) -> Option<WinControl> {
    let mut action = None;
    egui::Frame::new()
        .fill(glass(transparent, 20, 25, 42, 130))
        .stroke(Stroke::new(1.0, border()))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for kind in [
                    WinControl::Minimize,
                    WinControl::Maximize,
                    WinControl::Close,
                ] {
                    if win_control(ui, kind, maximized).clicked() {
                        action = Some(kind);
                    }
                }
            });
        });
    action
}

struct CueView {
    idx: usize,
    start: i64,
    end: i64,
    confidence: Option<f64>,
    text: String,
    selected: bool,
}

struct TimelineHits {
    response: egui::Response,
    seek_to: Option<f64>,
    select_cue: Option<usize>,
    drag_started: bool,
    drag_finished: bool,
    drag_edit: Option<(usize, i64, i64)>,
    scroll_to: Option<f64>,
}

fn is_video_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "mp4" | "mkv" | "webm" | "mov" | "avi"
            )
        })
        .unwrap_or(false)
}

fn is_media_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "wav" | "mp3" | "flac" | "ogg" | "m4a"
    )
}

fn theme_card(
    ui: &mut egui::Ui,
    name: &str,
    bg1: Color32,
    bg2: Color32,
    dotc: Color32,
    active: bool,
    w: f32,
    transparent: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 86.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(14), surface(transparent));
    p.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(
            if active { 1.8 } else { 1.0 },
            if active { accent_hover() } else { border() },
        ),
        egui::StrokeKind::Inside,
    );
    let prev = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 7.0, rect.top() + 7.0),
        egui::vec2(rect.width() - 14.0, 46.0),
    );
    p.rect_filled(prev, CornerRadius::same(9), bg1);
    p.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(prev.left() + prev.width() * 0.42, prev.top() + 10.0),
            egui::vec2(prev.width() * 0.52, prev.height() - 20.0),
        ),
        CornerRadius::same(6),
        bg2,
    );
    p.circle_filled(
        egui::pos2(prev.right() - 10.0, prev.bottom() - 9.0),
        4.5,
        dotc,
    );
    p.text(
        egui::pos2(rect.left() + 9.0, rect.bottom() - 15.0),
        Align2::LEFT_CENTER,
        name,
        bold(11.5),
        text(),
    );
    if active {
        p.circle_filled(
            egui::pos2(rect.right() - 15.0, rect.bottom() - 15.0),
            8.0,
            Color32::from_rgba_unmultiplied(124, 108, 246, 110),
        );
        p.text(
            egui::pos2(rect.right() - 15.0, rect.bottom() - 15.0),
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional(9.0),
            Color32::WHITE,
        );
    }
    resp.clicked()
}

fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(40.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let p = ui.painter_at(rect);
    let bg = if *on {
        accent()
    } else {
        Color32::from_rgb(31, 39, 57)
    };
    p.rect_filled(rect, CornerRadius::same(12), bg);
    let cx = if *on {
        rect.right() - 12.0
    } else {
        rect.left() + 12.0
    };
    p.circle_filled(egui::pos2(cx, rect.center().y), 8.0, Color32::WHITE);
    resp
}

fn switch_row(ui: &mut egui::Ui, label: &str, on: &mut bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        toggle_switch(ui, on);
        ui.label(RichText::new(label).size(12.0).color(muted()));
    });
}

fn settings_divider(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, border());
}

fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(9.5)
            .color(dim())
            .strong(),
    );
    ui.add_space(5.0);
}

fn shortcut_row(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(11.5).color(muted()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(val).size(10.0).monospace().color(dim()));
        });
    });
    ui.add_space(2.0);
}

fn radial_glow(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: Color32) {
    let n = 40usize;
    let mut mesh = egui::Mesh::default();
    let faint = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color,
    });
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + egui::vec2(a.cos() * radius, a.sin() * radius),
            uv: egui::epaint::WHITE_UV,
            color: faint,
        });
    }
    for i in 0..n as u32 {
        mesh.indices.extend_from_slice(&[0, i + 1, i + 2]);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn dashed_rect(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let dash = 6.0;
    let gap = 4.0;
    let stroke = Stroke::new(1.2, color);
    let seg = |a: egui::Pos2, b: egui::Pos2| {
        let len = (b - a).length();
        if len <= 0.0 {
            return;
        }
        let dir = (b - a) / len;
        let mut t = 0.0;
        while t < len {
            let e = (t + dash).min(len);
            painter.line_segment([a + dir * t, a + dir * e], stroke);
            t += dash + gap;
        }
    };
    seg(rect.left_top(), rect.right_top());
    seg(rect.right_top(), rect.right_bottom());
    seg(rect.right_bottom(), rect.left_bottom());
    seg(rect.left_bottom(), rect.left_top());
}

fn paint_transfer_arrow(painter: &egui::Painter, center: egui::Pos2, up: bool, color: Color32) {
    let stroke = Stroke::new(1.9, color);
    let dir = if up { -1.0 } else { 1.0 };
    let stem_top = egui::pos2(center.x, center.y + dir * 5.5);
    let stem_bottom = egui::pos2(center.x, center.y - dir * 5.5);
    painter.line_segment([stem_bottom, stem_top], stroke);
    let wing = 4.2;
    painter.line_segment(
        [
            egui::pos2(center.x - wing, center.y + dir * 1.3),
            stem_top,
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x + wing, center.y + dir * 1.3),
            stem_top,
        ],
        stroke,
    );
}

/// Convierte la etapa «Descargando modelo… 32 MB» en el detalle de la notificación.
fn download_notice_detail(stage: &str) -> String {
    match stage.trim().strip_prefix("Descargando modelo…") {
        Some(rest) => {
            let rest = rest.trim();
            if rest.is_empty() {
                "Descargando el modelo…".to_string()
            } else {
                format!("{rest} descargados")
            }
        }
        None => stage.to_string(),
    }
}

/// Fracción descargada (0..1) a partir del progreso global del worker (0.05..0.15).
fn inline_download_fraction(progress: f32) -> f32 {
    ((progress - 0.05) / 0.10).clamp(0.0, 1.0)
}

fn run_demucs_cancellable(
    cmd: &[String],
    out_dir: &PathBuf,
    audio: &Path,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cmd.is_empty() {
        return Err("Demucs no está instalado".to_string());
    }
    let mut child = std::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .args(["--two-stems", "vocals", "-n", "htdemucs", "-o"])
        .arg(out_dir)
        .arg(audio)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar demucs: {e}"))?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelado".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err("Demucs falló al separar la voz".to_string())
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(format!("Demucs falló: {e}")),
        }
    }
}

fn whisper_language_iso(setting: &str) -> Option<&'static str> {
    match setting {
        "es" => Some("es"),
        "en" => Some("en"),
        "pt" => Some("pt"),
        _ => None,
    }
}

fn whisper_language_label(setting: &str) -> &'static str {
    match setting {
        "es" => "Español (es)",
        "en" => "Inglés (en)",
        "pt" => "Portugués (pt)",
        _ => "Automático",
    }
}

/// Primeras palabras del SRT como pista para Whisper (máx ~600 chars).
fn srt_prompt_guide(srt: &SrtFile) -> String {
    let mut out = String::new();
    for word in srt.cues.iter().flat_map(|c| c.text.split_whitespace()) {
        if out.len() + word.len() + 1 > 600 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Parsea tiempos tipo `HH:MM:SS,mmm`, `MM:SS,mmm`, `SS,mmm` o `SS.mmm`.
fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = path;
    }
}

fn parse_cue_time_ms(raw: &str) -> Option<i64> {
    let t = raw.trim().replace('.', ",");
    if t.is_empty() {
        return None;
    }
    let (clock, ms_part) = match t.rsplit_once(',') {
        Some((c, m)) => (c, m),
        None => (t.as_str(), ""),
    };
    let ms: i64 = if ms_part.is_empty() {
        0
    } else {
        if !ms_part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let v: i64 = ms_part.parse().ok()?;
        match ms_part.len() {
            1 => v * 100,
            2 => v * 10,
            _ => v,
        }
    };
    let parts: Vec<&str> = clock.split(':').collect();
    let parse_part = |s: &str| -> Option<i64> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let (h, m, s) = match parts.as_slice() {
        [h, m, s] => (parse_part(h)?, parse_part(m)?, parse_part(s)?),
        [m, s] => (0, parse_part(m)?, parse_part(s)?),
        [s] => (0, 0, parse_part(s)?),
        _ => return None,
    };
    if m >= 60 || s >= 60 {
        return None;
    }
    Some(((h * 3600 + m * 60 + s) * 1000 + ms).max(0))
}

fn peaks_cache_path(audio: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    audio.to_string_lossy().hash(&mut h);
    if let Ok(meta) = std::fs::metadata(audio) {
        meta.len().hash(&mut h);
        if let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            dur.as_nanos().hash(&mut h);
        }
    }
    sincro::settings::app_data_dir()
        .join("cache")
        .join("peaks")
        .join(format!("{:016x}.bin", h.finish()))
}

fn load_peaks_cache(audio: &Path) -> Option<(f64, Vec<f32>)> {
    let bytes = std::fs::read(peaks_cache_path(audio)).ok()?;
    if bytes.len() < 16 || &bytes[0..4] != b"SKP1" {
        return None;
    }
    let dur = f64::from_le_bytes(bytes[4..12].try_into().ok()?);
    let count = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    if bytes.len() != 16 + count * 4 {
        return None;
    }
    let peaks: Vec<f32> = bytes[16..]
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    if peaks.is_empty() || !dur.is_finite() || dur <= 0.0 {
        return None;
    }
    Some((dur, peaks))
}

fn save_peaks_cache(audio: &Path, duration: f64, peaks: &[f32]) {
    let path = peaks_cache_path(audio);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out = Vec::with_capacity(16 + peaks.len() * 4);
    out.extend_from_slice(b"SKP1");
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(&(peaks.len() as u32).to_le_bytes());
    for p in peaks {
        out.extend_from_slice(&p.to_le_bytes());
    }
    let _ = std::fs::write(path, out);
}

/// Velocidad, precisión y RAM aproximada de cada modelo de Whisper local.
fn whisper_model_specs(id: &str) -> (&'static str, &'static str, &'static str) {
    match id {
        "tiny" => ("muy rápida", "básica", "~1 GB"),
        "base" => ("rápida", "buena", "~1.5 GB"),
        "small" => ("media", "muy buena", "~3 GB"),
        "medium" => ("lenta", "la mejor", "~6 GB"),
        _ => ("media", "buena", "~2 GB"),
    }
}

fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1_048_576 {
        format!("{:.0} KB", bytes as f32 / 1024.0)
    } else if bytes < 1_073_741_824 {
        format!("{:.1} MB", bytes as f32 / 1_048_576.0)
    } else {
        format!("{:.2} GB", bytes as f32 / 1_073_741_824.0)
    }
}

/// Recorta `text` con «…» para que entre en `max_w` con la fuente dada.
fn fit_text(painter: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
    let width = |s: &str| {
        painter
            .layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if width(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&cand) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        "…".to_string()
    } else {
        chars[..lo.min(chars.len().saturating_sub(1))]
            .iter()
            .collect::<String>()
            + "…"
    }
}


fn cue_colors(cue: &CueView) -> (Color32, Color32, Color32) {
    if cue.end <= cue.start {
        (
            Color32::from_rgba_unmultiplied(239, 68, 68, 70),
            Color32::from_rgb(248, 113, 113),
            Color32::from_rgb(254, 202, 202),
        )
    } else if cue.selected {
        (
            Color32::from_rgba_unmultiplied(99, 102, 241, 200),
            Color32::from_rgb(199, 210, 254),
            Color32::WHITE,
        )
    } else if cue.confidence.is_some_and(|c| c < 0.5) {
        (
            Color32::from_rgba_unmultiplied(245, 158, 11, 50),
            Color32::from_rgba_unmultiplied(245, 158, 11, 170),
            Color32::from_rgb(252, 211, 77),
        )
    } else if cue.confidence.is_some() {
        (
            Color32::from_rgba_unmultiplied(99, 102, 241, 80),
            Color32::from_rgba_unmultiplied(129, 140, 248, 170),
            Color32::from_rgb(199, 210, 254),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(51, 65, 85, 130),
            Color32::from_rgb(71, 85, 105),
            Color32::from_rgb(203, 213, 225),
        )
    }
}

fn volume_slider(ui: &mut egui::Ui, volume: &mut f32, width: f32, enabled: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width.max(40.0), 24.0),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && (resp.hovered() || resp.dragged());
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter_at(rect);
    let rail = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 2.0, rect.center().y - 2.5),
        egui::pos2(rect.right() - 2.0, rect.center().y + 2.5),
    );
    p.rect_filled(rail, CornerRadius::same(3), Color32::from_rgb(26, 33, 51));
    let v = volume.clamp(0.0, 1.0);
    let kx = rail.left() + rail.width() * v;
    if v > 0.0 {
        p.rect_filled(
            egui::Rect::from_min_max(rail.left_top(), egui::pos2(kx, rail.bottom())),
            CornerRadius::same(3),
            if enabled { accent() } else { dim() },
        );
    }
    let thumb = egui::pos2(kx, rect.center().y);
    if hovered {
        p.circle_filled(
            thumb,
            10.0,
            Color32::from_rgba_unmultiplied(124, 108, 246, 60),
        );
    }
    p.circle_filled(
        thumb,
        if hovered { 6.5 } else { 5.5 },
        if enabled { Color32::WHITE } else { dim() },
    );
    let mut changed = false;
    if enabled {
        if resp.double_clicked() {
            if (*volume - 1.0).abs() > 1e-4 {
                *volume = 1.0;
                changed = true;
            }
        } else if (resp.clicked() || resp.dragged())
            && let Some(pt) = resp.interact_pointer_pos()
        {
            let nv = ((pt.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
            if (*volume - nv).abs() > 1e-4 {
                *volume = nv;
                changed = true;
            }
        }
    }
    let pct = (volume.clamp(0.0, 1.0) * 100.0).round();
    let _ = resp.on_hover_text(format!(
        "Volumen: {pct:.0} %\nArrastrá o hacé clic para subir/bajar · doble clic = 100 %"
    ));
    changed
}

fn zoom_slider(ui: &mut egui::Ui, zoom: &mut f32) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(92.0, 18.0), Sense::click_and_drag());
    let hovered = resp.hovered() || resp.dragged();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter_at(rect);
    let rail = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 4.0, rect.center().y - 2.0),
        egui::pos2(rect.right() - 4.0, rect.center().y + 2.0),
    );
    p.rect_filled(
        rail,
        CornerRadius::same(2),
        Color32::from_rgb(26, 33, 51),
    );
    let (zmin, zmax) = (1.0_f32, 32.0_f32);
    let t = ((zoom.clamp(zmin, zmax).ln() - zmin.ln()) / (zmax.ln() - zmin.ln()))
        .clamp(0.0, 1.0);
    let kx = rail.left() + rail.width() * t;
    p.rect_filled(
        egui::Rect::from_min_max(rail.left_top(), egui::pos2(kx, rail.bottom())),
        CornerRadius::same(2),
        accent(),
    );
    p.circle_filled(
        egui::pos2(kx, rect.center().y),
        if hovered { 6.5 } else { 5.5 },
        Color32::WHITE,
    );
    let mut changed = None;
    if (resp.clicked() || resp.dragged())
        && let Some(pt) = resp.interact_pointer_pos()
    {
        let tt = ((pt.x - rail.left()) / rail.width()).clamp(0.0, 1.0);
        let nz = (zmin.ln() + tt * (zmax.ln() - zmin.ln())).exp();
        *zoom = nz;
        changed = Some(nz);
    }
    let _ = resp.on_hover_text("Zoom (arrastrá, Ctrl + rueda o pinch)");
    changed
}

fn loop_button(ui: &mut egui::Ui, on: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(30.0, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    let p = ui.painter();
    if on {
        p.rect_filled(
            rect,
            CornerRadius::same(8),
            Color32::from_rgba_unmultiplied(124, 108, 246, 46),
        );
        p.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(147, 133, 255, 150)),
            egui::StrokeKind::Inside,
        );
    } else if hovered {
        p.rect_filled(rect, CornerRadius::same(8), hover_overlay(24));
    }
    if hovered && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if !enabled {
        dim()
    } else if on || hovered {
        text()
    } else {
        muted()
    };
    let c = rect.center();
    let r = 5.6;
    let a0 = -2.1_f32;
    let a1 = 2.55_f32;
    let pts: Vec<egui::Pos2> = (0..=18)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / 18.0;
            egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    let stroke = Stroke::new(1.6, col);
    p.add(egui::Shape::line(pts, stroke));
    let tip = egui::pos2(c.x + r * a1.cos(), c.y + r * a1.sin());
    let tangent = egui::vec2(-a1.sin(), a1.cos());
    let perp = egui::vec2(-tangent.y, tangent.x);
    p.line_segment([tip, tip - tangent * 3.2 + perp * 2.6], stroke);
    p.line_segment([tip, tip - tangent * 3.2 - perp * 2.6], stroke);
    resp
}

fn paint_play_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    playing: bool,
    color: Color32,
    scale: f32,
) {
    if playing {
        let w = 4.6 * scale;
        let h = 15.0 * scale;
        let gap = 4.6 * scale;
        for dx in [-gap / 2.0 - w / 2.0, gap / 2.0 + w / 2.0] {
            let r = egui::Rect::from_center_size(center + egui::vec2(dx, 0.0), egui::vec2(w, h));
            painter.rect_filled(r, CornerRadius::same(1), color);
        }
    } else {
        let pts = vec![
            center + egui::vec2(-4.6, -7.4) * scale,
            center + egui::vec2(8.2, 0.0) * scale,
            center + egui::vec2(-4.6, 7.4) * scale,
        ];
        painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    }
}

fn play_pause_button(ui: &mut egui::Ui, playing: bool, enabled: bool) -> egui::Response {
    let size = 46.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), sense);
    let hovered = enabled && resp.hovered();
    let p = ui.painter();
    let fill = if !enabled {
        Color32::from_rgb(40, 46, 68)
    } else if hovered {
        accent_hover()
    } else {
        accent()
    };
    if hovered {
        p.circle_filled(
            rect.center(),
            size * 0.62,
            Color32::from_rgba_unmultiplied(124, 108, 246, 55),
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    p.circle_filled(rect.center(), size * 0.47, fill);
    paint_play_icon(
        p,
        rect.center() + egui::vec2(if playing { 0.0 } else { 1.2 }, 0.0),
        playing,
        if enabled { Color32::WHITE } else { dim() },
        1.0,
    );
    resp
}

fn skip_cue_button(ui: &mut egui::Ui, backwards: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(28.0, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), hover_overlay(24));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if !enabled {
        dim()
    } else if hovered {
        text()
    } else {
        muted()
    };
    let c = rect.center();
    let p = ui.painter();
    let dir = if backwards { -1.0 } else { 1.0 };
    let bar = egui::Rect::from_center_size(
        egui::pos2(c.x - dir * 8.0, c.y),
        egui::vec2(2.2, 12.0),
    );
    p.rect_filled(bar, CornerRadius::same(1), col);
    let tip = egui::pos2(c.x + dir * 6.5, c.y);
    let base_x = c.x - dir * 4.5;
    let tri = vec![
        tip,
        egui::pos2(base_x, c.y - 6.2),
        egui::pos2(base_x, c.y + 6.2),
    ];
    p.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
    resp
}

fn speaker_button(ui: &mut egui::Ui, is_muted: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(30.0, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), hover_overlay(24));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if !enabled {
        dim()
    } else if is_muted {
        WARN
    } else {
        muted()
    };
    let c = rect.center();
    let p = ui.painter();
    p.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(c.x - 7.5, c.y - 3.0),
            egui::vec2(3.5, 6.0),
        ),
        CornerRadius::same(1),
        col,
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x - 4.5, c.y - 3.2),
            egui::pos2(c.x + 0.5, c.y - 6.2),
            egui::pos2(c.x + 0.5, c.y + 6.2),
            egui::pos2(c.x - 4.5, c.y + 3.2),
        ],
        col,
        Stroke::NONE,
    ));
    if is_muted {
        let s = Stroke::new(1.4, col);
        p.line_segment(
            [
                egui::pos2(c.x + 4.0, c.y - 3.0),
                egui::pos2(c.x + 8.5, c.y + 3.0),
            ],
            s,
        );
        p.line_segment(
            [
                egui::pos2(c.x + 8.5, c.y - 3.0),
                egui::pos2(c.x + 4.0, c.y + 3.0),
            ],
            s,
        );
    } else {
        for (rad, alpha) in [(4.2f32, 170u8), (7.2, 100)] {
            let pts: Vec<egui::Pos2> = (0..=10)
                .map(|i| {
                    let a = -0.85 + 1.7 * i as f32 / 10.0;
                    egui::pos2(c.x + 2.0 + rad * a.cos(), c.y + rad * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(
                pts,
                Stroke::new(
                    1.2,
                    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha),
                ),
            ));
        }
    }
    resp
}

fn fullscreen_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), hover_overlay(24));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if hovered { text() } else { muted() };
    let c = rect.center();
    let p = ui.painter();
    let s = 5.5;
    let l = 4.0;
    let stroke = Stroke::new(1.5, col);
    for (sx, sy) in [
        (-1.0f32, -1.0f32),
        (1.0, -1.0),
        (-1.0, 1.0),
        (1.0, 1.0),
    ] {
        let corner = egui::pos2(c.x + sx * s, c.y + sy * s);
        p.line_segment(
            [corner, egui::pos2(corner.x - sx * l, corner.y)],
            stroke,
        );
        p.line_segment(
            [corner, egui::pos2(corner.x, corner.y - sy * l)],
            stroke,
        );
    }
    resp
}

fn draw_timeline(
    ui: &mut egui::Ui,
    peaks: &[f32],
    duration: f64,
    pos: f64,
    view: (f64, f64),
    cues: &[CueView],
    drag: &mut Option<DragOp>,
) -> TimelineHits {
    let width = ui.available_width();
    let height = 228.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let hover_pos = if response.hovered() {
        ui.ctx().pointer_hover_pos()
    } else {
        None
    };

    let dur = duration.max(0.001);
    let span = (view.1 - view.0).max(0.001);
    let inner_left = rect.left() + 4.0;
    let plot_w = (width - 8.0).max(1.0);
    let time_to_x = |t: f64| inner_left + ((t - view.0) / span).clamp(0.0, 1.0) as f32 * plot_w;

    // ---- waveform area (top) ----
    let wave_mid = rect.top() + 101.0;
    let max_half = 44.0;
    painter.line_segment(
        [
            egui::pos2(rect.left(), wave_mid),
            egui::pos2(rect.right(), wave_mid),
        ],
        Stroke::new(1.0, border()),
    );

    // selected cue tint behind the wave
    if let Some(c) = cues.iter().find(|c| c.selected) {
        let a = c.start as f64 / 1000.0;
        let b = c.end as f64 / 1000.0;
        if b >= view.0 && a <= view.1 {
            let x1 = time_to_x(a);
            let x2 = time_to_x(b).max(x1 + 2.0);
            let r = egui::Rect::from_min_max(
                egui::pos2(x1, rect.top() + 48.0),
                egui::pos2(x2, rect.top() + 154.0),
            );
            painter.rect_filled(
                r,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(99, 102, 241, 22),
            );
            painter.rect_stroke(
                r,
                CornerRadius::same(5),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(165, 180, 252, 110)),
                egui::StrokeKind::Middle,
            );
        }
    }

    let bar_w = 3.0;
    let pitch = 6.0;
    let cols = ((width - 8.0) / pitch).floor().max(1.0) as usize;
    for c in 0..cols {
        let t = (c as f32 + 0.5) / cols as f32;
        let time_s = view.0 + t as f64 * span;
        let peak_idx =
            ((time_s / dur * peaks.len() as f64) as usize).min(peaks.len().saturating_sub(1));
        let amp = peaks.get(peak_idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let half = (amp * max_half).max(2.0);
        let x = inner_left + c as f32 * pitch;
        let color = if time_s <= pos {
            WAVE_PLAYED
        } else {
            WAVE_BASE
        };
        let r = egui::Rect::from_min_max(
            egui::pos2(x, wave_mid - half),
            egui::pos2(x + bar_w, wave_mid + half),
        );
        painter.rect_filled(r, CornerRadius::same(2), color);
    }

    // ---- regla de tiempo arriba (marcas menores y etiquetas de segundos) ----
    let ruler_y = rect.top() + 43.0;
    painter.line_segment(
        [
            egui::pos2(rect.left(), ruler_y),
            egui::pos2(rect.right(), ruler_y),
        ],
        Stroke::new(1.0, Color32::from_white_alpha(26)),
    );
    let raw = span / 8.0;
    let steps = [
        0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0,
    ];
    let step = steps.iter().copied().find(|st| *st >= raw).unwrap_or(600.0);
    let minor = step / 4.0;
    let mut mt = (view.0 / minor).ceil() * minor;
    while mt <= view.1 + 1e-6 {
        let x = time_to_x(mt);
        let is_major =
            ((mt / step).fract()).abs() < 1e-6 || ((mt / step).fract() - 1.0).abs() < 1e-6;
        let h = if is_major { 10.0 } else { 5.0 };
        painter.line_segment(
            [egui::pos2(x, ruler_y - h), egui::pos2(x, ruler_y)],
            Stroke::new(
                1.0,
                if is_major {
                    Color32::from_white_alpha(110)
                } else {
                    Color32::from_white_alpha(40)
                },
            ),
        );
        if is_major {
            let playhead_x = if pos >= view.0 && pos <= view.1 {
                Some(time_to_x(pos))
            } else {
                None
            };
            let near_playhead = playhead_x
                .map(|px| (x - px).abs() < 38.0)
                .unwrap_or(false);
            if !near_playhead {
                let label = if step < 1.0 {
                    format!("{:.1}s", mt)
                } else {
                    format!("{:.0}:{:02}", (mt / 60.0) as i64, (mt % 60.0) as i32)
                };
                painter.text(
                    egui::pos2(x, ruler_y - 13.0),
                    Align2::CENTER_BOTTOM,
                    label,
                    FontId::monospace(10.0),
                    muted(),
                );
            }
        }
        mt += minor;
    }

    // ---- bloques de cues: ocupan toda la banda de la onda (la onda queda fija) ----
    let lane_top = rect.top() + 50.0;
    let lane_bottom = rect.top() + 154.0;
    let lane = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 2.0, lane_top),
        egui::pos2(rect.right() - 2.0, lane_bottom),
    );

    let mut blocks: Vec<(usize, egui::Rect)> = Vec::new();
    for cue in cues {
        let a = cue.start as f64 / 1000.0;
        let b = cue.end.max(cue.start + 1) as f64 / 1000.0;
        if b < view.0 || a > view.1 {
            continue;
        }
        let x1 = time_to_x(a).max(lane.left() + 2.0);
        let x2 = time_to_x(b).min(lane.right() - 2.0).max(x1 + 6.0);
        let block = egui::Rect::from_min_max(
            egui::pos2(x1, lane_top),
            egui::pos2(x2, lane_bottom),
        );
        let (bg, border, text_color) = cue_colors(cue);
        painter.rect_filled(block, CornerRadius::same(6), bg);
        painter.rect_stroke(
            block,
            CornerRadius::same(6),
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        if block.width() > 26.0 {
            let clipped = painter.with_clip_rect(block.shrink(1.0));
            if block.width() > 44.0 {
                clipped.text(
                    egui::pos2(block.left() + 7.0, block.top() + 13.0),
                    Align2::LEFT_CENTER,
                    format!("{:03}", cue.idx + 1),
                    FontId::monospace(9.0),
                    Color32::from_white_alpha(130),
                );
            }
            if block.width() > 62.0 {
                let font_size = if block.width() < 110.0 {
                    9.5_f32
                } else if block.width() < 180.0 {
                    10.5_f32
                } else {
                    11.5_f32
                };
                let wrap_w = (block.width() - 12.0).max(20.0);
                let galley = painter.layout(
                    cue.text.clone(),
                    FontId::proportional(font_size),
                    text_color,
                    wrap_w,
                );
                let gw = galley.size().x;
                let gh = galley.size().y;
                let top_limit = block.top() + 22.0;
                let avail_h = (block.bottom() - 6.0 - top_limit).max(10.0);
                let y = if gh <= avail_h {
                    top_limit + (avail_h - gh) / 2.0
                } else {
                    top_limit
                };
                clipped.galley(
                    egui::pos2(block.center().x - gw / 2.0, y),
                    galley,
                    text_color,
                );
            }
        }
        let hovered_block = hover_pos.map(|p| block.contains(p)).unwrap_or(false);
        if cue.selected || hovered_block {
            let handle_col = if cue.selected {
                Color32::from_rgb(224, 231, 255)
            } else {
                Color32::from_rgba_unmultiplied(224, 231, 255, 170)
            };
            for hx in [block.left() - 4.0, block.right() - 4.0] {
                let hr = egui::Rect::from_min_size(
                    egui::pos2(hx, block.center().y - 20.0),
                    egui::vec2(8.0, 40.0),
                );
                painter.rect_filled(hr, CornerRadius::same(4), handle_col);
            }
        }
        blocks.push((cue.idx, block));
    }
    if blocks.is_empty() && !cues.is_empty() {
        painter.text(
            lane.center(),
            Align2::CENTER_CENTER,
            "Sin subtítulos en la vista — mové la línea de tiempo o reducí el zoom",
            FontId::proportional(10.5),
            dim(),
        );
    }

    // ---- leyenda ----
    let mut lx = rect.left() + 2.0;
    let ly = rect.bottom() - 8.0;
    for (label, fill, stroke) in [
        (
            "anclado",
            Color32::from_rgba_unmultiplied(99, 102, 241, 70),
            Color32::from_rgba_unmultiplied(139, 124, 246, 150),
        ),
        (
            "seleccionado",
            Color32::from_rgba_unmultiplied(124, 108, 246, 140),
            Color32::from_rgb(219, 226, 255),
        ),
        (
            "interpolado",
            Color32::from_rgba_unmultiplied(251, 191, 36, 50),
            Color32::from_rgba_unmultiplied(251, 191, 36, 150),
        ),
    ] {
        let r = egui::Rect::from_min_size(egui::pos2(lx, ly - 5.0), egui::vec2(9.0, 9.0));
        painter.rect_filled(r, CornerRadius::same(2), fill);
        painter.rect_stroke(
            r,
            CornerRadius::same(2),
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Inside,
        );
        painter.text(
            egui::pos2(lx + 13.0, ly),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(9.5),
            dim(),
        );
        lx += 13.0 + label.chars().count() as f32 * 5.7 + 14.0;
    }

    // ---- hint de la línea de tiempo (sólo si hay ancho) ----
    if width > 720.0 {
        painter.text(
            egui::pos2(rect.right() - 4.0, rect.bottom() - 8.0),
            Align2::RIGHT_BOTTOM,
            "arrastrá para mover/agrandar · rueda desplaza · Ctrl+rueda acerca",
            FontId::proportional(9.5),
            dim(),
        );
    }

    // ---- barra de scroll horizontal (cuando hay zoom) ----
    let max_start = (dur - span).max(0.0);
    let mut scroll_to = None;
    if max_start > 0.001 {
        let sb_track = egui::Rect::from_min_max(
            egui::pos2(inner_left, rect.bottom() - 26.0),
            egui::pos2(inner_left + plot_w, rect.bottom() - 20.0),
        );
        let visible = (span / dur).clamp(0.0, 1.0) as f32;
        let thumb_w = (sb_track.width() * visible).clamp(30.0, sb_track.width());
        let frac = (view.0 / max_start).clamp(0.0, 1.0) as f32;
        let thumb_x = sb_track.left() + (sb_track.width() - thumb_w) * frac;
        let thumb = egui::Rect::from_min_size(
            egui::pos2(thumb_x, sb_track.top()),
            egui::vec2(thumb_w, sb_track.height()),
        );
        let sb_resp = ui.interact(
            sb_track.expand2(egui::vec2(0.0, 7.0)),
            ui.make_persistent_id("tl_scrollbar"),
            Sense::click_and_drag(),
        );
        let active = sb_resp.hovered() || sb_resp.dragged();
        painter.rect_filled(sb_track, CornerRadius::same(3), Color32::from_white_alpha(18));
        if active {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        painter.rect_filled(
            thumb,
            CornerRadius::same(3),
            if active {
                accent_hover()
            } else {
                Color32::from_rgba_unmultiplied(147, 133, 255, 150)
            },
        );
        if (sb_resp.clicked() || sb_resp.dragged())
            && let Some(p) = sb_resp.interact_pointer_pos()
        {
            let t = ((p.x - sb_track.left() - thumb_w / 2.0)
                / (sb_track.width() - thumb_w).max(1.0))
            .clamp(0.0, 1.0);
            scroll_to = Some(t as f64 * max_start);
        }
    }

    // ---- hover: cursor, línea guía y tooltip del cue ----
    if drag.is_none()
        && let Some(p) = hover_pos
        && rect.contains(p)
        && p.y < rect.bottom() - 30.0
    {
        if let Some((idx, block)) = blocks.iter().rev().find(|(_, r)| r.contains(p)) {
            let edge = 10.0_f32.min(block.width() * 0.35).max(4.0);
            let on_edge =
                (p.x - block.left()).abs() <= edge || (block.right() - p.x).abs() <= edge;
            ui.ctx().set_cursor_icon(if on_edge {
                egui::CursorIcon::ResizeHorizontal
            } else {
                egui::CursorIcon::Grab
            });
            if let Some(cue) = cues.iter().find(|c| c.idx == *idx) {
                let label = if block.width() < 150.0 {
                    format!(
                        "{} · {} → {}  {}",
                        cue.idx + 1,
                        ms_to_timestamp(cue.start),
                        ms_to_timestamp(cue.end),
                        cue.text
                    )
                } else {
                    format!(
                        "{} → {}",
                        ms_to_timestamp(cue.start),
                        ms_to_timestamp(cue.end)
                    )
                };
                let font = FontId::proportional(10.5);
                let fitted = fit_text(&painter, &label, font.clone(), 320.0);
                let tw = painter
                    .layout_no_wrap(fitted.clone(), font.clone(), text())
                    .size()
                    .x
                    + 18.0;
                let tx = (p.x + 12.0).clamp(rect.left() + 4.0, (rect.right() - tw - 4.0).max(rect.left() + 4.0));
                let ty = (p.y - 30.0).max(rect.top() + 4.0);
                let trect = egui::Rect::from_min_size(egui::pos2(tx, ty), egui::vec2(tw, 22.0));
                painter.rect_filled(trect, CornerRadius::same(6), Color32::from_black_alpha(228));
                painter.rect_stroke(
                    trect,
                    CornerRadius::same(6),
                    Stroke::new(1.0, border()),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    egui::pos2(trect.left() + 9.0, trect.center().y),
                    Align2::LEFT_CENTER,
                    fitted,
                    font,
                    text(),
                );
            }
        } else if p.y < rect.bottom() - 30.0 {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let hx = p.x.clamp(inner_left, inner_left + plot_w);
            painter.line_segment(
                [egui::pos2(hx, ruler_y), egui::pos2(hx, lane_bottom)],
                Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(147, 133, 255, 70),
                ),
            );
            let t = view.0 + ((hx - inner_left) / plot_w) as f64 * span;
            let label = ms_to_timestamp((t * 1000.0) as i64);
            let galley = painter.layout_no_wrap(label, FontId::monospace(9.5), text());
            let w = galley.size().x + 12.0;
            let lx = (hx - w / 2.0).clamp(rect.left() + 2.0, (rect.right() - w - 2.0).max(rect.left() + 2.0));
            let pill_rect = egui::Rect::from_min_size(
                egui::pos2(lx, rect.bottom() - 44.0),
                egui::vec2(w, 16.0),
            );
            painter.rect_filled(pill_rect, CornerRadius::same(8), Color32::from_black_alpha(210));
            painter.galley(
                egui::pos2(lx + 6.0, pill_rect.center().y - galley.size().y / 2.0),
                galley,
                text(),
            );
        }
    }

    // ---- playhead over both lanes ----
    if pos >= view.0 && pos <= view.1 {
        let px = time_to_x(pos);
        painter.line_segment(
            [egui::pos2(px, ruler_y), egui::pos2(px, lane_bottom)],
            Stroke::new(2.0, PLAYHEAD),
        );
        let pill = egui::Rect::from_center_size(
            egui::pos2(
                px.clamp(rect.left() + 36.0, rect.right() - 36.0),
                rect.top() + 10.0,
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

    // ---- click / drag handling ----
    let time_at_x = |x: f32| view.0 + ((x - inner_left) / plot_w).clamp(0.0, 1.0) as f64 * span;
    let mut seek_to = None;
    let mut select_cue = None;
    let mut drag_started = false;
    let mut drag_finished = false;
    let mut drag_edit = None;

    if response.drag_started()
        && let Some(p) = response.interact_pointer_pos()
    {
        for (idx, block) in blocks.iter().rev() {
            if block.contains(p) {
                let Some(cue) = cues.iter().find(|c| c.idx == *idx) else {
                    continue;
                };
                let edge = 10.0_f32.min(block.width() * 0.35).max(4.0);
                let mode = if (p.x - block.left()).abs() <= edge {
                    DragMode::Start
                } else if (block.right() - p.x).abs() <= edge {
                    DragMode::End
                } else {
                    DragMode::Move
                };
                let time_s = time_at_x(p.x);
                *drag = Some(DragOp {
                    idx: *idx,
                    mode,
                    grab_offset_s: time_s - cue.start as f64 / 1000.0,
                });
                drag_started = true;
                break;
            }
        }
    }

    if response.dragged()
        && let Some(op) = drag.as_ref()
        && let Some(p) = response.interact_pointer_pos()
        && let Some(cue) = cues.iter().find(|c| c.idx == op.idx)
    {
        let time_s = time_at_x(p.x);
        let dur_s = (cue.end - cue.start) as f64 / 1000.0;
        let (new_start, new_end) = match op.mode {
            DragMode::Move => {
                let s = time_s - op.grab_offset_s;
                (s, s + dur_s)
            }
            DragMode::Start => (time_s, cue.end as f64 / 1000.0),
            DragMode::End => (cue.start as f64 / 1000.0, time_s),
        };
        drag_edit = Some((
            op.idx,
            (new_start * 1000.0).round() as i64,
            (new_end * 1000.0).round() as i64,
        ));
    }

    // Scrub: arrastrar en vacío mueve el cabezal.
    if response.dragged()
        && drag.is_none()
        && let Some(p) = response.interact_pointer_pos()
        && p.y < rect.bottom() - 30.0
    {
        seek_to = Some(time_at_x(p.x));
    }

    if response.drag_stopped() {
        if drag.is_some() {
            drag_finished = true;
        }
        *drag = None;
    }

    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
        && p.y < rect.bottom() - 30.0
    {
        if let Some((idx, _)) = blocks.iter().find(|(_, r)| r.contains(p)) {
            select_cue = Some(*idx);
        }
        seek_to = Some(time_at_x(p.x));
    }
    if response.double_clicked()
        && let Some(p) = response.interact_pointer_pos()
        && let Some((idx, _)) = blocks.iter().find(|(_, r)| r.contains(p))
    {
        select_cue = Some(*idx);
        if let Some(cue) = cues.iter().find(|c| c.idx == *idx) {
            seek_to = Some(cue.start as f64 / 1000.0);
        }
    }
    TimelineHits {
        response,
        seek_to,
        select_cue,
        drag_started,
        drag_finished,
        drag_edit,
        scroll_to,
    }
}

enum Msg {
    Progress(f32, String),
    Done(Box<Result<(SrtFile, AlignStats), String>>),
    SrtReady(Box<Result<SrtFile, String>>),
    AudioLoaded(Box<Result<(Vec<f32>, Vec<f32>), String>>),
}

enum DlMsg {
    Progress(Option<u64>, Option<u64>),
    Done(Result<PathBuf, String>),
}

enum DemucsMsg {
    Step(String, Option<f32>),
    Done(Result<(), String>),
}

enum VideoMsg {
    Frames(Vec<PathBuf>, bool),
    Error(String),
}

fn video_preview_params(quality: &str) -> (u32, f64) {
    match quality {
        "rapida" => (480, 2.0),
        "alta" => (854, 6.0),
        _ => (640, 4.0),
    }
}


struct Download {
    name: String,
    rx: Receiver<DlMsg>,
    notice_id: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq)]
enum NoticeKind {
    Info,
    Ok,
    Warn,
    Error,
}

impl NoticeKind {
    fn color(self) -> Color32 {
        match self {
            NoticeKind::Info => Color32::from_rgb(147, 133, 255),
            NoticeKind::Ok => OK,
            NoticeKind::Warn => WARN,
            NoticeKind::Error => BAD,
        }
    }
}

#[derive(Clone, PartialEq)]
enum NoticeCancel {
    Worker,
    Demucs,
    Download(String),
}

struct Notice {
    id: u64,
    title: String,
    detail: String,
    kind: NoticeKind,
    progress: Option<f32>,
    active: bool,
    cancel: Option<NoticeCancel>,
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Move,
    Start,
    End,
}

struct DragOp {
    idx: usize,
    mode: DragMode,
    grab_offset_s: f64,
}

enum ProjAction {
    Open(Project),
    AskDelete(String),
    CancelDelete,
    Delete(String),
    StartRename(String, String),
    RenameDone(Project),
    CancelRename,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjStatusFilter {
    All,
    Aligned,
    Unaligned,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjDateFilter {
    Any,
    Today,
    Week,
    Month,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Editor,
    Projects,
    Settings,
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
    tl_start: f64,
    list_scroll: Option<usize>,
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
    saved_settings: Settings,
    applied_transparent: bool,
    win_blur_applied: bool,
    own_backdrop: bool,
    view: View,
    show_gemini: bool,
    gemini_lyrics: String,
    gemini_busy: bool,
    gemini_rx: Option<Receiver<Result<String, String>>>,
    separate_vocals: bool,
    has_demucs: bool,
    demucs_cmd: Vec<String>,
    demucs_rx: Option<Receiver<DemucsMsg>>,
    demucs_notice: Option<u64>,
    demucs_step: String,
    whisper_inspect: Option<String>,
    inspector_toggle: Option<bool>,
    text_edit_start: Option<(usize, String)>,
    cue_time_idx: Option<usize>,
    cue_time_base: (i64, i64),
    cue_start_buf: String,
    cue_end_buf: String,
    cue_time_error: Option<String>,
    speed: f64,
    volume: f32,
    muted: bool,
    projects: Vec<Project>,
    project: Option<Project>,
    rename_target: Option<String>,
    rename_buffer: String,
    confirm_delete: Option<String>,
    proj_status: ProjStatusFilter,
    proj_date: ProjDateFilter,
    new_pick: Option<u8>,
    notices: Vec<Notice>,
    notice_seq: u64,
    notices_open: bool,
    bell_rect: Option<egui::Rect>,
    downloads: Vec<Download>,
    model_notice: Option<u64>,
    inline_model_download: Option<String>,
    worker_cancel: Option<Arc<AtomicBool>>,
    worker_notice: Option<u64>,
    demucs_cancel: Option<Arc<AtomicBool>>,
    clipboard_cue: Option<SrtCue>,
    video: Option<PathBuf>,
    video_frames: Vec<(f64, PathBuf)>,
    video_texture: Option<(usize, egui::TextureHandle)>,
    video_rx: Option<Receiver<VideoMsg>>,
    video_error: Option<String>,
    video_extracting: bool,
    video_preview_fps: f64,
    preview_quality_applied: String,
    drag: Option<DragOp>,
    test_rx: Option<Receiver<Result<String, String>>>,
    proj_search: String,
    srt_search: String,
    focus_search: bool,
    show_new_project: bool,
    settings_section: usize,
    new_srt: Option<PathBuf>,
    new_media: Option<PathBuf>,
    new_name: String,
    new_align: bool,
}

impl Default for App {
    fn default() -> Self {
        let settings = load_settings();
        let settings_copy = settings.clone();
        let demucs_cmd = sincro::system::demucs_command();
        let has_demucs = !demucs_cmd.is_empty();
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
            tl_start: 0.0,
            list_scroll: None,
            warnings: Vec::new(),
            selected: None,
            status: "Abrí un archivo .SRT para empezar".to_string(),
            progress: 0.0,
            stage: String::new(),
            stats: None,
            rx: None,
            undo: Vec::new(),
            redo: Vec::new(),
            applied_transparent: !settings.transparent_window,
            win_blur_applied: false,
            own_backdrop: false,
            saved_settings: settings.clone(),
            settings,
            view: View::Projects,
            show_gemini: false,
            gemini_lyrics: String::new(),
            gemini_busy: false,
            gemini_rx: None,
            separate_vocals: false,
            has_demucs,
            demucs_cmd,
            demucs_rx: None,
            demucs_notice: None,
            demucs_step: String::new(),
            whisper_inspect: None,
            inspector_toggle: None,
            text_edit_start: None,
            cue_time_idx: None,
            cue_time_base: (0, 0),
            cue_start_buf: String::new(),
            cue_end_buf: String::new(),
            cue_time_error: None,
            speed: 1.0,
            volume: 0.9,
            muted: false,
            projects: list_projects(),
            project: None,
            rename_target: None,
            rename_buffer: String::new(),
            confirm_delete: None,
            proj_status: ProjStatusFilter::All,
            proj_date: ProjDateFilter::Any,
            new_pick: None,
            notices: Vec::new(),
            notice_seq: 1,
            notices_open: false,
            bell_rect: None,
            downloads: Vec::new(),
            model_notice: None,
            inline_model_download: None,
            worker_cancel: None,
            worker_notice: None,
            demucs_cancel: None,
            clipboard_cue: None,
            video: None,
            video_frames: Vec::new(),
            video_texture: None,
            video_rx: None,
            video_error: None,
            video_extracting: false,
            video_preview_fps: 4.0,
            preview_quality_applied: settings_copy.video_preview.clone(),
            drag: None,
            test_rx: None,
            proj_search: String::new(),
            srt_search: String::new(),
            focus_search: false,
            show_new_project: false,
            settings_section: 0,
            new_srt: None,
            new_media: None,
            new_name: String::new(),
            new_align: true,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some((_, p)) = self.video_frames.first()
            && let Some(dir) = p.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl App {
    fn player_loop_button(&mut self, ui: &mut egui::Ui, has_audio: bool) {
        let enabled = has_audio && !self.running();
        let tip = if self.loop_enabled {
            "Repetir el subtítulo seleccionado: activado (L)"
        } else {
            "Repetir el subtítulo seleccionado (L)"
        };
        if loop_button(ui, self.loop_enabled, enabled)
            .on_hover_text(tip)
            .clicked()
        {
            self.loop_enabled = !self.loop_enabled;
            self.refresh_loop();
        }
    }

    fn player_cluster(&mut self, ui: &mut egui::Ui, has_audio: bool, _pos: f64) {
        let enabled = has_audio && !self.running();
        if skip_cue_button(ui, true, enabled)
            .on_hover_text("Subtítulo anterior")
            .clicked()
        {
            self.jump_cue(false);
        }
        ui.add_enabled_ui(enabled, |ui| {
            if ghost_button(ui, "−2 s")
                .on_hover_text("Retroceder 2 s (←)")
                .clicked()
            {
                self.seek(self.playhead() - 2.0);
            }
        });
        let playing = self.is_playing();
        if play_pause_button(ui, playing, enabled)
            .on_hover_text("Reproducir / pausar (Espacio)")
            .clicked()
        {
            self.toggle_play();
        }
        ui.add_enabled_ui(enabled, |ui| {
            if ghost_button(ui, "+2 s")
                .on_hover_text("Avanzar 2 s (→)")
                .clicked()
            {
                self.seek(self.playhead() + 2.0);
            }
        });
        if skip_cue_button(ui, false, enabled)
            .on_hover_text("Subtítulo siguiente")
            .clicked()
        {
            self.jump_cue(true);
        }
    }

    fn player_fullscreen_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if fullscreen_button(ui)
            .on_hover_text(if full {
                "Salir de pantalla completa (F11)"
            } else {
                "Pantalla completa (F11)"
            })
            .clicked()
        {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
        }
    }

    fn player_speed_button(&mut self, ui: &mut egui::Ui, has_audio: bool) {
        let enabled = has_audio && !self.running();
        let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
        ui.add_enabled_ui(enabled, |ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{:.2}×", self.speed))
                            .size(11.0)
                            .color(muted()),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, border()))
                    .corner_radius(CornerRadius::same(9))
                    .min_size(egui::vec2(0.0, 26.0)),
                )
                .on_hover_text("Velocidad de reproducción (clic para cambiar)")
                .clicked()
            {
                let idx = speeds
                    .iter()
                    .position(|sp| (*sp - self.speed).abs() < 0.01)
                    .unwrap_or(2);
                self.speed = speeds[(idx + 1) % speeds.len()];
                if let Some(pl) = &self.player {
                    pl.set_speed(self.speed);
                }
            }
        });
    }

    fn player_volume_controls(&mut self, ui: &mut egui::Ui, has_audio: bool, width: f32) {
        let enabled = has_audio && !self.running();
        let muted_icon = self.muted || self.volume <= 0.001;
        if speaker_button(ui, muted_icon, enabled)
            .on_hover_text(if self.muted {
                "Activar sonido"
            } else {
                "Silenciar"
            })
            .clicked()
        {
            self.muted = !self.muted;
            if !self.muted && self.volume <= 0.001 {
                self.volume = 0.9;
            }
            self.apply_volume();
        }
        let pct_w = 40.0;
        let slider_w = (width - 30.0 - pct_w - 12.0).clamp(52.0, 170.0);
        if volume_slider(ui, &mut self.volume, slider_w, enabled) {
            if self.volume > 0.001 {
                self.muted = false;
            }
            self.apply_volume();
        }
        let shown = if self.muted { 0.0 } else { self.volume };
        ui.label(
            RichText::new(format!("{:.0}%", shown * 100.0))
                .size(10.0)
                .monospace()
                .color(muted()),
        );
    }

    fn default_export_dir(&self) -> PathBuf {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                let mut p = PathBuf::from(drive);
                p.push(path);
                Some(p)
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let docs = if home.join("Documentos").is_dir() {
            home.join("Documentos")
        } else if home.join("Documents").is_dir() {
            home.join("Documents")
        } else {
            home
        };
        docs.join("Sincro").join("exportados")
    }

    fn export_dir(&self) -> PathBuf {
        let raw = self.settings.export_dir.trim();
        if raw.is_empty() {
            self.default_export_dir()
        } else if let Some(rest) = raw.strip_prefix("~/") {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(rest))
                .unwrap_or_else(|| PathBuf::from(raw))
        } else {
            PathBuf::from(raw)
        }
    }

    fn pick_export_path(&self, base: &str, ext: &str) -> Option<PathBuf> {
        let dir = self.export_dir();
        let _ = std::fs::create_dir_all(&dir);
        if self.settings.ask_export {
            let mut dialog = rfd::FileDialog::new()
                .add_filter(ext.to_uppercase(), &[ext])
                .set_file_name(format!("{base}.{ext}"));
            if dir.is_dir() {
                dialog = dialog.set_directory(&dir);
            }
            dialog.save_file()
        } else {
            Some(dir.join(format!("{base}.{ext}")))
        }
    }

    fn settings_section(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        desc: &str,
        body: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let total = ui.available_width();
        if total < 560.0 {
            ui.label(RichText::new(title).font(bold(14.0)).color(text()));
            ui.add_space(4.0);
            ui.label(RichText::new(desc).size(11.0).color(dim()));
            ui.add_space(12.0);
            body(self, ui);
            return;
        }
        let gap = 22.0;
        let left_w = 210.0f32.min((total - gap) * 0.38);
        let right_w = (total - left_w - gap).max(140.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, 10.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(left_w);
                    ui.label(RichText::new(title).font(bold(14.0)).color(text()));
                    ui.add_space(4.0);
                    ui.label(RichText::new(desc).size(11.0).color(dim()));
                },
            );
            ui.add_space(gap);
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 10.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(right_w);
                    body(self, ui);
                },
            );
        });
    }

    fn settings_section_apariencia(&mut self, ui: &mut egui::Ui, transparent: bool) {
        let themes: [(&str, &str, Color32, Color32, Color32); 4] = [
            ("midnight", "Oscuro", Color32::from_rgb(35, 42, 82), Color32::from_rgb(12, 17, 34), Color32::from_rgb(139, 124, 246)),
            ("aurora", "Aurora", Color32::from_rgb(16, 60, 60), Color32::from_rgb(10, 21, 38), Color32::from_rgb(92, 242, 184)),
            ("neon", "Neón", Color32::from_rgb(58, 20, 71), Color32::from_rgb(18, 8, 31), Color32::from_rgb(244, 114, 182)),
            ("light", "Claro", Color32::from_rgb(241, 244, 251), Color32::from_rgb(223, 229, 243), Color32::from_rgb(99, 102, 241)),
        ];
        let avail = ui.available_width();
        let mut chosen: Option<&'static str> = None;
        if avail >= 420.0 {
            let w = ((avail - 30.0) / 4.0).clamp(88.0, 180.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for (id, name, bg1, bg2, dotc) in themes {
                    let active = self.settings.theme == id;
                    if theme_card(ui, name, bg1, bg2, dotc, active, w, transparent) {
                        chosen = Some(id);
                    }
                }
            });
        } else {
            let w = ((avail - 10.0) / 2.0).max(88.0);
            for pair in themes.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for (id, name, bg1, bg2, dotc) in pair {
                        let active = self.settings.theme == *id;
                        if theme_card(ui, name, *bg1, *bg2, *dotc, active, w, transparent) {
                            chosen = Some(id);
                        }
                    }
                });
                ui.add_space(8.0);
            }
        }
        if let Some(id) = chosen {
            self.settings.theme = id.to_string();
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new("Color de acento").size(12.0).color(muted()));
            ui.add_space(4.0);
            for (id, c) in [
                ("violet", Color32::from_rgb(139, 124, 246)),
                ("mint", Color32::from_rgb(92, 242, 184)),
                ("amber", Color32::from_rgb(251, 191, 36)),
                ("rose", Color32::from_rgb(251, 113, 133)),
                ("sky", Color32::from_rgb(56, 189, 248)),
            ] {
                let active = self.settings.accent == id;
                let (r, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::click());
                ui.painter().circle_filled(r.center(), 9.0, c);
                if active {
                    ui.painter().circle_stroke(r.center(), 11.5, Stroke::new(1.6, text()));
                }
                if resp.clicked() {
                    self.settings.accent = id.to_string();
                }
            }
        });
        ui.add_space(12.0);
        switch_row(ui, "Ventana translúcida", &mut self.settings.transparent_window);
        ui.add_space(10.0);
        let mut transparency = 1.0 - self.settings.glass_opacity;
        glass_slider_row(
            ui,
            "Transparencia",
            &mut transparency,
            0.0..=0.65,
            |v| format!("{:.0} %", v * 100.0),
        );
        self.settings.glass_opacity = (1.0 - transparency).clamp(0.35, 1.0);
        ui.add_space(10.0);
        glass_slider_row(
            ui,
            "Redondeo",
            &mut self.settings.radius,
            8.0..=22.0,
            |v| format!("{:.0} px", v),
        );
        ui.add_space(10.0);
        switch_row(ui, "Bordes luminosos", &mut self.settings.glow_borders);
    }

    fn settings_section_reproductor(&mut self, ui: &mut egui::Ui) {
        let mut speed_f = self.speed as f32;
        glass_slider_row(ui, "Velocidad", &mut speed_f, 0.5..=2.0, |v| {
            format!("{v:.2}×")
        });
        if (speed_f as f64 - self.speed).abs() > 1e-4 {
            self.speed = (speed_f as f64).clamp(0.5, 2.0);
            if let Some(p) = &self.player {
                p.set_speed(self.speed);
            }
        }
        ui.add_space(10.0);
        let before = self.volume;
        glass_slider_row(ui, "Volumen", &mut self.volume, 0.0..=1.0, |v| {
            format!("{v:.2}")
        });
        if (self.volume - before).abs() > f32::EPSILON {
            if self.muted && self.volume > 0.0 {
                self.muted = false;
            }
            self.apply_volume();
        }
        ui.add_space(10.0);
        switch_row(
            ui,
            "Repetir el subtítulo seleccionado",
            &mut self.loop_enabled,
        );
    }

    fn settings_section_whisper(&mut self, ui: &mut egui::Ui, transparent: bool) {
        section_label(ui, "MODELOS LOCALES (GRATIS, SIN INTERNET)");
        ui.add_space(8.0);
        let env_model = std::env::var("SINCRO_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let threads = sincro::system::cpu_threads();
        let ram_gb = sincro::system::total_ram_gb();
        ui.label(
            RichText::new(format!(
                "Tu PC: {threads} hilos de CPU{}",
                match ram_gb {
                    Some(g) => format!(" · {g:.0} GB de RAM"),
                    None => String::new(),
                }
            ))
            .size(11.0)
            .color(muted()),
        );
        ui.add_space(10.0);
        ui.add_space(8.0);
        field_label(ui, "IDIOMA DEL AUDIO (WHISPER LOCAL Y GROQ)");
        egui::ComboBox::from_id_salt("whisper-language")
            .selected_text(
                RichText::new(whisper_language_label(&self.settings.whisper_language))
                    .size(12.5)
                    .color(text()),
            )
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for id in ["auto", "es", "en", "pt"] {
                    if ui
                        .selectable_label(
                            self.settings.whisper_language == id,
                            whisper_language_label(id),
                        )
                        .clicked()
                    {
                        self.settings.whisper_language = id.to_string();
                    }
                }
            });
        ui.add_space(4.0);
        ui.label(
            RichText::new("Elegir el idioma ayuda a Whisper (local y Groq) a no confundirse con música o ruido.")
                .size(10.5)
                .color(dim()),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new("Hacé clic en un modelo para ver sus detalles y cómo usarlo, sin descargarlo.")
                .size(10.5)
                .color(dim()),
        );
        ui.add_space(10.0);
        let mut choose: Option<String> = None;
        let mut download: Option<String> = None;

        // Panel de detalles del modelo elegido para mirar (no descarga nada).
        if let Some(sel) = self.whisper_inspect.clone()
            && let Some((id, desc)) = MODEL_OPTIONS.iter().find(|(m, _)| **m == sel).copied()
        {
            let installed = sincro::whisper::installed_model_bytes(id);
            let active = self.settings.whisper_model == id;
            let downloading = self.downloads.iter().any(|d| d.name == id)
                || self.inline_model_download.as_deref() == Some(id);
            let rating = sincro::system::model_rating(id, threads, ram_gb);
            let rcol = match rating {
                sincro::system::Rating::Recommended => OK,
                sincro::system::Rating::Regular => WARN,
                sincro::system::Rating::NotRecommended => BAD,
            };
            let (speed, precision, ram) = whisper_model_specs(id);
            let usage = if active {
                if installed.is_some() {
                    "Está elegido y listo: se usa para transcribir y alinear en toda la app."
                } else if downloading {
                    "Está elegido y se está descargando; al terminar queda listo para usar."
                } else {
                    "Está elegido. Se descarga solo la primera vez que transcribas o alinees; también podés bajarlo ahora."
                }
            } else if installed.is_some() {
                "Ya está instalado: al usarlo queda elegido para transcribir y alinear en toda la app."
            } else {
                "Podés elegirlo sin descargarlo: se baja solo la primera vez que transcribas o alinees, o bajalo ahora si querés."
            };
            egui::Frame::new()
                .fill(glass(transparent, 124, 108, 246, 26))
                .stroke(Stroke::new(1.2, accent()))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new(id).font(bold(13.0)).color(text()));
                        ui.label(
                            RichText::new(format!("· {} para tu PC", rating.label()))
                                .size(10.5)
                                .color(rcol),
                        );
                    });
                    ui.add_space(3.0);
                    ui.label(RichText::new(desc).size(11.0).color(muted()));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "Velocidad: {speed}  ·  Precisión: {precision}  ·  RAM aproximada: {ram}"
                        ))
                        .size(10.5)
                        .color(muted()),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new(usage).size(10.5).color(dim()));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if active {
                            if downloading {
                                ui.spinner();
                                ui.label(RichText::new("● En uso · descargando…").size(11.5).color(accent()));
                            } else {
                                ui.label(RichText::new("● En uso").size(11.5).color(OK));
                            }
                        } else if primary_button(ui, "Usar este modelo").clicked() {
                            choose = Some(id.to_string());
                        }
                        if installed.is_none()
                            && !downloading
                            && ghost_button(ui, "Descargar ahora").clicked()
                        {
                            download = Some(id.to_string());
                        }
                        if !active && installed.is_none() && !downloading {
                            ui.label(
                                RichText::new("o se baja solo al usarlo")
                                    .size(10.5)
                                    .color(dim()),
                            );
                        }
                    });
                });
            ui.add_space(8.0);
        }

        for (id, desc) in MODEL_OPTIONS {
            let installed = sincro::whisper::installed_model_bytes(id);
            let active = self.settings.whisper_model == *id;
            let downloading = self.downloads.iter().any(|d| d.name == *id)
                || self.inline_model_download.as_deref() == Some(*id);
            let inspected = self.whisper_inspect.as_deref() == Some(*id);
            let card = egui::Frame::new()
                .fill(if active {
                    glass(transparent, 124, 108, 246, 40)
                } else if inspected {
                    glass(transparent, 30, 36, 60, 220)
                } else {
                    glass(transparent, 18, 22, 36, 190)
                })
                .stroke(Stroke::new(
                    if inspected { 1.6 } else { 1.0 },
                    if inspected || active { accent() } else { border() },
                ))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(14, 11))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new(*id).font(bold(12.5)).color(text()));
                                let rating =
                                    sincro::system::model_rating(id, threads, ram_gb);
                                let rcol = match rating {
                                    sincro::system::Rating::Recommended => OK,
                                    sincro::system::Rating::Regular => WARN,
                                    sincro::system::Rating::NotRecommended => BAD,
                                };
                                ui.label(
                                    RichText::new(format!("· {}", rating.label()))
                                        .size(10.5)
                                        .color(rcol),
                                );
                            });
                            ui.label(RichText::new(*desc).size(10.5).color(dim()));
                        });
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                if downloading {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("descargando…")
                                            .size(10.5)
                                            .color(muted()),
                                    );
                                } else if let Some(bytes) = installed {
                                    ui.label(
                                        RichText::new(format!(
                                            "✓ {:.0} MB",
                                            bytes as f32 / 1_048_576.0
                                        ))
                                        .size(10.5)
                                        .color(OK),
                                    );
                                    if active {
                                        ui.label(
                                            RichText::new("● en uso").size(10.5).color(OK),
                                        );
                                    }
                                } else {
                                    if active {
                                        ui.label(
                                            RichText::new("● elegido")
                                                .size(10.5)
                                                .color(accent()),
                                        );
                                    }
                                    ui.label(
                                        RichText::new("no instalado")
                                            .size(10.5)
                                            .color(dim()),
                                    );
                                }
                            },
                        );
                    });
                });
            let row_resp = ui.interact(
                card.response.rect,
                ui.make_persistent_id(("whisper_model_row", *id)),
                Sense::click(),
            );
            if row_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if !inspected {
                    ui.painter().rect_stroke(
                        card.response.rect.shrink(0.5),
                        CornerRadius::same(12),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(147, 133, 255, 130),
                        ),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            if row_resp.clicked() {
                self.whisper_inspect = if inspected {
                    None
                } else {
                    Some((*id).to_string())
                };
            }
            ui.add_space(6.0);
        }
        if let Some(m) = choose {
            self.settings.whisper_model = m;
        }
        if let Some(m) = download {
            self.start_download(&m);
        }
        ui.add_space(2.0);
        if let Some(env) = env_model {
            ui.label(
                RichText::new(format!(
                    "La variable SINCRO_MODEL={env} tiene prioridad sobre esta elección."
                ))
                .size(10.5)
                .color(WARN),
            );
        } else {
            ui.label(
                RichText::new(
                    "El modelo en uso se usa para transcribir y alinear. Si pedís transcribir sin tenerlo, se descarga solo y avisa en las notificaciones.",
                )
                .size(10.5)
                .color(dim()),
            );
        }
        ui.add_space(14.0);
        settings_divider(ui);
        ui.add_space(12.0);
        section_label(ui, "SEPARAR VOZ ANTES DE TRANSCRIBIR (DEMUCS)");
        ui.add_space(8.0);
        if self.has_demucs {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                toggle_switch(ui, &mut self.separate_vocals);
                ui.label(
                    RichText::new("Separar voz antes de transcribir (Demucs)")
                        .size(12.0)
                        .color(muted()),
                );
                ui.label(RichText::new("✓ instalado").size(10.5).color(OK));
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Mejora la transcripción de canciones: separa la voz de la música antes de Whisper.")
                    .size(10.5)
                    .color(dim()),
            );
        } else if self.demucs_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.spinner();
                let step = if self.demucs_step.is_empty() {
                    "Instalando Demucs…".to_string()
                } else {
                    self.demucs_step.clone()
                };
                ui.label(RichText::new(step).size(11.5).color(muted()));
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Sincro lo instala solo en su carpeta: no hagas nada más. El progreso también sale en las notificaciones.")
                    .size(10.5)
                    .color(dim()),
            );
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if ui
                    .add(
                        egui::Button::new(RichText::new("⬇ Instalar Demucs").size(11.5))
                            .corner_radius(CornerRadius::same(9))
                            .min_size(egui::vec2(0.0, 28.0)),
                    )
                    .on_hover_text(
                        "Sincro descarga e instala todo en su propia carpeta (no toca tu sistema ni hace falta instalar Python).",
                    )
                    .clicked()
                {
                    self.start_demucs_install();
                }
                ui.label(RichText::new("no instalado").size(10.5).color(dim()));
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Se instala solo con un clic: Sincro descarga lo necesario (~300 MB, una vez) y queda listo. No hace falta instalar Python ni nada a mano.")
                    .size(10.5)
                    .color(dim()),
            );
        }
        ui.add_space(14.0);
        settings_divider(ui);
        ui.add_space(12.0);
        section_label(ui, "NUBE — GROQ (GRATIS, OPCIONAL)");
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            ui.label(
                RichText::new("Sacá tu API key gratis en")
                    .size(11.0)
                    .color(muted()),
            );
            ui.hyperlink_to(
                RichText::new("console.groq.com/keys").size(11.0).color(accent()),
                "https://console.groq.com/keys",
            );
            if ui
                .add(
                    egui::Button::new(RichText::new("⧉ Copiar link").size(10.5).color(muted()))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(9))
                        .min_size(egui::vec2(0.0, 22.0)),
                )
                .clicked()
            {
                ui.ctx().copy_text("https://console.groq.com/keys".to_string());
                self.status = "Link de Groq copiado".to_string();
            }
        });
        ui.add_space(12.0);
        field_label(ui, "API KEY DE GROQ");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let field_w = (ui.available_width() - 108.0).max(160.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.groq_api_key)
                    .password(true)
                    .desired_width(field_w)
                    .hint_text("gsk_…"),
            );
            if ghost_button(ui, "Probar key")
                .on_hover_text("Verifica la API key contra Groq")
                .clicked()
            {
                let key = self.settings.groq_api_key.clone();
                let (tx, rx) = channel();
                self.test_rx = Some(rx);
                self.status = "Probando API key de Groq…".to_string();
                std::thread::spawn(move || {
                    let _ = tx.send(sincro::whisper::test_groq_key(&key));
                });
            }
        });
        ui.add_space(10.0);
        field_label(ui, "MODELO");
        let known_groq = sincro::whisper::GROQ_MODELS
            .iter()
            .any(|(id, _)| *id == self.settings.groq_model);
        egui::ComboBox::from_id_salt("groq-model")
            .selected_text(
                RichText::new(self.settings.groq_model.clone())
                    .size(12.5)
                    .color(text()),
            )
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (id, desc) in sincro::whisper::GROQ_MODELS {
                    let selected = self.settings.groq_model == *id;
                    if ui
                        .selectable_label(selected, format!("{id}  ·  {desc}"))
                        .clicked()
                    {
                        self.settings.groq_model = (*id).to_string();
                    }
                }
            });
        if !known_groq {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "El modelo guardado no está en la lista; elegí uno de los disponibles.",
                )
                .size(10.5)
                .color(WARN),
            );
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Se usa solo cuando tocás «☁ Transcribir con Groq» en Generar SRT (IA de texto). No se usa para alinear ni para el Whisper local.",
            )
            .size(10.5)
            .color(dim()),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Whisper large en la nube: más preciso y sin CPU ni descarga. Límites gratis: ~2 h de audio por hora y ~8 h por día.",
            )
            .size(10.5)
            .color(dim()),
        );
        ui.add_space(12.0);
        settings_divider(ui);
        ui.add_space(10.0);
        section_label(ui, "ALINEAR TU SRT USANDO GROQ");
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Sube el audio a Groq Whisper y usa sus tiempos de palabra para sincronizar tu SRT aunque esté mal sincronizado (no consume CPU ni descarga el modelo local; ignora Demucs).",
            )
            .size(10.5)
            .color(dim()),
        );
        ui.add_space(8.0);
        switch_row(
            ui,
            "Alinear con Groq (nube) en vez del modelo local",
            &mut self.settings.whisper_align_groq,
        );
        if self.settings.whisper_align_groq
            && self.settings.groq_api_key.trim().is_empty()
        {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Falta la API key de Groq (arriba) para usar esto; mientras tanto se usa el modelo local.")
                    .size(10.5)
                    .color(WARN),
            );
        }
    }

    fn settings_section_gemini(&mut self, ui: &mut egui::Ui, transparent: bool) {
        let _ = transparent;
        section_label(ui, "1 · GEMINI (PRINCIPAL)");
        ui.add_space(8.0);
        field_label(ui, "API KEY");
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.gemini_api_key)
                .password(true)
                .desired_width(f32::INFINITY)
                .hint_text("AIza…"),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                RichText::new("La sacás gratis en")
                    .size(10.5)
                    .color(dim()),
            );
            ui.hyperlink_to(
                RichText::new("aistudio.google.com/apikey").size(10.5).color(accent()),
                "https://aistudio.google.com/apikey",
            );
            ui.label(
                RichText::new("o la pegás acá si ya la tenés.")
                    .size(10.5)
                    .color(dim()),
            );
        });
        ui.add_space(10.0);
        field_label(ui, "MODELO");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            egui::ComboBox::from_id_salt("gemini-model-2")
                .selected_text(
                    RichText::new(self.settings.gemini_model.clone())
                        .size(12.5)
                        .color(text()),
                )
                .width((ui.available_width() - 110.0).max(140.0))
                .show_ui(ui, |ui| {
                    for m in sincro::gemini::MODEL_CHAIN {
                        if ui
                            .selectable_label(self.settings.gemini_model == *m, *m)
                            .clicked()
                        {
                            self.settings.gemini_model = (*m).to_string();
                        }
                    }
                });
            if ghost_button(ui, "Probar key")
                .on_hover_text("Verifica la API key contra Gemini")
                .clicked()
            {
                let key = self.settings.gemini_api_key.clone();
                let model = self.settings.gemini_model.clone();
                let (tx, rx) = channel();
                self.test_rx = Some(rx);
                self.status = "Probando API key…".to_string();
                std::thread::spawn(move || {
                    let _ = tx.send(test_key(&key, &model));
                });
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new("Si el modelo elegido falla o está saturado, se prueba con los demás de la lista.")
                .size(10.5)
                .color(dim()),
        );
        ui.add_space(14.0);
        settings_divider(ui);
        ui.add_space(12.0);
        section_label(ui, "2 · RESPALDO GRATIS (OPCIONAL)");
        ui.add_space(6.0);
        ui.label(
            RichText::new("Se usa solo si Gemini falla o está saturado (API compatible con OpenAI).")
                .size(11.0)
                .color(muted()),
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            for (label, url, model) in [
                (
                    "OpenRouter",
                    "https://openrouter.ai/api/v1",
                    "deepseek/deepseek-chat-v3-0324:free",
                ),
                (
                    "Groq",
                    "https://api.groq.com/openai/v1",
                    "llama-3.3-70b-versatile",
                ),
                ("Ollama local", "http://localhost:11434/v1", "gemma3:4b"),
            ] {
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(11.0).color(muted()))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, border()))
                            .corner_radius(CornerRadius::same(12))
                            .min_size(egui::vec2(0.0, 24.0)),
                    )
                    .on_hover_text(format!("Rellena URL y modelo de {label} (se pueden editar)"))
                    .clicked()
                {
                    self.settings.extra_api_url = url.to_string();
                    self.settings.extra_model = model.to_string();
                }
            }
        });
        ui.add_space(10.0);
        field_label(ui, "URL BASE");
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.extra_api_url)
                .desired_width(f32::INFINITY)
                .hint_text("https://openrouter.ai/api/v1"),
        );
        ui.add_space(10.0);
        field_label(ui, "MODELO DE RESPALDO");
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.extra_model)
                .desired_width(f32::INFINITY)
                .hint_text("gemma3:4b (Ollama) · deepseek/deepseek-chat-v3-0324:free"),
        );
        ui.add_space(10.0);
        field_label(ui, "API KEY DEL RESPALDO");
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.extra_api_key)
                .password(true)
                .desired_width(f32::INFINITY)
                .hint_text("Vacío para Ollama local"),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("Dejá la URL y el modelo vacíos si no querés usar respaldo.")
                .size(10.5)
                .color(dim()),
        );
        ui.add_space(14.0);
        settings_divider(ui);
        ui.add_space(12.0);
        section_label(ui, "3 · PROMPT (GEMINI Y RESPALDO DE TEXTO)");
        ui.add_space(6.0);
        ui.label(
            RichText::new("Se envía a Gemini o al respaldo de texto (OpenRouter/Groq/Ollama) con tu letra donde dice {lyrics}. Se guarda solo en tu configuración. No se usa para transcribir audio con Whisper/Groq (eso va sin prompt).")
                .size(11.0)
                .color(muted()),
        );
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::multiline(&mut self.settings.gemini_prompt)
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .hint_text("Escribí acá tu prompt o dejalo vacío para usar el de por defecto."),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if ghost_button(ui, "Restaurar prompt por defecto")
                .on_hover_text("Escribe el prompt original completo en el campo para que lo puedas editar")
                .clicked()
            {
                self.settings.gemini_prompt = sincro::gemini::DEFAULT_PROMPT.to_string();
            }
            if ghost_button(ui, "Vaciar").clicked() {
                self.settings.gemini_prompt.clear();
            }
            if self.settings.gemini_prompt.trim().is_empty() {
                ui.label(
                    RichText::new("Usando el prompt por defecto").size(10.5).color(dim()),
                );
            }
        });
    }

    fn settings_section_datos(&mut self, ui: &mut egui::Ui, transparent: bool) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Carpeta de datos").size(12.0).color(muted()));
            ui.add_space(8.0);
            ui.label(
                RichText::new("~/.local/share/sincro/")
                    .size(11.0)
                    .monospace()
                    .color(dim()),
            );
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if ghost_button(ui, "Ver proyectos").clicked() {
                self.view = View::Projects;
            }
            if ghost_button(ui, "Abrir carpeta").clicked() {
                let dir = sincro::projects::projects_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_in_file_manager(&dir);
            }
        });
        ui.add_space(14.0);
        field_label(ui, "CARPETA DE EXPORTADOS");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let hint = self.default_export_dir().to_string_lossy().to_string();
            let w = (ui.available_width() - 84.0).max(120.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.export_dir)
                    .hint_text(hint)
                    .desired_width(w),
            );
            if ghost_button(ui, "Elegir…").clicked()
                && let Some(dir) = rfd::FileDialog::new()
                    .set_title("Carpeta de exportación")
                    .pick_folder()
            {
                self.settings.export_dir = dir.to_string_lossy().to_string();
            }
        });
        ui.add_space(12.0);
        switch_row(
            ui,
            "Preguntar siempre dónde guardar cada exportación",
            &mut self.settings.ask_export,
        );
        let _ = transparent;
    }

    fn settings_section_atajos(&mut self, ui: &mut egui::Ui) {
        let shortcuts = [
            ("Reproducir / pausar", "Espacio"),
            ("Seleccionar cue anterior / siguiente", "↑ ↓"),
            ("Retroceder / avanzar 2 s", "← →"),
            ("Ir al inicio / final", "Inicio / Fin"),
            ("Partir en el cabezal", "S"),
            ("Agregar / partir", "N"),
            ("Loop del cue", "L"),
            ("Pantalla completa", "F11"),
            ("Desplazar la línea de tiempo", "Rueda"),
            ("Zoom de la línea de tiempo", "Ctrl + rueda"),
            ("Borrar cue", "Supr"),
            ("Deshacer / rehacer", "Ctrl+Z / Ctrl+Y"),
            ("Copiar / pegar", "Ctrl+C / Ctrl+V"),
            ("Guardar", "Ctrl+S"),
            ("Buscar proyecto", "Ctrl+K"),
        ];
        if ui.available_width() >= 420.0 {
            let col_w = (ui.available_width() - 16.0) / 2.0;
            ui.horizontal_top(|ui| {
                for chunk in shortcuts.chunks(8) {
                    ui.allocate_ui_with_layout(
                        egui::vec2(col_w, 10.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(col_w);
                            for (k, v) in chunk {
                                shortcut_row(ui, k, v);
                            }
                        },
                    );
                    ui.add_space(16.0);
                }
            });
        } else {
            for (k, v) in shortcuts {
                shortcut_row(ui, k, v);
            }
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, transparent: bool) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(22, 16))
            .show(ui, |ui| {
                self.settings_page_inner(ui, transparent);
            });
    }

    fn settings_page_inner(&mut self, ui: &mut egui::Ui, transparent: bool) {
        ui.horizontal(|ui| {
            if ghost_button(ui, "← Volver").clicked() {
                self.view = if self.srt.is_some() {
                    View::Editor
                } else {
                    View::Projects
                };
            }
            ui.label(RichText::new("Configuración").font(bold(22.0)).color(text()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("los cambios se guardan solos")
                        .size(10.5)
                        .color(dim()),
                );
            });
        });
        ui.add_space(14.0);

        let total_w = ui.available_width();
        let narrow = total_w < 800.0;
        let names = ["Apariencia", "Reproductor", "Whisper", "Gemini", "Datos", "Atajos"];
        let idx = self.settings_section.min(5);

        if narrow {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (i, name) in names.iter().enumerate() {
                    let active = self.settings_section == i;
                    let btn = ui.add(
                        egui::Button::new(RichText::new(*name).size(12.0).color(if active {
                            Color32::WHITE
                        } else {
                            muted()
                        }))
                        .fill(if active {
                            glass(transparent, 124, 108, 246, 90)
                        } else {
                            glass(transparent, 20, 25, 42, 205)
                        })
                        .stroke(Stroke::new(1.0, if active { accent() } else { border() }))
                        .corner_radius(CornerRadius::same(13))
                        .min_size(egui::vec2(0.0, 28.0)),
                    );
                    if btn.clicked() {
                        self.settings_section = i;
                    }
                }
            });
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.settings_single_card(ui, transparent, idx);
                });
        } else {
            let nav_w = 168.0_f32;
            let gap = 14.0_f32;
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            let content_x = full.min.x + nav_w + gap;
            let content_rect = egui::Rect::from_min_size(
                egui::pos2(content_x, full.min.y),
                egui::vec2((full.max.x - content_x).max(240.0), full.height()),
            );
            let nav_rect =
                egui::Rect::from_min_size(full.min, egui::vec2(nav_w, full.height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.settings_single_card(ui, transparent, idx);
                    });
            });
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(nav_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.set_width(nav_w);
                    for (i, name) in names.iter().enumerate() {
                        let active = self.settings_section == i;
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(*name)
                                    .size(12.5)
                                    .color(if active { text() } else { muted() }),
                            )
                            .fill(if active {
                                Color32::from_rgba_unmultiplied(124, 108, 246, 66)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(11))
                            .min_size(egui::vec2(nav_w, 32.0)),
                        );
                        if resp.clicked() {
                            self.settings_section = i;
                        }
                        ui.add_space(2.0);
                    }
                },
            );
        }
    }

    fn settings_single_card(&mut self, ui: &mut egui::Ui, transparent: bool, idx: usize) {
        let width = (ui.available_width() - 44.0).max(200.0);
        card_frame(transparent)
            .inner_margin(egui::Margin::symmetric(22, 20))
            .show(ui, |ui| {
                ui.set_width(width);
                match idx {
                    0 => self.settings_section(
                        ui,
                        "Apariencia",
                        "Tema y color de la app.",
                        |s, ui| s.settings_section_apariencia(ui, transparent),
                    ),
                    1 => self.settings_section(
                        ui,
                        "Reproductor",
                        "Velocidad y volumen por defecto.",
                        |s, ui| s.settings_section_reproductor(ui),
                    ),
                    2 => self.settings_section(
                        ui,
                        "Whisper",
                        "Transcripción y alineación: modelos locales y nube.",
                        |s, ui| s.settings_section_whisper(ui, transparent),
                    ),
                    3 => self.settings_section(
                        ui,
                        "Gemini",
                        "Generación de SRT con IA de texto.",
                        |s, ui| s.settings_section_gemini(ui, transparent),
                    ),
                    4 => self.settings_section(
                        ui,
                        "Datos",
                        "Proyectos, carpeta de datos y exportación.",
                        |s, ui| s.settings_section_datos(ui, transparent),
                    ),
                    _ => self.settings_section(
                        ui,
                        "Atajos",
                        "Teclas del editor.",
                        |s, ui| s.settings_section_atajos(ui),
                    ),
                }
            });
    }

    fn reset_new_project(&mut self) {
        self.new_srt = None;
        self.new_media = None;
        self.new_name = String::new();
        self.new_align = true;
        self.show_new_project = true;
    }

    fn classify_new_files(&mut self, paths: &[PathBuf]) {
        for p in paths {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "srt" {
                self.new_srt = Some(p.clone());
            } else if is_media_ext(&ext) {
                self.new_media = Some(p.clone());
            }
        }
        if self.new_name.trim().is_empty()
            && let Some(s) = &self.new_srt
        {
            self.new_name = s
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("Proyecto")
                .to_string();
        }
    }

    fn pick_new_files(&mut self) {
        const MEDIA: &[&str] = &[
            "mp4", "mkv", "webm", "mov", "avi", "mp3", "wav", "flac", "ogg", "m4a",
        ];
        match self.new_pick.take() {
            Some(0) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Elegí el SRT")
                    .add_filter("SRT", &["srt"])
                    .pick_file()
                {
                    self.new_srt = Some(path);
                    if self.new_name.trim().is_empty()
                        && let Some(s) = &self.new_srt
                    {
                        self.new_name = s
                            .file_stem()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Proyecto")
                            .to_string();
                    }
                }
            }
            Some(1) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Elegí el audio o video")
                    .add_filter("Audio o video", MEDIA)
                    .pick_file()
                {
                    self.new_media = Some(path);
                }
            }
            _ => {
                if let Some(paths) = rfd::FileDialog::new()
                    .set_title("Elegí el SRT y el audio o video")
                    .add_filter(
                        "SRT y audio/video",
                        &[
                            "srt", "mp4", "mkv", "webm", "mov", "avi", "mp3", "wav", "flac",
                            "ogg", "m4a",
                        ],
                    )
                    .pick_files()
                {
                    self.classify_new_files(&paths);
                }
            }
        }
    }

    fn create_project_from_dialog(&mut self) {
        let (Some(srt_path), Some(media_path)) = (self.new_srt.clone(), self.new_media.clone())
        else {
            return;
        };
        let content = match std::fs::read_to_string(&srt_path) {
            Ok(c) => c,
            Err(e) => {
                self.status = format!("No se pudo leer el SRT: {e}");
                return;
            }
        };
        let name = {
            let n = self.new_name.trim();
            if n.is_empty() {
                srt_path
                    .file_stem()
                    .and_then(|x| x.to_str())
                    .unwrap_or("Proyecto")
                    .to_string()
            } else {
                n.to_string()
            }
        };
        let ids = self.project_ids();
        let mut proj = Project {
            id: projects::unique_id(&name, &ids),
            name,
            srt_source: Some(srt_path.to_string_lossy().to_string()),
            audio: None,
            video: None,
            modified: 0,
            aligned: false,
        };
        if is_video_path(&media_path) {
            proj.video = Some(media_path.to_string_lossy().to_string());
        } else {
            proj.audio = Some(media_path.to_string_lossy().to_string());
        }
        match projects::save_project(&proj, &content) {
            Ok(saved) => {
                self.projects = list_projects();
                self.show_new_project = false;
                self.new_srt = None;
                self.new_media = None;
                self.new_name.clear();
                let align = self.new_align;
                self.view = View::Editor;
                self.open_project(saved.clone());
                if align {
                    self.start_alignment();
                }
                self.status = format!("Proyecto creado: {}", saved.name);
            }
            Err(err) => self.status = err,
        }
    }

    fn projects_filters_panel(&mut self, ui: &mut egui::Ui, transparent: bool) {
        let total = self.projects.len();
        let aligned = self.projects.iter().filter(|p| p.aligned).count();
        let unaligned = total - aligned;
        egui::Panel::left("projects_filters")
            .resizable(false)
            .exact_size(220.0)
            .frame(
                egui::Frame::new()
                    .fill(sidebar_fill(transparent, self.settings.theme == "light"))
                    .stroke(Stroke::new(1.0, border()))
                    .inner_margin(egui::Margin::symmetric(14, 22)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                section_label(ui, "ESTADO");
                ui.add_space(3.0);
                for (label, value, dot, count) in [
                    ("Todos", ProjStatusFilter::All, None, Some(total)),
                    ("Alineados", ProjStatusFilter::Aligned, Some(OK), Some(aligned)),
                    (
                        "Sin alinear",
                        ProjStatusFilter::Unaligned,
                        Some(WARN),
                        Some(unaligned),
                    ),
                ] {
                    if side_option(
                        ui,
                        label,
                        self.proj_status == value,
                        transparent,
                        dot,
                        count,
                    ) {
                        self.proj_status = value;
                    }
                }
                ui.add_space(20.0);
                section_label(ui, "FECHA");
                ui.add_space(3.0);
                for (label, value) in [
                    ("Cualquier fecha", ProjDateFilter::Any),
                    ("Hoy", ProjDateFilter::Today),
                    ("Últimos 7 días", ProjDateFilter::Week),
                    ("Últimos 30 días", ProjDateFilter::Month),
                ] {
                    if side_option(
                        ui,
                        label,
                        self.proj_date == value,
                        transparent,
                        None,
                        None,
                    ) {
                        self.proj_date = value;
                    }
                }
                let filtered = self.proj_status != ProjStatusFilter::All
                    || self.proj_date != ProjDateFilter::Any
                    || !self.proj_search.trim().is_empty();
                if filtered {
                    ui.add_space(16.0);
                    if side_action(ui, "Limpiar filtros") {
                        self.proj_search.clear();
                        self.proj_status = ProjStatusFilter::All;
                        self.proj_date = ProjDateFilter::Any;
                    }
                }
            });
    }

    fn projects_page(&mut self, ui: &mut egui::Ui, transparent: bool) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(22, 12))
            .show(ui, |ui| {
                // ---- cabecera: título grande + búsqueda píldora + engranaje ----
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Proyectos").font(bold(28.0)).color(text()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let gear = ui.add(
                            egui::Button::new(RichText::new("⚙").size(16.0).color(muted()))
                                .fill(glass(transparent, 16, 20, 34, 200))
                                .stroke(Stroke::new(1.0, border()))
                                .corner_radius(CornerRadius::same(21))
                                .min_size(egui::vec2(42.0, 42.0)),
                        );
                        if gear.on_hover_text("Configuración").clicked() {
                            self.view = View::Settings;
                        }
                        ui.add_space(6.0);
                        let (srect, sresp) =
                            ui.allocate_exact_size(egui::vec2(280.0, 40.0), Sense::click());
                        let sp = ui.painter_at(srect);
                        sp.rect(
                            srect,
                            CornerRadius::same(20),
                            glass(transparent, 16, 20, 34, 200),
                            Stroke::new(
                                1.0,
                                if sresp.has_focus() || sresp.hovered() {
                                    accent()
                                } else {
                                    border()
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        let cy = srect.center().y;
                        sp.circle_stroke(
                            egui::pos2(srect.left() + 19.0, cy - 1.0),
                            5.0,
                            Stroke::new(1.5, dim()),
                        );
                        sp.line_segment(
                            [
                                egui::pos2(srect.left() + 22.8, cy + 2.8),
                                egui::pos2(srect.left() + 26.0, cy + 6.0),
                            ],
                            Stroke::new(1.5, dim()),
                        );
                        let body_font = ui
                            .style()
                            .text_styles
                            .get(&egui::TextStyle::Body)
                            .cloned()
                            .unwrap_or_else(|| egui::FontId::proportional(13.0));
                        let row_h = ui.ctx().fonts_mut(|f| f.row_height(&body_font)).max(12.0);
                        let edit_rect = egui::Rect::from_min_max(
                            egui::pos2(srect.left() + 34.0, cy - row_h * 0.5),
                            egui::pos2(srect.right() - 30.0, cy + row_h * 0.5),
                        );
                        let mut edit_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(edit_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        let search = edit_ui.add(
                            egui::TextEdit::singleline(&mut self.proj_search)
                                .frame(
                                    egui::Frame::new()
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .inner_margin(egui::Margin::same(0)),
                                )
                                .margin(egui::Margin::same(0))
                                .hint_text("Buscar proyecto…")
                                .desired_width(edit_rect.width()),
                        );
                        if sresp.clicked() {
                            search.request_focus();
                        }
                        if std::mem::take(&mut self.focus_search) {
                            search.request_focus();
                        }
                        if !self.proj_search.is_empty() {
                            let clear_rect = egui::Rect::from_center_size(
                                egui::pos2(srect.right() - 20.0, cy),
                                egui::vec2(22.0, 22.0),
                            );
                            let clear_id = egui::Id::unique("projects_search_clear");
                            let clear = ui.interact(clear_rect, clear_id, Sense::click());
                            if clear.hovered() {
                                sp.circle_filled(clear_rect.center(), 10.0, hover_overlay(22));
                            }
                            let cc = clear_rect.center();
                            let half = 4.2;
                            let cross_color = if clear.hovered() { text() } else { muted() };
                            let cross_stroke = Stroke::new(1.5, cross_color);
                            sp.line_segment(
                                [egui::pos2(cc.x - half, cc.y - half), egui::pos2(cc.x + half, cc.y + half)],
                                cross_stroke,
                            );
                            sp.line_segment(
                                [egui::pos2(cc.x + half, cc.y - half), egui::pos2(cc.x - half, cc.y + half)],
                                cross_stroke,
                            );
                            if clear.clicked() {
                                self.proj_search.clear();
                            }
                        }
                        if sresp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                    });
                });
                ui.add_space(10.0);

                // ---- filtro en memoria ----
                let q = self.proj_search.trim().to_lowercase();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let (status, date) = (self.proj_status, self.proj_date);
                let filtered: Vec<Project> = self
                    .projects
                    .iter()
                    .filter(|p| {
                        let hay_match = q.is_empty() || {
                            let hay = format!(
                                "{} {} {} {}",
                                p.name,
                                p.srt_source.clone().unwrap_or_default(),
                                p.audio.clone().unwrap_or_default(),
                                p.video.clone().unwrap_or_default()
                            )
                            .to_lowercase();
                            hay.contains(&q)
                        };
                        let status_match = match status {
                            ProjStatusFilter::All => true,
                            ProjStatusFilter::Aligned => p.aligned,
                            ProjStatusFilter::Unaligned => !p.aligned,
                        };
                        let date_match = match date {
                            ProjDateFilter::Any => true,
                            ProjDateFilter::Today => {
                                p.modified > 0 && p.modified / 86_400 == now / 86_400
                            }
                            ProjDateFilter::Week => p.modified > 0 && p.modified + 7 * 86_400 >= now,
                            ProjDateFilter::Month => {
                                p.modified > 0 && p.modified + 30 * 86_400 >= now
                            }
                        };
                        hay_match && status_match && date_match
                    })
                    .cloned()
                    .collect();
                let filtering = status != ProjStatusFilter::All
                    || date != ProjDateFilter::Any
                    || !q.is_empty();
                let count_text = if filtering {
                    format!("{} de {} proyectos", filtered.len(), self.projects.len())
                } else {
                    format!("{} proyectos", self.projects.len())
                };
                ui.label(RichText::new(count_text).size(11.5).color(dim()));
                ui.add_space(8.0);

                let mut action: Option<ProjAction> = None;
                let mut open_new = false;
                const CARD_W: f32 = 198.0;
                const CARD_H: f32 = 86.0;

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.projects.is_empty() {
                        ui.label(
                            RichText::new(
                                "Todavía no hay proyectos guardados. Creá uno con «＋ Nuevo proyecto» o arrastrá un SRT y su audio/video.",
                            )
                            .size(12.0)
                            .color(dim()),
                        );
                        ui.add_space(8.0);
                    } else if filtered.is_empty() {
                        ui.label(
                            RichText::new(
                                "Ningún proyecto coincide con la búsqueda o los filtros. Probá con otras palabras o limpiá los filtros.",
                            )
                            .size(12.0)
                            .color(dim()),
                        );
                        ui.add_space(8.0);
                    }
                    ui.spacing_mut().item_spacing = egui::vec2(14.0, 14.0);
                    ui.horizontal_wrapped(|ui| {
                        // ---- tarjeta «Nuevo proyecto» ----
                        let (nrect, nresp) = ui.allocate_exact_size(
                            egui::vec2(CARD_W, CARD_H),
                            Sense::click(),
                        );
                        let np = ui.painter_at(nrect);
                        draw_accent_card(&np, nrect, nresp.hovered());
                        np.text(
                            egui::pos2(nrect.center().x, nrect.center().y - 11.0),
                            Align2::CENTER_CENTER,
                            "＋",
                            FontId::proportional(24.0),
                            Color32::WHITE,
                        );
                        np.text(
                            egui::pos2(nrect.center().x, nrect.center().y + 16.0),
                            Align2::CENTER_CENTER,
                            "Nuevo proyecto",
                            bold(12.5),
                            Color32::WHITE,
                        );
                        if nresp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if nresp.clicked() {
                            open_new = true;
                        }

                        // ---- tarjetas de proyectos ----
                        for p in &filtered {
                            let active = self.project.as_ref().is_some_and(|c| c.id == p.id);
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(CARD_W, CARD_H),
                                Sense::click(),
                            );
                            let hovered = resp.hovered();
                            if hovered {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let fill = if hovered {
                                glass(transparent, 28, 34, 56, 240)
                            } else {
                                glass(transparent, 20, 25, 42, 235)
                            };
                            ui.painter().rect(
                                rect,
                                CornerRadius::same(17),
                                fill,
                                Stroke::new(
                                    if active || hovered { 1.3 } else { 1.0 },
                                    if active || hovered { accent() } else { border() },
                                ),
                                egui::StrokeKind::Inside,
                            );
                            let has_media = p.audio.is_some() || p.video.is_some();
                            let tip = format!(
                                "{}\n{} · {} · {}",
                                p.name,
                                if p.aligned { "Alineado" } else { "Sin alinear" },
                                format_relative(p.modified),
                                if has_media { "con audio/video" } else { "sólo SRT" }
                            );
                            let mut card_action: Option<ProjAction> = None;
                            let mut inner_click = false;
                            let in_rename =
                                self.rename_target.as_deref() == Some(p.id.as_str());
                            let inner = rect.shrink2(egui::vec2(13.0, 8.0));
                            let mut card_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(inner)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            card_ui.spacing_mut().item_spacing = egui::vec2(4.0, 6.0);
                            card_ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&p.name).font(bold(13.0)).color(text()),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let more = ui.add(
                                            egui::Button::new(
                                                RichText::new("⋯").size(14.0).color(muted()),
                                            )
                                            .frame(false)
                                            .min_size(egui::vec2(20.0, 18.0)),
                                        );
                                        let more = more.on_hover_text("Opciones");
                                        if more.clicked() {
                                            inner_click = true;
                                        }
                                        egui::Popup::menu(&more).show(|ui| {
                                            ui.set_min_width(124.0);
                                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                            if ui.button("Abrir").clicked() {
                                                card_action =
                                                    Some(ProjAction::Open(p.clone()));
                                                ui.close();
                                            }
                                            if ui.button("Renombrar").clicked() {
                                                card_action = Some(ProjAction::StartRename(
                                                    p.id.clone(),
                                                    p.name.clone(),
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Borrar").clicked() {
                                                card_action =
                                                    Some(ProjAction::AskDelete(p.id.clone()));
                                                ui.close();
                                            }
                                        });
                                    },
                                );
                            });
                            if in_rename {
                                card_ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.rename_buffer)
                                            .desired_width(CARD_W - 130.0),
                                    );
                                    if ui.button("Guardar").clicked() {
                                        inner_click = true;
                                        card_action = Some(ProjAction::RenameDone(p.clone()));
                                    }
                                    if ui.button("X").clicked() {
                                        inner_click = true;
                                        card_action = Some(ProjAction::CancelRename);
                                    }
                                });
                            } else {
                                card_ui.horizontal(|ui| {
                                    let col = if p.aligned { OK } else { WARN };
                                    let (drect, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 8.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().circle_filled(drect.center(), 3.0, col);
                                    ui.label(
                                        RichText::new(if p.aligned {
                                            "Alineado"
                                        } else {
                                            "Sin alinear"
                                        })
                                        .size(10.5)
                                        .color(muted()),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format_relative(p.modified))
                                                    .size(10.0)
                                                    .color(dim()),
                                            );
                                        },
                                    );
                                });
                            }
                            if !inner_click && !in_rename && resp.clicked() {
                                card_action = Some(ProjAction::Open(p.clone()));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Abrir").clicked() {
                                    card_action = Some(ProjAction::Open(p.clone()));
                                    ui.close();
                                }
                                if ui.button("Renombrar").clicked() {
                                    card_action = Some(ProjAction::StartRename(
                                        p.id.clone(),
                                        p.name.clone(),
                                    ));
                                    ui.close();
                                }
                                if ui.button("Borrar").clicked() {
                                    card_action = Some(ProjAction::AskDelete(p.id.clone()));
                                    ui.close();
                                }
                            });
                            let _ = resp.on_hover_text(tip);
                            if let Some(a) = card_action {
                                action = Some(a);
                            }
                        }
                    });
                });

                // ---- modal de confirmación de borrado ----
                if let Some(id) = self.confirm_delete.clone() {
                    let name = self
                        .projects
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| id.clone());
                    let ctx = ui.ctx().clone();
                    let modal = egui::Modal::new(egui::Id::unique("delete_project_modal"))
                        .frame(
                            egui::Frame::new()
                                .fill(glass(transparent, 22, 27, 44, 246))
                                .stroke(Stroke::new(1.0, border()))
                                .corner_radius(CornerRadius::same(18))
                                .inner_margin(egui::Margin::symmetric(22, 18)),
                        )
                        .show(&ctx, |ui| {
                            ui.set_max_width(360.0);
                            ui.label(
                                RichText::new("Borrar proyecto")
                                    .font(bold(16.0))
                                    .color(text()),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "Se va a borrar «{name}» y su SRT guardado. No se puede deshacer."
                                ))
                                .size(12.5)
                                .color(muted()),
                            );
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                if ui.button("Cancelar").clicked() {
                                    action = Some(ProjAction::CancelDelete);
                                }
                                let del = ui.add(
                                    egui::Button::new(
                                        RichText::new("Borrar").color(Color32::WHITE),
                                    )
                                    .fill(BAD),
                                );
                                if del.clicked() {
                                    action = Some(ProjAction::Delete(id.clone()));
                                }
                            });
                        });
                    if modal.should_close() {
                        action = Some(ProjAction::CancelDelete);
                    }
                }

                if open_new {
                    self.reset_new_project();
                }
                self.apply_proj_action(action);
            });
    }

    fn apply_proj_action(&mut self, action: Option<ProjAction>) {
        match action {
            Some(ProjAction::Open(p)) => {
                self.confirm_delete = None;
                self.view = View::Editor;
                self.open_project(p);
            }
            Some(ProjAction::AskDelete(id)) => self.confirm_delete = Some(id),
            Some(ProjAction::CancelDelete) => self.confirm_delete = None,
            Some(ProjAction::Delete(id)) => {
                match delete_project(&id) {
                    Ok(()) => self.status = "Proyecto borrado".to_string(),
                    Err(err) => self.status = err,
                }
                self.confirm_delete = None;
                self.projects = list_projects();
                if self.project.as_ref().map(|p| p.id.as_str()) == Some(id.as_str()) {
                    self.project = None;
                }
            }
            Some(ProjAction::StartRename(id, name)) => {
                self.rename_target = Some(id);
                self.rename_buffer = name;
                self.confirm_delete = None;
            }
            Some(ProjAction::RenameDone(p)) => {
                let new_name = self.rename_buffer.trim().to_string();
                let content =
                    if self.project.as_ref().map(|c| c.id.as_str()) == Some(p.id.as_str()) {
                        self.srt.as_ref().map(serialize_srt).unwrap_or_default()
                    } else {
                        load_project_srt(&p).unwrap_or_default()
                    };
                let updated = Project {
                    name: new_name,
                    ..p.clone()
                };
                match projects::save_project(&updated, &content) {
                    Ok(saved) => {
                        self.project = Some(saved.clone());
                        self.status = format!("Proyecto renombrado: {}", saved.name);
                        self.rename_target = None;
                        self.projects = list_projects();
                    }
                    Err(err) => self.status = err,
                }
            }
            Some(ProjAction::CancelRename) => {
                self.rename_target = None;
            }
            None => {}
        }
    }


    fn project_ids(&self) -> Vec<String> {
        self.projects.iter().map(|p| p.id.clone()).collect()
    }

    fn save_project_now(&mut self) {
        let Some(mut proj) = self.project.clone() else {
            return;
        };
        let Some(srt) = &self.srt else { return };
        let content = serialize_srt(srt);
        proj.aligned = self.stats.is_some();
        match projects::save_project(&proj, &content) {
            Ok(updated) => {
                self.project = Some(updated.clone());
                self.projects.retain(|p| p.id != updated.id);
                self.projects.insert(0, updated);
            }
            Err(err) => self.status = format!("No se pudo guardar el proyecto: {err}"),
        }
    }

    fn attach_project_for_source(&mut self) {
        let Some(src) = self.srt_source.clone() else {
            return;
        };
        let src_str = src.to_string_lossy().to_string();
        let audio_str = self.audio.as_ref().map(|a| a.to_string_lossy().to_string());
        let video_str = self.video.as_ref().map(|v| v.to_string_lossy().to_string());
        let mut proj = match self
            .projects
            .iter()
            .find(|p| p.srt_source.as_deref() == Some(src_str.as_str()))
            .cloned()
        {
            Some(p) => p,
            None => {
                let name = src
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Proyecto")
                    .to_string();
                let ids = self.project_ids();
                Project {
                    id: projects::unique_id(&name, &ids),
                    name,
                    srt_source: Some(src_str),
                    audio: None,
                    video: None,
                    modified: 0,
                    aligned: false,
                }
            }
        };
        if audio_str.is_some() {
            proj.audio = audio_str;
        }
        if video_str.is_some() {
            proj.video = video_str;
        }
        self.project = Some(proj);
        self.save_project_now();
    }

    fn open_project(&mut self, p: Project) {
        match load_project_srt(&p) {
            Ok(content) => match parse_srt(&content, p.srt_source.as_deref()) {
                Ok(file) => {
                    self.warnings = file.validate();
                    self.srt = Some(file);
                    self.selected = None;
                    self.undo.clear();
                    self.redo.clear();
                    self.stats = None;
                    self.project = Some(p.clone());
                    self.srt_source = p.srt_source.as_ref().map(PathBuf::from);
                    self.path = self.srt_source.clone();
                    // El video no se usa para vista previa: si el proyecto tiene
                    // audio se usa ese; si sólo hay video, se decodifica su audio.
                    self.video = None;
                    self.video_frames.clear();
                    self.video_texture = None;
                    self.video_extracting = false;
                    let media_path = p
                        .audio
                        .as_ref()
                        .filter(|a| Path::new(a).exists())
                        .or_else(|| p.video.as_ref().filter(|v| Path::new(v).exists()));
                    if let Some(media) = media_path {
                        self.open_audio(PathBuf::from(media));
                    }
                    self.status = format!("Proyecto abierto: {}", p.name);
                }
                Err(err) => self.status = format!("El proyecto tiene un SRT inválido: {err}"),
            },
            Err(err) => self.status = err,
        }
    }

    #[allow(dead_code)]
    fn start_video_frames(&mut self, path: PathBuf) {
        if let Some((_, old)) = self.video_frames.first()
            && let Some(dir) = old.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
        let (preview_w, preview_fps) = video_preview_params(&self.settings.video_preview);
        self.video_preview_fps = preview_fps;
        self.video_extracting = true;
        self.video_texture = None;
        self.video_frames.clear();
        self.video_error = None;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("sincro-frames-{}-{stamp}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (tx, rx) = channel::<VideoMsg>();
        self.video_rx = Some(rx);
        self.status = "Extrayendo cuadros del video con ffmpeg…".to_string();
        std::thread::spawn(move || {
            let collect = |dir: &PathBuf| -> Vec<PathBuf> {
                let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                    .map(|rd| {
                        rd.filter_map(|e| e.ok())
                            .map(|e| e.path())
                            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jpg"))
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort();
                files
            };
            let clean = |dir: &PathBuf| {
                if let Ok(rd) = std::fs::read_dir(dir) {
                    for e in rd.flatten() {
                        if e.path().extension().and_then(|x| x.to_str()) == Some("jpg") {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
            };
            // 1) intento con decodificación por hardware (VAAPI) si hay GPU;
            // 2) reserva en CPU (siempre funciona).
            let mut attempts: Vec<Option<String>> = Vec::new();
            #[cfg(target_os = "linux")]
            {
                for dev in ["/dev/dri/renderD128", "/dev/dri/renderD129"] {
                    if Path::new(dev).exists() {
                        attempts.push(Some(dev.to_string()));
                        break;
                    }
                }
            }
            attempts.push(None);
            let mut last_err = String::from("no se pudo extraer el video");
            for (attempt_idx, hw) in attempts.iter().enumerate() {
                clean(&dir);
                let mut cmd = std::process::Command::new("ffmpeg");
                cmd.args(["-v", "error", "-y", "-an"]);
                if let Some(dev) = hw {
                    cmd.args([
                        "-hwaccel",
                        "vaapi",
                        "-vaapi_device",
                        dev,
                        "-hwaccel_output_format",
                        "vaapi",
                    ]);
                    cmd.arg("-i").arg(&path);
                    cmd.args([
                        "-vf",
                        &format!(
                            "fps={preview_fps},scale_vaapi=w={preview_w}:h=-2,hwdownload,format=nv12"
                        ),
                        "-q:v",
                        "5",
                    ]);
                } else {
                    cmd.arg("-i").arg(&path);
                    cmd.args([
                        "-vf",
                        &format!(
                            "fps={preview_fps},scale={preview_w}:-2:flags=fast_bilinear"
                        ),
                        "-q:v",
                        "5",
                    ]);
                }
                cmd.arg(dir.join("f_%05d.jpg"))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        last_err = format!("no se pudo ejecutar ffmpeg: {e}");
                        continue;
                    }
                };
                let mut last_sent = 0usize;
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            if !status.success() {
                                last_err = "ffmpeg no pudo extraer los cuadros del video".to_string();
                                break;
                            }
                            let files = collect(&dir);
                            if files.is_empty() {
                                last_err = "no se generaron cuadros del video".to_string();
                                break;
                            }
                            let _ = tx.send(VideoMsg::Frames(files, true));
                            return;
                        }
                        Ok(None) => {
                            let files = collect(&dir);
                            if files.len() >= last_sent + 4
                                || (last_sent == 0 && !files.is_empty())
                            {
                                last_sent = files.len();
                                if tx.send(VideoMsg::Frames(files, false)).is_err() {
                                    let _ = child.kill();
                                    return;
                                }
                            }
                            std::thread::sleep(Duration::from_millis(350));
                        }
                        Err(e) => {
                            last_err = format!("ffmpeg falló: {e}");
                            break;
                        }
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                if attempt_idx + 1 < attempts.len() {
                    continue;
                }
            }
            let _ = tx.send(VideoMsg::Error(last_err));
        });
    }

    fn apply_volume(&self) {
        if let Some(p) = &self.player {
            p.set_volume(if self.muted { 0.0 } else { self.volume });
        }
    }

    /// Elige el audio del proyecto. Si es un video, se usa su pista de audio
    /// (sin vista previa de video).
    fn open_media(&mut self, path: PathBuf) {
        if let Some((_, old)) = self.video_frames.first()
            && let Some(dir) = old.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.video = None;
        self.video_frames.clear();
        self.video_texture = None;
        self.video_error = None;
        self.video_extracting = false;
        self.open_audio(path);
        if let Some(proj) = &mut self.project {
            proj.video = None;
        }
        self.save_project_now();
    }

    fn open_srt(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(content) => match parse_srt(&content, path.to_str()) {
                Ok(file) => {
                    let count = file.cues.len();
                    self.warnings = file.validate();
                    self.srt = Some(file);
                    self.selected = None;
                    self.path = Some(path.clone());
                    self.srt_source = Some(path.clone());
                    self.stats = None;
                    self.undo.clear();
                    self.redo.clear();
                    if let Some(proj) = &mut self.project {
                        // Cambiar el SRT dentro del proyecto abierto: se conserva
                        // el mismo proyecto (y su audio/video), no se crea otro.
                        proj.srt_source = Some(path.to_string_lossy().to_string());
                        self.status = format!(
                            "Subtítulos cambiados en este proyecto: {count} cues"
                        );
                        self.save_project_now();
                    } else {
                        self.status = format!("{count} subtítulos cargados");
                        self.attach_project_for_source();
                    }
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
        self.tl_start = 0.0;
        if let Some((dur, peaks)) = load_peaks_cache(&path) {
            self.duration = dur;
            self.peaks = peaks;
            self.zoom = (self.duration as f32 / 45.0).clamp(1.0, 8.0);
        }
        self.status = format!("Decodificando audio: {}", path.display());
        self.stage = "Decodificando audio…".to_string();
        if let Some(proj) = &mut self.project {
            proj.audio = Some(path.to_string_lossy().to_string());
        }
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
        // zoom inicial: ventana de ~45 s (legible, con scroll horizontal)
        self.zoom = (self.duration as f32 / 45.0).clamp(1.0, 8.0);
        self.tl_start = 0.0;
        let samples = Arc::new(samples);
        self.local_pos = 0.0;
        self.samples = Some(samples.clone());
        self.peaks = peaks.clone();
        if let Some(audio) = &self.audio {
            save_peaks_cache(audio, self.duration, &peaks);
        }
        match Player::new(samples.as_ref().clone(), 16_000) {
            Ok(player) => {
                if self.loop_enabled {
                    player.set_loop(self.current_loop_range());
                }
                player.set_speed(self.speed);
                player.set_volume(if self.muted { 0.0 } else { self.volume });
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
        if self.zoom > 1.01 && self.duration > 0.0 {
            let span = (self.duration / self.zoom as f64).min(self.duration);
            if s < self.tl_start || s > self.tl_start + span {
                self.tl_start = (s - span * 0.5).clamp(0.0, (self.duration - span).max(0.0));
            }
        }
        self.sync_selection_to_playhead();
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
        let start = self.tl_start.clamp(0.0, (dur - span).max(0.0));
        (start, start + span)
    }

    fn timeline_span(&self) -> f64 {
        let dur = self.duration.max(0.001);
        if self.zoom <= 1.01 {
            dur
        } else {
            (dur / self.zoom as f64).min(dur)
        }
    }

    fn timeline_scroll_to(&mut self, start: f64) {
        let dur = self.duration.max(0.001);
        let span = self.timeline_span();
        self.tl_start = start.clamp(0.0, (dur - span).max(0.0));
    }

    fn timeline_zoom_to(&mut self, zoom: f32, anchor: Option<f64>) {
        let dur = self.duration.max(0.001);
        let old_span = self.timeline_span();
        let anchor = anchor.unwrap_or_else(|| self.playhead());
        let old_start = self.tl_start.clamp(0.0, (dur - old_span).max(0.0));
        let frac = if old_span > 0.0 {
            ((anchor - old_start) / old_span).clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.zoom = zoom.clamp(1.0, 32.0);
        let new_span = self.timeline_span();
        let new_start = anchor - frac * new_span;
        self.tl_start = new_start.clamp(0.0, (dur - new_span).max(0.0));
    }

    /// Muestra el cue en la lista y, si el zoom lo deja fuera, mueve la línea de tiempo.
    fn reveal_cue(&mut self, idx: usize) {
        self.list_scroll = Some(idx);
        self.reveal_cue_in_timeline(idx);
    }

    fn reveal_cue_in_timeline(&mut self, idx: usize) {
        if self.zoom <= 1.01 || self.duration <= 0.0 {
            return;
        }
        let span = self.timeline_span();
        if let Some(cue) = self.srt.as_ref().and_then(|s| s.cues.get(idx)) {
            let a = cue.start_ms as f64 / 1000.0;
            let b = cue.end_ms as f64 / 1000.0;
            if a < self.tl_start || b > self.tl_start + span {
                let center = (a + b) / 2.0;
                self.timeline_scroll_to(center - span / 2.0);
            }
        }
    }

    fn cue_overlap_error(&self, idx: usize, start_ms: i64, end_ms: i64) -> Option<String> {
        let cues = &self.srt.as_ref()?.cues;
        if idx > 0
            && let Some(prev) = cues.get(idx - 1)
            && start_ms < prev.end_ms + 10
        {
            return Some(format!(
                "Se solapa con #{:03} (termina en {})",
                idx,
                ms_to_timestamp(prev.end_ms)
            ));
        }
        if let Some(next) = cues.get(idx + 1)
            && end_ms > next.start_ms - 10
        {
            return Some(format!(
                "Se solapa con #{:03} (empieza en {})",
                idx + 2,
                ms_to_timestamp(next.start_ms)
            ));
        }
        None
    }

    fn cue_index_at(&self, seconds: f64) -> Option<usize> {
        let p = seconds * 1000.0;
        self.srt
            .as_ref()?
            .cues
            .iter()
            .position(|c| p >= c.start_ms as f64 && p <= c.end_ms as f64)
    }

    /// Mantiene seleccionado el cue que está bajo el cabezal.
    fn sync_selection_to_playhead(&mut self) {
        if let Some(idx) = self.cue_index_at(self.playhead()) {
            if self.selected != Some(idx) {
                self.selected = Some(idx);
                self.refresh_loop();
                self.list_scroll = Some(idx);
            }
            self.refresh_loop();
        }
    }

    fn jump_cue(&mut self, forward: bool) {
        let Some(srt) = &self.srt else { return };
        let pos_ms = (self.playhead() * 1000.0).round() as i64;
        let target = if forward {
            srt.cues
                .iter()
                .enumerate()
                .find(|(_, c)| c.start_ms > pos_ms + 20)
                .map(|(i, c)| (i, c.start_ms))
        } else {
            srt.cues
                .iter()
                .enumerate()
                .rev()
                .find(|(_, c)| c.start_ms < pos_ms - 60)
                .map(|(i, c)| (i, c.start_ms))
        };
        if let Some((i, start_ms)) = target {
            self.selected = Some(i);
            self.seek(start_ms as f64 / 1000.0);
            self.refresh_loop();
            self.reveal_cue(i);
        }
    }

    fn select_cue_step(&mut self, delta: isize) {
        let Some(srt) = &self.srt else { return };
        let n = srt.cues.len();
        if n == 0 {
            return;
        }
        let idx = match self.selected {
            Some(i) => (i as isize + delta).clamp(0, n as isize - 1) as usize,
            None if delta >= 0 => 0,
            None => n - 1,
        };
        self.selected = Some(idx);
        self.refresh_loop();
        self.reveal_cue(idx);
    }

    fn export_to(&mut self, path: PathBuf, vtt: bool) {
        let Some(srt) = &self.srt else {
            self.status = "No hay subtítulos para exportar".to_string();
            return;
        };
        let content = if vtt {
            serialize_vtt(srt)
        } else {
            serialize_srt(srt)
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            if let Err(err) = std::fs::create_dir_all(parent) {
                self.status = format!(
                    "No se pudo crear la carpeta {}: {err}",
                    parent.display()
                );
                return;
            }
        }
        match std::fs::write(&path, content) {
            Ok(()) => {
                self.status = format!("Exportado a {}", path.display());
            }
            Err(err) => {
                self.status = format!("No se pudo exportar a {}: {err}", path.display());
            }
        }
    }

    fn local_media_for_gen(&self) -> Option<PathBuf> {
        if self.show_new_project {
            self.new_media.clone()
        } else {
            self.audio.clone().or_else(|| self.video.clone())
        }
    }

    /// Genera un SRT gratis con Whisper local; si `lyrics` viene, alinea esa
    /// letra (una línea por subtítulo) a los tiempos detectados en el audio.
    fn whisper_model(&self) -> String {
        std::env::var("SINCRO_MODEL").unwrap_or_else(|_| {
            let m = self.settings.whisper_model.trim();
            if m.is_empty() {
                DEFAULT_MODEL.to_string()
            } else {
                m.to_string()
            }
        })
    }

    fn start_local_srt(&mut self, audio: PathBuf, lyrics: Option<String>, cloud: bool) {
        let (tx, rx) = channel::<Msg>();
        self.rx = Some(rx);
        self.progress = 0.0;
        self.stage = if cloud {
            "Transcribiendo con Whisper en la nube (Groq)…".to_string()
        } else if lyrics.is_some() {
            "Alineando la letra con Whisper…".to_string()
        } else {
            "Transcribiendo con Whisper (local)…".to_string()
        };
        let cloud_key = self.settings.groq_api_key.clone();
        let cloud_model = self.settings.groq_model.clone();
        let lang_setting = self.settings.whisper_language.clone();
        let model = self.whisper_model();
        let separate = self.separate_vocals && self.has_demucs && !cloud;
        let demucs_cmd = self.demucs_cmd.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.worker_cancel = Some(cancel.clone());
        let notice_title = if cloud {
            "Transcribiendo con Groq…"
        } else if lyrics.is_some() {
            "Alineando la letra con Whisper…"
        } else {
            "Transcribiendo con Whisper…"
        };
        let wid = self.notify(
            notice_title,
            "Podés cancelar desde acá o desde notificaciones.".to_string(),
            NoticeKind::Info,
            Some(0.0),
        );
        self.worker_notice = Some(wid);
        self.set_notice_cancel(wid, NoticeCancel::Worker);
        if !cloud && sincro::whisper::installed_model_bytes(&model).is_none() {
            self.inline_model_download = Some(model.clone());
            let has_notice = self
                .model_notice
                .map(|id| self.notices.iter().any(|n| n.id == id))
                .unwrap_or(false);
            if !has_notice {
                let id = self.notify(
                    format!("Descargando modelo {model}"),
                    "Se descarga una sola vez; la transcripción arranca al terminar.".to_string(),
                    NoticeKind::Info,
                    Some(0.0),
                );
                self.model_notice = Some(id);
            }
        }
        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let tx_send = tx.clone();
            let tx_whisper = tx.clone();
            let cancel_thread = cancel.clone();
            let send = move |p: f32, s: &str| {
                let _ = tx_send.send(Msg::Progress(p, s.to_string()));
            };
            let result: Result<SrtFile, String> = (|| {
                let language = whisper_language_iso(&lang_setting);
                if cloud {
                    send(0.15, "Subiendo el audio a Groq…");
                    let words = transcribe_groq(&cloud_key, &cloud_model, &audio, language)?;
                    send(0.8, "Armando subtítulos…");
                    return if let Some(text) = lyrics {
                        srt_gen::align_lyrics(&text, &words, 0.0).map(|(srt, _)| srt)
                    } else {
                        srt_gen::srt_from_words(&words)
                    };
                }
                let samples = if separate {
                    send(0.04, "Separando voz con Demucs…");
                    let out_dir =
                        std::env::temp_dir().join(format!("sincro-demucs-{}", std::process::id()));
                    run_demucs_cancellable(&demucs_cmd, &out_dir, &audio, &cancel_thread)?;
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
                if cancel_thread.load(Ordering::Relaxed) {
                    return Err("Cancelado".to_string());
                }
                send(0.05, "Preparando modelo de Whisper…");
                let model_path = sincro::whisper::ensure_model_cancellable(
                    &model,
                    |done, total| {
                        let p = match total {
                            Some(total) if total > 0 => 0.05 + 0.10 * (done as f32 / total as f32),
                            _ => 0.10,
                        };
                        let _ = tx_whisper.clone().send(Msg::Progress(
                            p,
                            format!("Descargando modelo… {:.0} MB", done as f32 / 1_048_576.0),
                        ));
                    },
                    &cancel_thread,
                )?;
                send(0.16, "Transcribiendo con Whisper…");
                let words = transcribe_words(
                    &samples,
                    &model_path,
                    Arc::new({
                        let tx = tx.clone();
                        move |pct: i32| {
                            let p = 0.16 + 0.6 * (pct.clamp(0, 100) as f32 / 100.0);
                            let _ = tx.send(Msg::Progress(
                                p,
                                "Transcribiendo con Whisper…".to_string(),
                            ));
                        }
                    }),
                    lyrics.as_deref(),
                    language,
                    cancel_thread.clone(),
                )?;
                if let Some(text) = lyrics {
                    send(0.85, "Alineando la letra…");
                    let duration = samples.len() as f64 / 16_000.0;
                    srt_gen::align_lyrics(&text, &words, duration).map(|(srt, _)| srt)
                } else {
                    send(0.85, "Armando subtítulos…");
                    srt_gen::srt_from_words(&words)
                }
            })();
            let _ = tx_progress.send(Msg::SrtReady(Box::new(result)));
        });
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

        let model = self.whisper_model();
        let cloud_align = self.settings.whisper_align_groq
            && !self.settings.groq_api_key.trim().is_empty();
        let groq_key = self.settings.groq_api_key.clone();
        let groq_model = self.settings.groq_model.clone();
        let lang_setting = self.settings.whisper_language.clone();
        let guide = srt_prompt_guide(&srt);
        if !cloud_align && sincro::whisper::installed_model_bytes(&model).is_none() {
            self.inline_model_download = Some(model.clone());
            let has_notice = self
                .model_notice
                .map(|id| self.notices.iter().any(|n| n.id == id))
                .unwrap_or(false);
            if !has_notice {
                let id = self.notify(
                    format!("Descargando modelo {model}"),
                    "Se descarga una sola vez; la alineación arranca al terminar.".to_string(),
                    NoticeKind::Info,
                    Some(0.0),
                );
                self.model_notice = Some(id);
            }
        }
        let separate = self.separate_vocals && self.has_demucs;
        let demucs_cmd = self.demucs_cmd.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.worker_cancel = Some(cancel.clone());
        let wid = self.notify(
            if cloud_align {
                "Alineando con Groq…"
            } else {
                "Alineando con Whisper…"
            },
            "Podés cancelar desde acá o desde notificaciones.".to_string(),
            NoticeKind::Info,
            Some(0.0),
        );
        self.worker_notice = Some(wid);
        self.set_notice_cancel(wid, NoticeCancel::Worker);
        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let tx_send = tx.clone();
            let tx_whisper = tx.clone();
            let cancel_thread = cancel.clone();
            let send = move |p: f32, s: &str| {
                let _ = tx_send.send(Msg::Progress(p, s.to_string()));
            };
            let result = (|| -> Result<(SrtFile, AlignStats), String> {
                let language = whisper_language_iso(&lang_setting);
                if cloud_align {
                    send(0.10, "Subiendo el audio a Groq…");
                    let words = transcribe_groq(&groq_key, &groq_model, &audio, language)?;
                    if cancel_thread.load(Ordering::Relaxed) {
                        return Err("Cancelado".to_string());
                    }
                    send(0.82, "Alineando subtítulos con los tiempos de Groq…");
                    return align_srt_with_words(&srt, &words);
                }
                let samples = if separate {
                    send(0.04, "Separando voz con Demucs…");
                    let out_dir =
                        std::env::temp_dir().join(format!("sincro-demucs-{}", std::process::id()));
                    run_demucs_cancellable(&demucs_cmd, &out_dir, &audio, &cancel_thread)?;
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
                if cancel_thread.load(Ordering::Relaxed) {
                    return Err("Cancelado".to_string());
                }
                send(0.05, "Preparando modelo de Whisper…");
                let model_path = sincro::whisper::ensure_model_cancellable(
                    &model,
                    |done, total| {
                        let p = match total {
                            Some(total) if total > 0 => 0.05 + 0.10 * (done as f32 / total as f32),
                            _ => 0.10,
                        };
                        let _ = tx_whisper.clone().send(Msg::Progress(
                            p,
                            format!("Descargando modelo… {:.0} MB", done as f32 / 1_048_576.0),
                        ));
                    },
                    &cancel_thread,
                )?;
                send(0.16, "Transcribiendo con Whisper…");
                let mut whisper_words = transcribe_words(
                    &samples,
                    &model_path,
                    Arc::new({
                        let tx = tx.clone();
                        move |pct: i32| {
                            let p = 0.16 + 0.46 * (pct.clamp(0, 100) as f32 / 100.0);
                            let _ = tx
                                .send(Msg::Progress(p, "Transcribiendo con Whisper…".to_string()));
                        }
                    }),
                    Some(&guide),
                    language,
                    cancel_thread.clone(),
                )?;
                if whisper_words.is_empty() {
                    send(
                        0.64,
                        "Transcripción vacía — reintentando guiado por el texto del SRT…",
                    );
                    let retry_guide = if guide.is_empty() {
                        srt.cues
                            .iter()
                            .map(|c| c.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        guide.clone()
                    };
                    whisper_words = transcribe_words(
                        &samples,
                        &model_path,
                        Arc::new({
                            let tx = tx.clone();
                            move |pct: i32| {
                                let p = 0.64 + 0.14 * (pct.clamp(0, 100) as f32 / 100.0);
                                let _ =
                                    tx.send(Msg::Progress(p, "Alineamiento guiado…".to_string()));
                            }
                        }),
                        Some(&retry_guide),
                        language,
                        cancel_thread.clone(),
                    )?;
                }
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
        self.save_project_now();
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
        self.save_project_now();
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
                self.save_project_now();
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

    fn add_cue_here(&mut self) {
        let at_ms = (self.playhead() * 1000.0).round() as i64;
        let before = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        self.with_snapshot(|cues| add_cue_at(cues, at_ms));
        let after = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        if after > before {
            self.status = if after == before + 1 {
                "Subtítulo agregado".to_string()
            } else {
                "Subtítulo partido".to_string()
            };
        }
    }

    fn merge_prev_selected(&mut self) {
        let Some(idx) = self.selected else { return };
        let before = self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0);
        self.with_snapshot(|cues| merge_with_prev(cues, idx));
        if self.srt.as_ref().map(|s| s.cues.len()).unwrap_or(0) < before {
            self.selected = Some(idx.saturating_sub(1));
            self.status = "Subtítulo fusionado con el anterior".to_string();
        }
    }

    fn copy_selected(&mut self) {
        if let Some(i) = self.selected {
            self.clipboard_cue = self.srt.as_ref().and_then(|s| s.cues.get(i)).cloned();
            if self.clipboard_cue.is_some() {
                self.status = "Subtítulo copiado".to_string();
            }
        }
    }

    fn paste_clipboard(&mut self) {
        let (Some(tpl), Some(srt)) = (self.clipboard_cue.clone(), self.srt.clone()) else {
            return;
        };
        let at_ms = (self.playhead() * 1000.0).round() as i64;
        let mut cues = srt.cues.clone();
        match paste_cue(&mut cues, &tpl, at_ms) {
            Ok(()) => {
                self.undo.push(srt.cues);
                self.redo.clear();
                if let Some(s) = &mut self.srt {
                    s.cues = cues;
                    self.warnings = s.validate();
                }
                self.status = "Subtítulo pegado".to_string();
                self.save_project_now();
            }
            Err(err) => self.status = err,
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

    fn notify(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        kind: NoticeKind,
        progress: Option<f32>,
    ) -> u64 {
        let id = self.notice_seq;
        self.notice_seq += 1;
        self.notices.push(Notice {
            id,
            title: title.into(),
            detail: detail.into(),
            kind,
            progress,
            active: progress.is_some(),
            cancel: None,
        });
        id
    }

    fn update_notice(
        &mut self,
        id: u64,
        title: Option<String>,
        detail: Option<String>,
        kind: Option<NoticeKind>,
        progress: Option<Option<f32>>,
        active: Option<bool>,
    ) {
        if let Some(n) = self.notices.iter_mut().find(|n| n.id == id) {
            if let Some(t) = title {
                n.title = t;
            }
            if let Some(d) = detail {
                n.detail = d;
            }
            if let Some(k) = kind {
                n.kind = k;
            }
            if let Some(p) = progress {
                n.progress = p;
            }
            if let Some(a) = active {
                n.active = a;
            }
        }
    }

    fn set_notice_cancel(&mut self, id: u64, cancel: NoticeCancel) {
        if let Some(n) = self.notices.iter_mut().find(|n| n.id == id) {
            n.cancel = Some(cancel);
        }
    }

    fn cancel_worker(&mut self) {
        if let Some(c) = self.worker_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        if self.rx.take().is_some() {
            self.progress = 0.0;
            self.stage.clear();
            self.inline_model_download = None;
            self.status = "Proceso cancelado".to_string();
            if let Some(id) = self.worker_notice.take() {
                self.update_notice(
                    id,
                    Some("Proceso cancelado".to_string()),
                    None,
                    Some(NoticeKind::Warn),
                    Some(None),
                    Some(false),
                );
            }
            if let Some(id) = self.model_notice.take() {
                self.update_notice(
                    id,
                    Some("Proceso cancelado".to_string()),
                    None,
                    Some(NoticeKind::Warn),
                    Some(None),
                    Some(false),
                );
            }
        }
    }

    fn cancel_demucs(&mut self) {
        if let Some(c) = &self.demucs_cancel {
            c.store(true, Ordering::Relaxed);
            self.status = "Cancelando instalación de Demucs…".to_string();
        }
    }

    fn cancel_download(&mut self, name: &str) {
        if let Some(d) = self.downloads.iter().find(|d| d.name == name) {
            d.cancel.store(true, Ordering::Relaxed);
            self.status = format!("Cancelando descarga de {name}…");
        }
    }

    fn start_download(&mut self, name: &str) {
        if self.downloads.iter().any(|d| d.name == name) {
            return;
        }
        if sincro::whisper::installed_model_bytes(name).is_some() {
            return;
        }
        let model = name.to_string();
        let (tx, rx) = channel::<DlMsg>();
        let notice_id = self.notify(
            format!("Descargando modelo {model}"),
            "Se descarga una sola vez; podés seguir usando la app.".to_string(),
            NoticeKind::Info,
            Some(0.0),
        );
        self.set_notice_cancel(notice_id, NoticeCancel::Download(model.clone()));
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.push(Download {
            name: model.clone(),
            rx,
            notice_id,
            cancel: cancel.clone(),
        });
        std::thread::spawn(move || {
            let result = sincro::whisper::ensure_model_cancellable(
                &model,
                |done, total| {
                    let _ = tx.send(DlMsg::Progress(Some(done), total));
                },
                &cancel,
            );
            let _ = tx.send(DlMsg::Done(result));
        });
    }

    fn start_demucs_install(&mut self) {
        if self.demucs_rx.is_some() || self.has_demucs {
            return;
        }
        let (tx, rx) = channel::<DemucsMsg>();
        self.demucs_rx = Some(rx);
        self.demucs_step = "Preparando la instalación…".to_string();
        let id = self.notify(
            "Instalando Demucs…",
            "Preparando la instalación (no hace falta Python)".to_string(),
            NoticeKind::Info,
            Some(0.0),
        );
        self.demucs_notice = Some(id);
        self.set_notice_cancel(id, NoticeCancel::Demucs);
        let cancel = Arc::new(AtomicBool::new(false));
        self.demucs_cancel = Some(cancel.clone());
        std::thread::spawn(move || {
            let report = |text: &str, p: Option<f32>| {
                let _ = tx.send(DemucsMsg::Step(text.to_string(), p));
            };
            let res = sincro::system::install_demucs(&report, &cancel);
            let _ = tx.send(DemucsMsg::Done(res));
        });
    }

    fn poll_demucs(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.demucs_rx.take() else { return };
        loop {
            match rx.try_recv() {
                Ok(DemucsMsg::Step(text, progress)) => {
                    self.demucs_step = text.clone();
                    self.status = text.clone();
                    if let Some(id) = self.demucs_notice {
                        self.update_notice(
                            id,
                            None,
                            Some(text),
                            None,
                            Some(progress),
                            None,
                        );
                    }
                }
                Ok(DemucsMsg::Done(Ok(()))) => {
                    self.demucs_cancel = None;
                    self.demucs_cmd = sincro::system::demucs_command();
                    self.has_demucs = !self.demucs_cmd.is_empty();
                    self.demucs_step.clear();
                    self.status = if self.has_demucs {
                        "Demucs instalado ✓".to_string()
                    } else {
                        "Demucs se instaló pero no se encontró; reiniciá la app".to_string()
                    };
                    if let Some(id) = self.demucs_notice.take() {
                        let (t, k) = if self.has_demucs {
                            ("Demucs instalado".to_string(), NoticeKind::Ok)
                        } else {
                            (
                                "Demucs instalado — reiniciá la app para detectarlo".to_string(),
                                NoticeKind::Warn,
                            )
                        };
                        self.update_notice(id, Some(t), None, Some(k), Some(None), Some(false));
                    }
                    self.demucs_rx = None;
                    return;
                }
                Ok(DemucsMsg::Done(Err(err))) => {
                    self.demucs_step.clear();
                    self.demucs_cancel = None;
                    let cancelled = err.to_lowercase().contains("cancelad");
                    self.status = if cancelled {
                        "Instalación de Demucs cancelada".to_string()
                    } else {
                        format!("No se pudo instalar Demucs: {err}")
                    };
                    if let Some(id) = self.demucs_notice.take() {
                        if cancelled {
                            self.update_notice(
                                id,
                                Some("Instalación cancelada".to_string()),
                                None,
                                Some(NoticeKind::Warn),
                                Some(None),
                                Some(false),
                            );
                        } else {
                            self.update_notice(
                                id,
                                Some("Error instalando Demucs".to_string()),
                                Some(err),
                                Some(NoticeKind::Error),
                                Some(None),
                                Some(false),
                            );
                        }
                    }
                    self.demucs_rx = None;
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.demucs_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(150));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.demucs_step.is_empty() {
                        self.status = "La instalación de Demucs se interrumpió".to_string();
                    }
                    self.demucs_step.clear();
                    self.demucs_rx = None;
                    return;
                }
            }
        }
    }

    fn poll_downloads(&mut self, ctx: &egui::Context) {
        if self.downloads.is_empty() {
            return;
        }
        let mut i = 0;
        while i < self.downloads.len() {
            let mut finished: Option<Result<PathBuf, String>> = None;
            let mut last: Option<(u64, Option<u64>)> = None;
            loop {
                match self.downloads[i].rx.try_recv() {
                    Ok(DlMsg::Progress(done, total)) => {
                        if let Some(d) = done {
                            last = Some((d, total));
                        }
                    }
                    Ok(DlMsg::Done(res)) => {
                        finished = Some(res);
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                }
            }
            let notice_id = self.downloads[i].notice_id;
            let name = self.downloads[i].name.clone();
            let cancelled_flag = self.downloads[i].cancel.load(Ordering::Relaxed);
            if let Some((done, total)) = last {
                let detail = match total {
                    Some(t) if t > 0 => format!(
                        "{:.0} de {:.0} MB",
                        done as f32 / 1_048_576.0,
                        t as f32 / 1_048_576.0
                    ),
                    _ => format!("{:.0} MB", done as f32 / 1_048_576.0),
                };
                let prog = total.filter(|t| *t > 0).map(|t| done as f32 / t as f32);
                self.update_notice(notice_id, None, Some(detail), None, Some(prog), None);
            }
            if let Some(res) = finished {
                match res {
                    Ok(p) => {
                        self.status = format!("Modelo {name} listo");
                        self.update_notice(
                            notice_id,
                            Some(format!("Modelo {name} descargado")),
                            Some(p.display().to_string()),
                            Some(NoticeKind::Ok),
                            Some(None),
                            Some(false),
                        );
                    }
                    Err(err) => {
                        if cancelled_flag || err.to_lowercase().contains("cancelad") {
                            self.status = format!("Descarga de {name} cancelada");
                            self.update_notice(
                                notice_id,
                                Some("Descarga cancelada".to_string()),
                                Some(name.clone()),
                                Some(NoticeKind::Warn),
                                Some(None),
                                Some(false),
                            );
                        } else {
                            self.status = format!("No se pudo descargar {name}: {err}");
                            self.update_notice(
                                notice_id,
                                Some(format!("Error descargando {name}")),
                                Some(err),
                                Some(NoticeKind::Error),
                                Some(None),
                                Some(false),
                            );
                        }
                    }
                }
                self.downloads.remove(i);
            } else {
                i += 1;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.test_rx.take() {
            match rx.try_recv() {
                Ok(Ok(name)) => {
                    self.status = format!("API key verificada ✓ ({name})");
                }
                Ok(Err(err)) => {
                    self.status = format!("La API key no funciona: {err}");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.test_rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        if let Some(rx) = self.video_rx.take() {
            match rx.try_recv() {
                Ok(VideoMsg::Frames(files, done)) => {
                    self.video_error = None;
                    let fps = self.video_preview_fps.max(0.1);
                    self.video_frames = files
                        .into_iter()
                        .enumerate()
                        .map(|(i, p)| (i as f64 / fps, p))
                        .collect();
                    self.video_extracting = !done;
                    self.status = if done {
                        format!("Video listo: {} cuadros", self.video_frames.len())
                    } else {
                        format!(
                            "Preparando vista previa del video… {} cuadros",
                            self.video_frames.len()
                        )
                    };
                    ctx.request_repaint();
                }
                Ok(VideoMsg::Error(err)) => {
                    self.video_error = Some(err.clone());
                    self.video_extracting = false;
                    self.status = format!("Vista previa de video: {err}");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.video_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.video_extracting = false;
                }
            }
        }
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
                            self.save_project_now();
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
                    if stage.starts_with("Descargando modelo") {
                        if let Some(id) = self.model_notice {
                            self.update_notice(
                                id,
                                None,
                                Some(download_notice_detail(&stage)),
                                None,
                                Some(Some(inline_download_fraction(p))),
                                Some(true),
                            );
                        }
                    } else if self.inline_model_download.is_some() && p >= 0.16 {
                        if let Some(id) = self.model_notice.take() {
                            self.update_notice(
                                id,
                                Some("Modelo descargado".to_string()),
                                None,
                                Some(NoticeKind::Ok),
                                Some(None),
                                Some(false),
                            );
                        }
                        self.inline_model_download = None;
                    }
                    if let Some(id) = self.worker_notice {
                        self.update_notice(
                            id,
                            None,
                            Some(stage.clone()),
                            None,
                            Some(Some(p)),
                            Some(true),
                        );
                    }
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
                    self.worker_cancel = None;
                    let was_downloading = self.inline_model_download.take().is_some();
                    match &*result {
                        Ok((srt, _)) => {
                            if let Some(id) = self.worker_notice.take() {
                                self.update_notice(
                                    id,
                                    Some("Alineación lista".to_string()),
                                    Some(format!("{} subtítulos", srt.cues.len())),
                                    Some(NoticeKind::Ok),
                                    Some(None),
                                    Some(false),
                                );
                            }
                        }
                        Err(err) => {
                            let cancelled = err == "Cancelado";
                            if let Some(id) = self.worker_notice.take() {
                                self.update_notice(
                                    id,
                                    Some(if cancelled {
                                        "Alineación cancelada".to_string()
                                    } else {
                                        "Error al alinear".to_string()
                                    }),
                                    if cancelled { None } else { Some(err.clone()) },
                                    Some(if cancelled { NoticeKind::Warn } else { NoticeKind::Error }),
                                    Some(None),
                                    Some(false),
                                );
                            }
                        }
                    }
                    match *result {
                        Ok((srt, stats)) => {
                            if let Some(id) = self.model_notice.take() {
                                self.update_notice(
                                    id,
                                    Some("Modelo descargado".to_string()),
                                    None,
                                    Some(NoticeKind::Ok),
                                    Some(None),
                                    Some(false),
                                );
                            }
                            self.warnings = srt.validate();
                            let matched = stats
                                .total_words
                                .saturating_sub(stats.missed_words);
                            let pct = if stats.total_words > 0 {
                                (matched as f32 / stats.total_words as f32 * 100.0).round() as i32
                            } else {
                                100
                            };
                            self.status = if pct < 60 {
                                format!(
                                    "Alineado con poca coincidencia ({pct}%): probá activar «Separar voz (Demucs)», un modelo Whisper más grande o el idioma del audio en Configuración › Whisper"
                                )
                            } else {
                                format!(
                                    "Alineado: {pct}% de coincidencia ({} palabras, {} interpoladas, {} cues)",
                                    stats.total_words,
                                    stats.missed_words,
                                    srt.cues.len()
                                )
                            };
                            self.srt = Some(srt);
                            self.stats = Some(stats);
                            self.save_project_now();
                        }
                        Err(err) => {
                            if let Some(id) = self.model_notice.take() {
                                self.update_notice(
                                    id,
                                    Some(if was_downloading {
                                        "Error descargando el modelo".to_string()
                                    } else {
                                        "Error al alinear".to_string()
                                    }),
                                    Some(err.clone()),
                                    Some(NoticeKind::Error),
                                    Some(None),
                                    Some(false),
                                );
                            }
                            self.status = format!("Error al alinear: {err}");
                        }
                    }
                }
                Msg::SrtReady(result) => {
                    done = true;
                    self.worker_cancel = None;
                    let was_downloading = self.inline_model_download.take().is_some();
                    match &*result {
                        Ok(srt) => {
                            if let Some(id) = self.worker_notice.take() {
                                self.update_notice(
                                    id,
                                    Some("Transcripción lista".to_string()),
                                    Some(format!("{} subtítulos", srt.cues.len())),
                                    Some(NoticeKind::Ok),
                                    Some(None),
                                    Some(false),
                                );
                            }
                        }
                        Err(err) => {
                            let cancelled = err == "Cancelado";
                            if let Some(id) = self.worker_notice.take() {
                                self.update_notice(
                                    id,
                                    Some(if cancelled {
                                        "Transcripción cancelada".to_string()
                                    } else {
                                        "Error en Whisper local".to_string()
                                    }),
                                    if cancelled { None } else { Some(err.clone()) },
                                    Some(if cancelled { NoticeKind::Warn } else { NoticeKind::Error }),
                                    Some(None),
                                    Some(false),
                                );
                            }
                        }
                    }
                    match *result {
                        Ok(srt) => {
                            if let Some(id) = self.model_notice.take() {
                                self.update_notice(
                                    id,
                                    Some("Modelo descargado".to_string()),
                                    None,
                                    Some(NoticeKind::Ok),
                                    Some(None),
                                    Some(false),
                                );
                            }
                            let cues = srt.cues.len();
                            if self.show_new_project {
                                let path = std::env::temp_dir()
                                    .join(format!("sincro-srt-{}.srt", std::process::id()));
                                match std::fs::write(&path, serialize_srt(&srt)) {
                                    Ok(()) => {
                                        self.new_srt = Some(path);
                                        if self.new_name.trim().is_empty()
                                            && let Some(m) = &self.new_media
                                        {
                                            self.new_name = m
                                                .file_stem()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("Proyecto")
                                                .to_string();
                                        }
                                        self.status = format!(
                                            "SRT generado con Whisper ({cues} cues). Revisalo y creá el proyecto."
                                        );
                                    }
                                    Err(err) => {
                                        self.status = format!("No se pudo guardar el SRT: {err}")
                                    }
                                }
                            } else {
                                self.warnings = srt.validate();
                                self.status =
                                    format!("SRT generado con Whisper local ({cues} cues)");
                                self.srt = Some(srt);
                                self.stats = None;
                                self.save_project_now();
                            }
                        }
                        Err(err) => {
                            if let Some(id) = self.model_notice.take() {
                                self.update_notice(
                                    id,
                                    Some(if was_downloading {
                                        "Error descargando el modelo".to_string()
                                    } else {
                                        "Error en Whisper local".to_string()
                                    }),
                                    Some(err.clone()),
                                    Some(NoticeKind::Error),
                                    Some(None),
                                    Some(false),
                                );
                            }
                            self.status = format!("Whisper local: {err}");
                        }
                    }
                }
            }
        }
        if done {
            self.progress = 0.0;
            self.stage.clear();
            self.inline_model_download = None;
            self.worker_cancel = None;
            if let Some(id) = self.worker_notice.take() {
                self.update_notice(
                    id,
                    Some("Proceso interrumpido".to_string()),
                    None,
                    Some(NoticeKind::Warn),
                    Some(None),
                    Some(false),
                );
            }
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
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.settings.transparent_window {
            if self.own_backdrop {
                if is_light() {
                    [0.972, 0.975, 0.984, 1.0]
                } else {
                    [7.0 / 255.0, 10.0 / 255.0, 20.0 / 255.0, 1.0]
                }
            } else {
                [0.0, 0.0, 0.0, 0.0]
            }
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        apply_theme(&ctx, &self.settings);
        if self.applied_transparent != self.settings.transparent_window {
            ctx.send_viewport_cmd(ViewportCommand::Transparent(
                self.settings.transparent_window,
            ));
            self.applied_transparent = self.settings.transparent_window;
        }
        if !self.win_blur_applied && self.settings.transparent_window {
            self.win_blur_applied = sincro::win_blur::apply();
            if !self.win_blur_applied {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
        self.poll_demucs(&ctx);
        self.poll_downloads(&ctx);
        self.poll_worker(&ctx);

        if self.settings.video_preview != self.preview_quality_applied {
            self.preview_quality_applied = self.settings.video_preview.clone();
            if let Some(v) = self.video.clone() {
                self.start_video_frames(v);
            }
        }

        // Load the video frame for the current playhead position.
        if !self.video_frames.is_empty() {
            let pos = self.playhead();
            let idx = ((pos * self.video_preview_fps.max(0.1)).floor() as usize)
                .min(self.video_frames.len() - 1);
            if self.video_texture.as_ref().map(|(i, _)| *i) != Some(idx) {
                let path = &self.video_frames[idx].1;
                if let Ok(img) = image::open(path) {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    let tex = ctx.load_texture(
                        format!("frame-{idx}"),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    self.video_texture = Some((idx, tex));
                }
            }
        }

        if self.is_playing() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        // Drag & drop files onto the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            if self.view == View::Projects || self.show_new_project {
                if !self.show_new_project {
                    self.reset_new_project();
                }
                self.classify_new_files(std::slice::from_ref(&path));
                self.view = View::Projects;
            } else {
                let is_srt = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("srt"))
                    .unwrap_or(false);
                if is_srt {
                    self.open_srt(path);
                } else {
                    self.open_media(path);
                }
            }
        }

        // Keyboard shortcuts (when not typing in a text field)
        if !ctx.text_edit_focused() {
            let key_events: Vec<(egui::Key, egui::Modifiers)> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => Some((*key, *modifiers)),
                        _ => None,
                    })
                    .collect()
            });
            for (key, mods) in key_events {
                let cmd = mods.command || mods.ctrl;
                if cmd {
                    match key {
                        egui::Key::K => {
                            if self.view == View::Projects {
                                self.focus_search = true;
                            }
                        }
                        egui::Key::Z if mods.shift => self.redo(),
                        egui::Key::Z => self.undo(),
                        egui::Key::Y => self.redo(),
                        egui::Key::S => {
                            self.save_project_now();
                            self.status = "Proyecto guardado".to_string();
                        }
                        egui::Key::C => {
                            if let Some(i) = self.selected {
                                self.clipboard_cue =
                                    self.srt.as_ref().and_then(|s| s.cues.get(i)).cloned();
                                if self.clipboard_cue.is_some() {
                                    self.status = "Subtítulo copiado".to_string();
                                }
                            }
                        }
                        egui::Key::V => {
                            if let (Some(tpl), Some(srt)) =
                                (self.clipboard_cue.clone(), self.srt.clone())
                            {
                                let at_ms = (self.playhead() * 1000.0).round() as i64;
                                let mut cues = srt.cues.clone();
                                match paste_cue(&mut cues, &tpl, at_ms) {
                                    Ok(()) => {
                                        self.undo.push(srt.cues);
                                        self.redo.clear();
                                        if let Some(s) = &mut self.srt {
                                            s.cues = cues;
                                            self.warnings = s.validate();
                                        }
                                        self.status = "Subtítulo pegado".to_string();
                                        self.save_project_now();
                                    }
                                    Err(err) => self.status = err,
                                }
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                match key {
                    egui::Key::Space => self.toggle_play(),
                    egui::Key::Delete => {
                        if self.selected.is_some() {
                            self.delete_selected();
                        }
                    }
                    egui::Key::S => {
                        if self.view == View::Editor {
                            self.split_at_playhead();
                        }
                    }
                    egui::Key::N => self.add_cue_here(),
                    egui::Key::ArrowUp => self.select_cue_step(-1),
                    egui::Key::ArrowDown => self.select_cue_step(1),
                    egui::Key::ArrowLeft => {
                        let p = self.playhead();
                        self.seek(p - 2.0);
                    }
                    egui::Key::ArrowRight => {
                        let p = self.playhead();
                        self.seek(p + 2.0);
                    }
                    egui::Key::Home => self.seek(0.0),
                    egui::Key::End => self.seek(self.duration),
                    egui::Key::F11 => {
                        let full = ctx
                            .input(|i| i.viewport().fullscreen.unwrap_or(false));
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
                    }
                    egui::Key::L => {
                        self.loop_enabled = !self.loop_enabled;
                        self.refresh_loop();
                    }
                    _ => {}
                }
            }
        }

        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        self.own_backdrop = self.settings.transparent_window && fullscreen;
        let transparent = self.settings.transparent_window && !fullscreen;

        // ---------------- Custom title bar ----------------
        egui::Panel::top("titlebar")
            .frame(
                egui::Frame::new()
                    .fill(surface(transparent))
                    .inner_margin(egui::Margin::symmetric(14, 6))
                    .stroke(Stroke::new(1.0, border())),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    draw_logo(ui, 22.0);
                    ui.add_space(4.0);
                    ui.label(RichText::new("Sincro").font(bold(15.5)).color(text()));
                    pill(ui, "v0.1", muted(), glass(transparent, 24, 29, 45, 210));
                    ui.add_space(6.0);
                    if let Some(proj) = &self.project {
                        pill(
                            ui,
                            &proj.name,
                            Color32::from_rgb(199, 210, 254),
                            Color32::from_rgba_unmultiplied(124, 108, 246, 44),
                        );
                    }
                    let avail = (ui.available_width() - 150.0).max(0.0);
                    let (_, drag) =
                        ui.allocate_exact_size(egui::vec2(avail, 24.0), Sense::click_and_drag());
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }

                    // Campana de notificaciones (a la izquierda de minimizar).
                    let active = self.notices.iter().find(|n| n.active).map(|n| {
                        match n.progress {
                            Some(p) => format!(
                                "{} {:.0}%",
                                n.title,
                                p * 100.0
                            ),
                            None => n.title.clone(),
                        }
                    });
                    let bell_tip = match &active {
                        Some(t) => format!("Notificaciones · {t}"),
                        None if !self.notices.is_empty() => {
                            format!("Notificaciones ({})", self.notices.len())
                        }
                        None => "Notificaciones".to_string(),
                    };
                    let bell = bell_button(ui, &self.notices, self.notices_open);
                    self.bell_rect = Some(bell.rect);
                    if bell.on_hover_text(bell_tip).clicked() {
                        self.notices_open = !self.notices_open;
                    }
                    ui.add_space(6.0);
                    if let Some(action) = window_controls(ui, maximized, transparent) {
                        match action {
                            WinControl::Minimize => {
                                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            }
                            WinControl::Maximize => {
                                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                            }
                            WinControl::Close => {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        }
                    }
                });
            });

        // ---------------- Bottom status ----------------
        let mut cancel_worker_clicked = false;
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 13, 17, 28, 222))
                    .inner_margin(egui::Margin::symmetric(14, 6))
                    .stroke(Stroke::new(1.0, border())),
            )
            .show(ui, |ui| {
                if self.running() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&self.stage).size(12.0).color(text()));
                        ui.add(
                            egui::ProgressBar::new(self.progress)
                                .desired_width(240.0)
                                .animate(true),
                        );
                        ui.label(
                            RichText::new(format!("{:.0}%", self.progress * 100.0))
                                .size(12.0)
                                .color(muted()),
                        );
                        if mini_button(ui, "Cancelar")
                            .on_hover_text("Cancelar este proceso")
                            .clicked()
                        {
                            cancel_worker_clicked = true;
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").size(8.0).color(if self.running() {
                        WARN
                    } else if self.srt.is_some() {
                        OK
                    } else {
                        dim()
                    }));
                    let status_text = match (&self.project, self.status.trim()) {
                        (Some(proj), "") => format!("Proyecto abierto: {}", proj.name),
                        (Some(proj), st) => format!("Proyecto abierto: {} · {st}", proj.name),
                        (None, st) => st.to_string(),
                    };
                    ui.label(RichText::new(status_text).size(12.0).color(muted()));
                    if let Some(audio) = &self.audio {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("♪ {}", audio.display()))
                                    .size(12.0)
                                    .color(dim()),
                            );
                        });
                    }
                });
            });
        if cancel_worker_clicked {
            self.cancel_worker();
        }

        // ---------------- Right inspector ----------------
        let auto_inspector = ctx.content_rect().width() >= 1180.0;
        let inspector_visible = self.inspector_toggle.unwrap_or(auto_inspector);
        let mut pick_srt = false;
        let mut pick_audio = false;
        let mut do_split = false;
        let mut do_merge = false;
        let mut do_delete = false;
        let mut do_up = false;
        let mut do_down = false;
        let mut do_add_here = false;
        let mut do_merge_prev = false;
        let mut do_copy = false;
        let mut do_paste = false;
        let mut apply_cue_times: Option<(usize, i64, i64)> = None;
        let mut open_shortcuts = false;
        if self.view == View::Editor && self.srt.is_some() && inspector_visible {
            // Mantener los campos de tiempo sincronizados con el cue elegido.
            if let Some(i) = self.selected {
                if let Some((cs, ce)) = self
                    .srt
                    .as_ref()
                    .and_then(|srt| srt.cues.get(i))
                    .map(|c| (c.start_ms, c.end_ms))
                {
                    if self.cue_time_idx != Some(i) || self.cue_time_base != (cs, ce) {
                        self.cue_time_idx = Some(i);
                        self.cue_time_base = (cs, ce);
                        self.cue_start_buf = ms_to_timestamp(cs);
                        self.cue_end_buf = ms_to_timestamp(ce);
                        self.cue_time_error = None;
                    }
                }
            } else {
                self.cue_time_idx = None;
            }
            egui::Panel::right("inspector")
                .resizable(false)
                .exact_size(288.0)
                .frame(
                    egui::Frame::new()
                        .fill(glass(transparent, 12, 16, 26, 222))
                        .stroke(Stroke::new(1.0, border()))
                        .inner_margin(egui::Margin::symmetric(14, 14)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                section_label(ui, "INSPECTOR");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if mini_button(ui, "Atajos")
                                            .on_hover_text("Ver todos los atajos de teclado")
                                            .clicked()
                                        {
                                            open_shortcuts = true;
                                        }
                                    },
                                );
                            });
                            ui.add_space(8.0);

                            let selected_cue = self.selected.and_then(|i| {
                                self.srt.as_ref().and_then(|srt| {
                                    srt.cues.get(i).map(|c| {
                                        (i, c.text.clone(), c.start_ms, c.end_ms, c.confidence)
                                    })
                                })
                            });

                            if let Some((sel_idx, cue_text, start_ms, end_ms, conf)) = selected_cue {
                                egui::Frame::new()
                                    .fill(glass(transparent, 22, 27, 46, 200))
                                    .stroke(Stroke::new(
                                        1.0,
                                        Color32::from_rgba_unmultiplied(147, 133, 255, 120),
                                    ))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(egui::Margin::symmetric(12, 11))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            pill(
                                                ui,
                                                &format!("#{:03}", sel_idx + 1),
                                                Color32::from_rgb(199, 210, 254),
                                                Color32::from_rgba_unmultiplied(124, 108, 246, 46),
                                            );
                                            if let Some(c) = conf {
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        let (col, bg) = if c < 0.5 {
                                                            (WARN, Color32::from_rgba_unmultiplied(251, 191, 36, 26))
                                                        } else {
                                                            (OK, Color32::from_rgba_unmultiplied(92, 242, 184, 26))
                                                        };
                                                        pill(ui, &format!("● {:.0} %", c * 100.0), col, bg);
                                                    },
                                                );
                                            }
                                        });
                                        ui.add_space(6.0);
                                        ui.label(RichText::new(&cue_text).font(bold(13.5)).color(text()));
                                        ui.add_space(8.0);
                                        let field_w = ((ui.available_width() - 8.0) / 2.0).max(70.0);
                                        let mut apply_now = false;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            ui.vertical(|ui| {
                                                ui.label(RichText::new("INICIO").size(9.0).color(dim()).strong());
                                                ui.add_space(3.0);
                                                let r = ui.add_sized(
                                                    [field_w, 26.0],
                                                    egui::TextEdit::singleline(&mut self.cue_start_buf)
                                                        .font(egui::FontSelection::from(FontId::monospace(11.0)))
                                                        .margin(egui::Margin::symmetric(7, 5))
                                                        .hint_text("00:00:00,000"),
                                                );
                                                if r.lost_focus() {
                                                    apply_now = true;
                                                }
                                            });
                                            ui.vertical(|ui| {
                                                ui.label(RichText::new("FIN").size(9.0).color(dim()).strong());
                                                ui.add_space(3.0);
                                                let r = ui.add_sized(
                                                    [field_w, 26.0],
                                                    egui::TextEdit::singleline(&mut self.cue_end_buf)
                                                        .font(egui::FontSelection::from(FontId::monospace(11.0)))
                                                        .margin(egui::Margin::symmetric(7, 5))
                                                        .hint_text("00:00:00,000"),
                                                );
                                                if r.lost_focus() {
                                                    apply_now = true;
                                                }
                                            });
                                        });
                                        if apply_now {
                                            match (
                                                parse_cue_time_ms(&self.cue_start_buf),
                                                parse_cue_time_ms(&self.cue_end_buf),
                                            ) {
                                                (Some(s), Some(e)) if e <= s => {
                                                    self.cue_time_error = Some(
                                                        "El fin debe ser mayor que el inicio".to_string(),
                                                    );
                                                }
                                                (Some(s), Some(e))
                                                    if e - s < 100 =>
                                                {
                                                    self.cue_time_error = Some(
                                                        "Duración mínima: 100 ms".to_string(),
                                                    );
                                                }
                                                (Some(s), Some(e)) => {
                                                    if let Some(err) =
                                                        self.cue_overlap_error(sel_idx, s, e)
                                                    {
                                                        self.cue_time_error = Some(err);
                                                    } else {
                                                        self.cue_time_error = None;
                                                        self.cue_time_base = (s, e);
                                                        self.cue_start_buf = ms_to_timestamp(s);
                                                        self.cue_end_buf = ms_to_timestamp(e);
                                                        apply_cue_times = Some((sel_idx, s, e));
                                                    }
                                                }
                                                _ => {
                                                    self.cue_time_error = Some(
                                                        "Formato: HH:MM:SS,mmm (ej. 00:00:46,180)"
                                                            .to_string(),
                                                    );
                                                }
                                            }
                                        }
                                        if let Some(err) = &self.cue_time_error {
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(err).size(10.0).color(BAD));
                                        }
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "Duración {} ms · {} palabras · Enter para aplicar",
                                                end_ms - start_ms,
                                                cue_text.split_whitespace().count()
                                            ))
                                            .size(9.5)
                                            .color(dim()),
                                        );
                                    });
                                ui.add_space(10.0);

                                section_label(ui, "TIEMPOS");
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                    ui.add_enabled_ui(self.audio.is_some(), |ui| {
                                        if inspector_btn(
                                            ui,
                                            "Partir aquí",
                                            "Partir el subtítulo en el cabezal (S)",
                                            false,
                                        ) {
                                            do_split = true;
                                        }
                                    });
                                    if inspector_btn(
                                        ui,
                                        "Fusionar ↓",
                                        "Unir el texto con el subtítulo siguiente",
                                        false,
                                    ) {
                                        do_merge = true;
                                    }
                                    if inspector_btn(
                                        ui,
                                        "Borrar",
                                        "Eliminar este subtítulo (Supr)",
                                        true,
                                    ) {
                                        do_delete = true;
                                    }
                                });
                                ui.add_space(8.0);
                                section_label(ui, "ORDEN");
                                ui.add_space(5.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                    if inspector_btn(ui, "↑ Subir", "Mover antes en la lista", false) {
                                        do_up = true;
                                    }
                                    if inspector_btn(ui, "↓ Bajar", "Mover después en la lista", false) {
                                        do_down = true;
                                    }
                                });
                                ui.add_space(8.0);
                                section_label(ui, "CREAR Y PORTAPAPELES");
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                    if inspector_btn(
                                        ui,
                                        "＋ Nuevo",
                                        "Agregar subtítulo en el cabezal (N)",
                                        false,
                                    ) {
                                        do_add_here = true;
                                    }
                                    if inspector_btn(
                                        ui,
                                        "Fusionar ↑",
                                        "Unir con el subtítulo anterior",
                                        false,
                                    ) {
                                        do_merge_prev = true;
                                    }
                                    if inspector_btn(
                                        ui,
                                        "Copiar",
                                        "Copiar el subtítulo (Ctrl+C)",
                                        false,
                                    ) {
                                        do_copy = true;
                                    }
                                    ui.add_enabled_ui(self.clipboard_cue.is_some(), |ui| {
                                        if inspector_btn(
                                            ui,
                                            "Pegar",
                                            "Pegar en el cabezal (Ctrl+V)",
                                            false,
                                        ) {
                                            do_paste = true;
                                        }
                                    });
                                });
                            } else {
                                egui::Frame::new()
                                    .fill(surface(transparent))
                                    .stroke(Stroke::new(1.0, border()))
                                    .corner_radius(CornerRadius::same(11))
                                    .inner_margin(egui::Margin::symmetric(12, 12))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("Ningún subtítulo seleccionado")
                                                .size(11.5)
                                                .color(text()),
                                        );
                                        ui.add_space(3.0);
                                        ui.label(
                                            RichText::new("Hacé clic en uno de la lista o en la línea de tiempo.")
                                                .size(10.5)
                                                .color(dim()),
                                        );
                                    });
                            }

                            ui.add_space(14.0);
                            settings_divider(ui);
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                section_label(ui, "RESUMEN DE ALINEACIÓN");
                                if let Some(stats) = &self.stats {
                                    let matched = stats.total_words.saturating_sub(stats.missed_words);
                                    let pct = if stats.total_words > 0 {
                                        (matched as f32 / stats.total_words as f32 * 100.0).round() as i32
                                    } else {
                                        100
                                    };
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let col = if pct >= 80 { OK } else if pct >= 60 { WARN } else { BAD };
                                            pill(
                                                ui,
                                                &format!("{pct}% coincidencia"),
                                                col,
                                                Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 26),
                                            );
                                        },
                                    );
                                }
                            });
                            ui.add_space(6.0);
                            if let Some(stats) = &self.stats {
                                let box_w = ((ui.available_width() - 6.0) / 2.0).max(90.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    stat_box_w(ui, transparent, &stats.total_words.to_string(), "palabras", text(), box_w);
                                    stat_box_w(ui, transparent, &stats.matched_words.to_string(), "emparejadas", OK, box_w);
                                });
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    stat_box_w(ui, transparent, &stats.missed_words.to_string(), "interpoladas", WARN, box_w);
                                    stat_box_w(ui, transparent, &self.warnings.len().to_string(), "advertencias", BAD, box_w);
                                });
                                let matched = stats.total_words.saturating_sub(stats.missed_words);
                                let pct = if stats.total_words > 0 {
                                    matched as f32 / stats.total_words as f32
                                } else {
                                    1.0
                                };
                                if pct < 0.60 {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Poca coincidencia: probá activar «Separar voz (Demucs)», un modelo Whisper más grande o elegir el idioma del audio en Configuración › Whisper.")
                                            .size(10.0)
                                            .color(WARN),
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new("Alineá con Whisper para ver la coincidencia y las advertencias.")
                                        .size(10.5)
                                        .color(dim()),
                                );
                            }

                            ui.add_space(14.0);
                            settings_divider(ui);
                            ui.add_space(10.0);
                            section_label(ui, "ARCHIVOS DEL PROYECTO");
                            ui.add_space(6.0);
                    // SRT
                    {
                        let name = self
                            .srt_source
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("(sin archivo)")
                            .to_string();
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            file_badge(ui, "SRT", accent());
                            let label_w = (ui.available_width() - 84.0).max(50.0);
                            ui.add_sized(
                                [label_w, 18.0],
                                egui::Label::new(RichText::new(name).size(10.5).color(text()))
                                    .truncate(),
                            );
                            if mini_button(ui, "Cambiar…")
                                .on_hover_text("Elegir otro archivo .srt (se conserva el audio)")
                                .clicked()
                            {
                                pick_srt = true;
                            }
                        });
                    }
                    ui.add_space(6.0);
                    // Audio (o video usado por su audio)
                    {
                        let label = self
                            .audio
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "Sin audio".to_string());
                        let has = self.audio.is_some();
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            file_badge(ui, "AUD", OK);
                            let label_w = (ui.available_width() - 84.0).max(50.0);
                            ui.add_sized(
                                [label_w, 18.0],
                                egui::Label::new(
                                    RichText::new(label)
                                        .size(10.5)
                                        .color(if has { text() } else { dim() }),
                                )
                                .truncate(),
                            );
                            if mini_button(ui, if has { "Cambiar…" } else { "Elegir…" })
                                .on_hover_text("Audio para reproducir, línea de tiempo, alinear y transcribir. Si elegís un video, se usa su audio.")
                                .clicked()
                            {
                                pick_audio = true;
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Si elegís un video se usa su audio para editar los subtítulos (Sincro ya no muestra vista previa de video). Se guarda solo.")
                            .size(10.0)
                            .color(dim()),
                    );
                        });
                });
        }
        if let Some((idx, s_ms, e_ms)) = apply_cue_times {
            if let Some(srt) = &self.srt {
                self.undo.push(srt.cues.clone());
                self.redo.clear();
            }
            let mut validated = None;
            if let Some(srt) = &mut self.srt {
                if let Some(cue) = srt.cues.get_mut(idx) {
                    cue.start_ms = s_ms;
                    cue.end_ms = e_ms;
                }
                validated = Some(srt.validate());
            }
            if let Some(w) = validated {
                self.warnings = w;
            }
            self.cue_time_idx = Some(idx);
            self.cue_time_base = (s_ms, e_ms);
            self.cue_start_buf = ms_to_timestamp(s_ms);
            self.cue_end_buf = ms_to_timestamp(e_ms);
            self.cue_time_error = None;
            self.refresh_loop();
            self.save_project_now();
            self.selected = Some(idx);
            self.list_scroll = Some(idx);
            self.status = "Tiempos actualizados".to_string();
        }
        if open_shortcuts {
            self.view = View::Settings;
            self.settings_section = 5;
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
        if do_add_here {
            self.add_cue_here();
        }
        if do_merge_prev {
            self.merge_prev_selected();
        }
        if do_copy {
            self.copy_selected();
        }
        if do_paste {
            self.paste_clipboard();
        }
        if pick_srt
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Elegir subtítulos (.srt)")
                .add_filter("Subtítulos SRT", &["srt"])
                .pick_file()
        {
            self.open_srt(path);
        }
        if pick_audio
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Elegir audio o video")
                .add_filter(
                    "Audio o video",
                    &["wav", "mp3", "flac", "ogg", "m4a", "mp4", "mkv", "webm", "mov", "avi"],
                )
                .pick_file()
        {
            self.open_media(path);
        }

        if self.view == View::Projects {
            self.projects_filters_panel(ui, transparent);
        }

        // ---------------- Central panel ----------------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 7, 10, 20, 255))
                    .inner_margin(egui::Margin::symmetric(22, 16)),
            )
            .show(ui, |ui| {
                if self.settings.theme != "light" {
                    let screen = ui.max_rect();
                    let p = ui.painter().clone();
                    let a = accent();
                    let op = if transparent {
                        P_OPACITY.load(Ordering::Relaxed) as f32 / 100.0
                    } else {
                        1.0
                    };
                    radial_glow(
                        &p,
                        egui::pos2(screen.right() - 140.0, screen.top() - 40.0),
                        540.0,
                        Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), (44.0 * op) as u8),
                    );
                    radial_glow(
                        &p,
                        egui::pos2(screen.left() + 60.0, screen.bottom() + 60.0),
                        420.0,
                        Color32::from_rgba_unmultiplied(92, 242, 184, (22.0 * op) as u8),
                    );
                }
                match self.view {
                    View::Projects => {
                        self.projects_page(ui, transparent);
                        return;
                    }
                    View::Settings => {
                        self.settings_page(ui, transparent);
                        return;
                    }
                    View::Editor => {}
                }
                if self.srt.is_none() {
                    let mut open_sel: Option<Project> = None;
                    let mut open_manager = false;
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(34.0);
                            draw_logo(ui, 58.0);
                            ui.add_space(12.0);
                            pill(
                                ui,
                                "ESCRITORIO NATIVO · SIN NAVEGADOR",
                                Color32::from_rgb(199, 210, 254),
                                Color32::from_rgba_unmultiplied(124, 108, 246, 40),
                            );
                            ui.add_space(6.0);
                            ui.label(RichText::new("Sincro").font(bold(42.0)).color(text()));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Alineá tus subtítulos con el audio o video. Nativo, rápido, sin navegador.")
                                    .size(14.0)
                                    .color(muted()),
                            );
                            ui.add_space(20.0);
                            ui.horizontal(|ui| {
                                ui.add_space((ui.available_width() - 380.0).max(0.0) / 2.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("  Abrir .SRT  ").size(15.0).strong(),
                                        )
                                        .fill(accent()),
                                    )
                                    .clicked()
                                    && let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Subtítulos SRT", &["srt"])
                                        .pick_file()
                                {
                                    self.open_srt(path);
                                }
                                if ui
                                    .button(RichText::new("Abrir audio / video…").size(13.0))
                                    .clicked()
                                    && let Some(path) = rfd::FileDialog::new()
                                        .add_filter(
                                            "Audio o video",
                                            &["wav", "mp3", "flac", "ogg", "m4a", "mp4", "mkv", "webm", "mov", "avi"],
                                        )
                                        .pick_file()
                                {
                                    self.open_media(path);
                                }
                            });
                            ui.label(
                                RichText::new("También podés arrastrar archivos a la ventana")
                                    .size(11.0)
                                    .color(dim()),
                            );
                            if self.audio.is_some() {
                                ui.add_space(16.0);
                                let name = self
                                    .audio
                                    .as_ref()
                                    .and_then(|a| a.file_name())
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("");
                                ui.label(
                                    RichText::new(format!("Audio cargado: {name}"))
                                        .size(11.5)
                                        .color(muted()),
                                );
                                ui.add_space(6.0);
                                ui.add_enabled_ui(self.rx.is_none(), |ui| {
                                    if primary_button(ui, "Generar SRT con Whisper").clicked()
                                        && let Some(a) = self.audio.clone()
                                    {
                                        self.start_local_srt(a, None, false);
                                    }
                                });
                                if self.rx.is_some() {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(&self.stage).size(11.0).color(muted()));
                                }
                            }
                            if !self.projects.is_empty() {
                                ui.add_space(24.0);
                                ui.label(RichText::new("PROYECTOS").size(10.0).color(dim()).strong());
                                ui.add_space(6.0);
                                for proj in self.projects.clone().into_iter().take(6) {
                                    let label = format!(
                                        "{}    ·    {}",
                                        proj.name,
                                        format_modified(proj.modified)
                                    );
                                    if ui
                                        .add(egui::Button::new(RichText::new(label).size(12.0)))
                                        .clicked()
                                    {
                                        open_sel = Some(proj);
                                    }
                                }
                                if ui.button("Gestionar proyectos…").clicked() {
                                    open_manager = true;
                                }
                            }
                        });
                    });
                    if let Some(p) = open_sel {
                        self.open_project(p);
                    }
                    if open_manager {
                        self.view = View::Projects;
                    }
                    return;
                }

                // ---- topbar del editor ----
                let cloud_align_ready = self.settings.whisper_align_groq
                    && !self.settings.groq_api_key.trim().is_empty();
                ui.horizontal(|ui| {
                    if ghost_button(ui, "← Proyectos")
                        .on_hover_text("Volver a la lista de proyectos (se guarda solo)")
                        .clicked()
                    {
                        self.view = View::Projects;
                    }
                    ui.label(RichText::new("Editor").font(bold(15.5)).color(text()));
                    let badge = if self.stats.is_some() { "ALINEADO" } else { "SRT CARGADO" };
                    let (bfg, bbg) = if self.stats.is_some() {
                        (OK, Color32::from_rgba_unmultiplied(92, 242, 184, 28))
                    } else {
                        (
                            Color32::from_rgb(199, 210, 254),
                            Color32::from_rgba_unmultiplied(124, 108, 246, 44),
                        )
                    };
                    pill(ui, badge, bfg, bbg);
                    let wide_bar = ui.available_width() > 470.0;
                    let align_ready =
                        self.srt.is_some() && self.audio.is_some() && !self.running();
                    let export_base = self
                        .srt_source
                        .as_ref()
                        .and_then(|p| p.file_stem())
                        .and_then(|n| n.to_str())
                        .unwrap_or("subtitulos")
                        .to_string();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if panel_toggle_button(ui, inspector_visible)
                            .on_hover_text(if inspector_visible {
                                "Ocultar el panel de propiedades"
                            } else {
                                "Mostrar el panel de propiedades"
                            })
                            .clicked()
                        {
                            self.inspector_toggle = Some(!inspector_visible);
                        }
                        if ui.button("⚙").on_hover_text("Configuración").clicked() {
                            self.view = View::Settings;
                        }
                        if wide_bar {
                            if ui
                                .button("Generar IA…")
                                .on_hover_text("Generar un SRT con Gemini a partir de la letra")
                                .clicked()
                            {
                                self.show_gemini = true;
                            }
                            ui.add_enabled_ui(self.srt.is_some(), |ui| {
                                ui.menu_button("Exportar…", |ui| {
                                    if ui.button("SRT (.srt)").clicked() {
                                        ui.close();
                                        let base = export_base.clone();
                                        if let Some(path) = self.pick_export_path(&base, "srt") {
                                            self.export_to(path, false);
                                        }
                                    }
                                    if ui.button("WebVTT (.vtt)").clicked() {
                                        ui.close();
                                        let base = export_base.clone();
                                        if let Some(path) = self.pick_export_path(&base, "vtt") {
                                            self.export_to(path, true);
                                        }
                                    }
                                });
                            });
                            ui.add_enabled_ui(align_ready, |ui| {
                                if primary_button(
                                    ui,
                                    if cloud_align_ready {
                                        "Alinear con Groq"
                                    } else {
                                        "Alinear con Whisper"
                                    },
                                )
                                    .on_hover_text(if cloud_align_ready {
                                        "Sube el audio a Groq Whisper y sincroniza tu SRT con sus tiempos (nube, sin CPU)"
                                    } else {
                                        "Transcribe el audio con Whisper y reajusta los tiempos del SRT"
                                    })
                                    .clicked()
                                {
                                    self.start_alignment();
                                }
                            });
                            ui.menu_button("Abrir", |ui| {
                                if ui.button("Cambiar subtítulos (.srt)…").clicked() {
                                    ui.close();
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Subtítulos SRT", &["srt"])
                                        .pick_file()
                                    {
                                        self.open_srt(path);
                                    }
                                }
                                if ui.button("Elegir audio o video…").clicked() {
                                    ui.close();
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter(
                                            "Audio o video",
                                            &[
                                                "wav", "mp3", "flac", "ogg", "m4a", "mp4", "mkv",
                                                "webm", "mov", "avi",
                                            ],
                                        )
                                        .pick_file()
                                    {
                                        self.open_media(path);
                                    }
                                }
                            });
                        } else {
                            ui.add_enabled_ui(align_ready, |ui| {
                                if primary_button(
                                    ui,
                                    if cloud_align_ready { "Alinear Groq" } else { "Alinear" },
                                )
                                    .on_hover_text(if cloud_align_ready {
                                        "Alinear con Groq (nube)"
                                    } else {
                                        "Alinear con Whisper"
                                    })
                                    .clicked()
                                {
                                    self.start_alignment();
                                }
                            });
                            ui.menu_button("⋯", |ui| {
                                if ui.button("Cambiar subtítulos (.srt)…").clicked() {
                                    ui.close();
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Subtítulos SRT", &["srt"])
                                        .pick_file()
                                    {
                                        self.open_srt(path);
                                    }
                                }
                                if ui.button("Elegir audio o video…").clicked() {
                                    ui.close();
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter(
                                            "Audio o video",
                                            &[
                                                "wav", "mp3", "flac", "ogg", "m4a", "mp4", "mkv",
                                                "webm", "mov", "avi",
                                            ],
                                        )
                                        .pick_file()
                                    {
                                        self.open_media(path);
                                    }
                                }
                                if ui.button("Exportar SRT…").clicked() {
                                    ui.close();
                                    let base = export_base.clone();
                                    if let Some(path) = self.pick_export_path(&base, "srt") {
                                        self.export_to(path, false);
                                    }
                                }
                                if ui.button("Exportar WebVTT…").clicked() {
                                    ui.close();
                                    let base = export_base.clone();
                                    if let Some(path) = self.pick_export_path(&base, "vtt") {
                                        self.export_to(path, true);
                                    }
                                }
                                if ui.button("Generar SRT con IA…").clicked() {
                                    ui.close();
                                    self.show_gemini = true;
                                }
                            });
                        }
                    });
                });
                ui.add_space(6.0);

                let pos = self.playhead();
                if self.is_playing()
                    && self.drag.is_none()
                    && !ctx.text_edit_focused()
                    && self.selected != self.cue_index_at(pos)
                {
                    if let Some(idx) = self.cue_index_at(pos) {
                        self.selected = Some(idx);
                        self.refresh_loop();
                        self.list_scroll = Some(idx);
                    }
                }
                let active_text = {
                    let p = pos * 1000.0;
                    self.srt.as_ref().and_then(|s| {
                        s.cues
                            .iter()
                            .find(|c| p >= c.start_ms as f64 && p <= c.end_ms as f64)
                            .map(|c| c.text.clone())
                    })
                };
                if self.is_playing() && self.zoom > 1.01 && self.duration > 0.0 {
                    let (v0, v1) = self.wave_view();
                    let span = v1 - v0;
                    if pos > v1 - span * 0.03 || pos < v0 {
                        self.tl_start = (pos - span * 0.18)
                            .clamp(0.0, (self.duration - span).max(0.0));
                    }
                }
                let view = self.wave_view();
                let cue_views: Vec<CueView> = self
                    .srt
                    .as_ref()
                    .map(|srt| {
                        srt.cues
                            .iter()
                            .enumerate()
                            .map(|(i, cue)| CueView {
                                idx: i,
                                start: cue.start_ms,
                                end: cue.end_ms,
                                confidence: cue.confidence,
                                text: cue.text.clone(),
                                selected: self.selected == Some(i),
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                let full_h = ui.available_height();
                let row_h = (full_h - 24.0 - 276.0).clamp(190.0, 566.0);

                let mut cue_cmd: Option<u8> = None;
                ui.horizontal_top(|ui| {
                    // ---- centro: reproductor | subtítulos  y  línea de tiempo abajo ----
                    let center_w = ui.available_width();
                    let col_gap = 12.0;
                    let col1_w = ((center_w - col_gap) * 0.47).max(220.0);
                    let col2_w = (center_w - col_gap - col1_w).max(220.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(center_w, full_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(center_w);
                            ui.horizontal_top(|ui| {
                                // ---- reproductor ----
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col1_w, row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(col1_w);
                                        card_frame(transparent).show(ui, |ui| {
                                            ui.set_min_width(col1_w - 26.0);
                                            ui.set_max_width(col1_w - 26.0);
                                            ui.set_min_height((row_h - 24.0).max(200.0));
                                            let preview_w = ui.available_width();
                                            let compact_player = col1_w - 26.0 < 620.0;
                                            let max_preview_h = (row_h
                                                - if compact_player { 190.0 } else { 152.0 })
                                            .max(110.0);
                                            let screen_h = max_preview_h;
                                            let (rect, preview_resp) = ui.allocate_exact_size(
                                                egui::vec2(preview_w, screen_h),
                                                Sense::click(),
                                            );
                                            let has_media = self.audio.is_some();
                                            let can_play = self.player.is_some();
                                            if preview_resp.hovered() && can_play {
                                                ui.ctx()
                                                    .set_cursor_icon(egui::CursorIcon::PointingHand);
                                            }
                                            if preview_resp.clicked() && can_play {
                                                self.toggle_play();
                                            }
                                            if preview_resp.double_clicked() {
                                                let full = ui.ctx().input(|i| {
                                                    i.viewport().fullscreen.unwrap_or(false)
                                                });
                                                ui.ctx().send_viewport_cmd(
                                                    ViewportCommand::Fullscreen(!full),
                                                );
                                            }
                                            let painter = ui.painter_at(rect);
                                            let playing = self.is_playing();
                                            painter.rect_filled(
                                                rect,
                                                CornerRadius::same(12),
                                                Color32::from_rgb(15, 21, 38),
                                            );
                                            painter.rect_stroke(
                                                rect,
                                                CornerRadius::same(12),
                                                Stroke::new(1.0, border()),
                                                egui::StrokeKind::Inside,
                                            );
                                            let mut media_open_clicked = false;
                                            if let Some((_, tex)) = &self.video_texture {
                                                let res = tex.resolution();
                                                let aspect =
                                                    res[0] as f32 / res[1].max(1) as f32;
                                                let mut h = rect.height() - 8.0;
                                                let mut w = h * aspect;
                                                if w > rect.width() - 8.0 {
                                                    w = rect.width() - 8.0;
                                                    h = w / aspect.max(0.01);
                                                }
                                                let img = egui::Rect::from_center_size(
                                                    rect.center(),
                                                    egui::vec2(w, h),
                                                );
                                                painter.image(
                                                    tex.id(),
                                                    img,
                                                    egui::Rect::from_min_max(
                                                        egui::pos2(0.0, 0.0),
                                                        egui::pos2(1.0, 1.0),
                                                    ),
                                                    Color32::WHITE,
                                                );
                                            } else if let Some(err) = &self.video_error {
                                                painter.text(
                                                    rect.center(),
                                                    Align2::CENTER_CENTER,
                                                    format!("Video no disponible: {err}"),
                                                    FontId::proportional(11.5),
                                                    WARN,
                                                );
                                            } else if self.video.is_some() {
                                                painter.text(
                                                    rect.center(),
                                                    Align2::CENTER_CENTER,
                                                    "Extrayendo cuadros del video…",
                                                    FontId::proportional(12.0),
                                                    dim(),
                                                );
                                            } else if self.audio.is_some() {
                                                // Vista «now playing» para proyectos sólo de audio.
                                                let mid = rect.center().y - 4.0;
                                                let max_half =
                                                    (rect.height() * 0.27).clamp(28.0, 84.0);
                                                if !self.peaks.is_empty() && self.duration > 0.0 {
                                                    let plot_l = rect.left() + 20.0;
                                                    let plot_w =
                                                        (rect.width() - 40.0).max(1.0);
                                                    let pitch = 5.0_f32;
                                                    let cols = (plot_w / pitch).floor().max(1.0)
                                                        as usize;
                                                    let frac = (pos
                                                        / self.duration.max(0.001))
                                                    .clamp(0.0, 1.0);
                                                    for c in 0..cols {
                                                        let t = (c as f32 + 0.5) / cols as f32;
                                                        let idx = ((t
                                                            * self.peaks.len() as f32)
                                                            as usize)
                                                        .min(self.peaks.len().saturating_sub(1));
                                                        let amp =
                                                            self.peaks[idx].clamp(0.0, 1.0);
                                                        let half =
                                                            (amp * max_half).max(2.0);
                                                        let x = plot_l + c as f32 * pitch;
                                                        let col = if t <= frac as f32 {
                                                            WAVE_PLAYED
                                                        } else {
                                                            Color32::from_rgba_unmultiplied(
                                                                120, 130, 160, 90,
                                                            )
                                                        };
                                                        let r = egui::Rect::from_min_max(
                                                            egui::pos2(x, mid - half),
                                                            egui::pos2(x + 3.0, mid + half),
                                                        );
                                                        painter.rect_filled(
                                                            r,
                                                            CornerRadius::same(2),
                                                            col,
                                                        );
                                                    }
                                                    let px = plot_l + plot_w * frac as f32;
                                                    painter.line_segment(
                                                        [
                                                            egui::pos2(
                                                                px,
                                                                mid - max_half - 8.0,
                                                            ),
                                                            egui::pos2(
                                                                px,
                                                                mid + max_half + 8.0,
                                                            ),
                                                        ],
                                                        Stroke::new(1.5, PLAYHEAD),
                                                    );
                                                }
                                            } else {
                                                let cy = rect.center().y - 30.0;
                                                painter.text(
                                                    egui::pos2(rect.center().x, cy),
                                                    Align2::CENTER_CENTER,
                                                    "Sin audio",
                                                    bold(14.0),
                                                    text(),
                                                );
                                                painter.text(
                                                    egui::pos2(rect.center().x, cy + 20.0),
                                                    Align2::CENTER_CENTER,
                                                    "Abrí un archivo para reproducir y ver la onda",
                                                    FontId::proportional(11.0),
                                                    muted(),
                                                );
                                            }

                                            if has_media {
                                                let label = format!(
                                                    "AUDIO · {}",
                                                    self.audio
                                                        .as_ref()
                                                        .and_then(|a| a.file_name())
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("")
                                                );
                                                let clip = painter.with_clip_rect(rect.shrink(8.0));
                                                let fitted = fit_text(
                                                    &clip,
                                                    &label,
                                                    FontId::proportional(9.5),
                                                    (rect.width() - 130.0).max(80.0),
                                                );
                                                painter.text(
                                                    egui::pos2(
                                                        rect.left() + 12.0,
                                                        rect.top() + 12.0,
                                                    ),
                                                    Align2::LEFT_TOP,
                                                    fitted,
                                                    FontId::proportional(9.5),
                                                    Color32::from_rgba_unmultiplied(
                                                        238, 241, 248, 175,
                                                    ),
                                                );
                                                painter.text(
                                                    egui::pos2(
                                                        rect.right() - 12.0,
                                                        rect.top() + 12.0,
                                                    ),
                                                    Align2::RIGHT_TOP,
                                                    ms_to_timestamp((pos * 1000.0) as i64),
                                                    FontId::monospace(10.0),
                                                    Color32::from_rgb(254, 205, 211),
                                                );
                                            }

                                            if let Some(text) = &active_text {
                                                let font_size =
                                                    (rect.width() * 0.034).clamp(12.0, 26.0);
                                                let wrap_w = (rect.width() * 0.84).max(80.0);
                                                let galley = painter.layout(
                                                    text.clone(),
                                                    bold(font_size),
                                                    Color32::WHITE,
                                                    wrap_w,
                                                );
                                                let gw = galley.size().x;
                                                let gh = galley.size().y;
                                                let bar_w = (gw + 28.0)
                                                    .min((rect.width() - 16.0).max(40.0));
                                                let bar_h = gh + 16.0;
                                                let bottom_margin =
                                                    (rect.height() * 0.05).clamp(8.0, 18.0);
                                                let bar = egui::Rect::from_center_size(
                                                    egui::pos2(
                                                        rect.center().x,
                                                        rect.bottom() - bottom_margin - bar_h / 2.0,
                                                    ),
                                                    egui::vec2(bar_w, bar_h),
                                                );
                                                painter.rect_filled(
                                                    bar,
                                                    CornerRadius::same(9),
                                                    Color32::from_black_alpha(190),
                                                );
                                                painter.galley(
                                                    egui::pos2(
                                                        bar.center().x - gw / 2.0,
                                                        bar.center().y - gh / 2.0,
                                                    ),
                                                    galley,
                                                    Color32::WHITE,
                                                );
                                            }

                                            if has_media
                                                && can_play
                                                && (self.video.is_none()
                                                    || self.video_texture.is_some())
                                                && (!playing || preview_resp.hovered())
                                            {
                                                let c = rect.center()
                                                    + egui::vec2(
                                                        0.0,
                                                        if active_text.is_some()
                                                            && self.video.is_none()
                                                        {
                                                            -6.0
                                                        } else {
                                                            0.0
                                                        },
                                                    );
                                                painter.circle_filled(
                                                    c,
                                                    26.0,
                                                    Color32::from_black_alpha(
                                                        if preview_resp.hovered() {
                                                            150
                                                        } else {
                                                            110
                                                        },
                                                    ),
                                                );
                                                painter.circle_stroke(
                                                    c,
                                                    26.0,
                                                    Stroke::new(
                                                        1.2,
                                                        Color32::from_white_alpha(110),
                                                    ),
                                                );
                                                paint_play_icon(
                                                    &painter,
                                                    c + egui::vec2(
                                                        if playing { 0.0 } else { 1.2 },
                                                        0.0,
                                                    ),
                                                    playing,
                                                    Color32::WHITE,
                                                    1.05,
                                                );
                                            }

                                            if self.audio.is_none() {
                                                let btn_rect = egui::Rect::from_center_size(
                                                    egui::pos2(
                                                        rect.center().x,
                                                        rect.center().y + 62.0,
                                                    ),
                                                    egui::vec2(172.0, 30.0),
                                                );
                                                let btn = egui::Button::new(
                                                    RichText::new("Abrir audio o video")
                                                        .size(11.5)
                                                        .color(text()),
                                                )
                                                .fill(Color32::TRANSPARENT)
                                                .stroke(Stroke::new(1.0, border()))
                                                .corner_radius(CornerRadius::same(15));
                                                if ui.put(btn_rect, btn).clicked() {
                                                    media_open_clicked = true;
                                                }
                                            }
                                            if media_open_clicked
                                                && let Some(path) = rfd::FileDialog::new()
                                                    .add_filter(
                                                        "Audio o video",
                                                        &[
                                                            "wav", "mp3", "flac", "ogg",
                                                            "m4a", "mp4", "mkv", "webm",
                                                            "mov", "avi",
                                                        ],
                                                    )
                                                    .pick_file()
                                            {
                                                self.open_media(path);
                                            }

                                            ui.add_space(8.0);
                                            // ---- barra de progreso con marcas de cues ----
                                            let dur = self.duration.max(0.001);
                                            let frac = (pos / dur).clamp(0.0, 1.0) as f32;
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 10.0;
                                                ui.label(
                                                    RichText::new(ms_to_timestamp((pos * 1000.0) as i64))
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(text()),
                                                );
                                                let bar_w = (ui.available_width() - 92.0).max(80.0);
                                                let (track_rect, track_resp) = ui.allocate_exact_size(
                                                    egui::vec2(bar_w, 22.0),
                                                    Sense::click_and_drag(),
                                                );
                                                let hovered = track_resp.hovered() || track_resp.dragged();
                                                if hovered {
                                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                                }
                                                let tp = ui.painter_at(track_rect);
                                                let rail = egui::Rect::from_min_max(
                                                    egui::pos2(track_rect.left(), track_rect.center().y - 3.0),
                                                    egui::pos2(track_rect.right(), track_rect.center().y + 3.0),
                                                );
                                                tp.rect_filled(rail, CornerRadius::same(3), Color32::from_rgb(26, 33, 51));
                                                let fill = egui::Rect::from_min_max(
                                                    rail.left_top(),
                                                    egui::pos2(rail.left() + rail.width() * frac, rail.bottom()),
                                                );
                                                if frac > 0.0 {
                                                    tp.rect_filled(fill, CornerRadius::same(3), WAVE_PLAYED);
                                                }
                                                if self.duration > 0.0 {
                                                    for cv in &cue_views {
                                                        let fx = (cv.start as f64 / 1000.0 / dur).clamp(0.0, 1.0) as f32;
                                                        let x = rail.left() + rail.width() * fx;
                                                        tp.line_segment(
                                                            [egui::pos2(x, rail.top() - 3.0), egui::pos2(x, rail.bottom() + 3.0)],
                                                            Stroke::new(1.0, Color32::from_white_alpha(42)),
                                                        );
                                                    }
                                                }
                                                let kx = rail.left() + rail.width() * frac;
                                                let r_glow = if hovered { 12.0 } else { 10.0 };
                                                tp.circle_filled(
                                                    egui::pos2(kx, rail.center().y),
                                                    r_glow,
                                                    Color32::from_rgba_unmultiplied(124, 108, 246, 70),
                                                );
                                                tp.circle_filled(
                                                    egui::pos2(kx, rail.center().y),
                                                    if hovered { 7.5 } else { 6.5 },
                                                    Color32::WHITE,
                                                );
                                                if (track_resp.clicked() || track_resp.dragged())
                                                    && let Some(p0) = track_resp.interact_pointer_pos()
                                                {
                                                    let f = ((p0.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
                                                    self.seek(f as f64 * self.duration);
                                                }
                                                ui.label(
                                                    RichText::new(ms_to_timestamp((self.duration * 1000.0) as i64))
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(dim()),
                                                );
                                            });
                                            ui.add_space(6.0);
                                            // ---- controles del reproductor ----
                                            let has_audio = self.player.is_some();
                                            let total_w = ui.available_width();
                                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                                            if total_w >= 620.0 {
                                                let cluster_w = 252.0;
                                                let side_w = ((total_w - cluster_w - 16.0) / 2.0).max(0.0);
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                                                    ui.allocate_ui_with_layout(egui::vec2(side_w, 46.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                        ui.set_width(side_w);
                                                        self.player_loop_button(ui, has_audio);
                                                        ui.add_space(2.0);
                                                        self.player_speed_button(ui, has_audio);
                                                    });
                                                    ui.allocate_ui_with_layout(egui::vec2(cluster_w, 46.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                        ui.set_width(cluster_w);
                                                        ui.add_space((cluster_w - 238.0) / 2.0);
                                                        self.player_cluster(ui, has_audio, pos);
                                                    });
                                                    ui.allocate_ui_with_layout(egui::vec2(side_w, 46.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                        ui.set_width(side_w);
                                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                            self.player_fullscreen_button(ui, &ctx);
                                                            let vol_w = (side_w - 40.0).clamp(120.0, 220.0);
                                                            ui.allocate_ui_with_layout(
                                                                egui::vec2(vol_w, 34.0),
                                                                egui::Layout::left_to_right(egui::Align::Center),
                                                                |ui| {
                                                                    ui.set_width(vol_w);
                                                                    self.player_volume_controls(ui, has_audio, vol_w);
                                                                },
                                                            );
                                                        });
                                                    });
                                                });
                                            } else {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    self.player_loop_button(ui, has_audio);
                                                    let used = 30.0 + 238.0 + 30.0 + 12.0;
                                                    ui.add_space(((total_w - used) / 2.0).max(2.0));
                                                    self.player_cluster(ui, has_audio, pos);
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                        self.player_fullscreen_button(ui, &ctx);
                                                    });
                                                });
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    let speed_w = 58.0;
                                                    let vol_w = (total_w - speed_w - 28.0).clamp(140.0, 230.0);
                                                    let content_w = speed_w + 10.0 + vol_w;
                                                    ui.add_space(((total_w - content_w) / 2.0).max(0.0));
                                                    self.player_speed_button(ui, has_audio);
                                                    ui.add_space(4.0);
                                                    self.player_volume_controls(ui, has_audio, vol_w);
                                                });
                                            }
                                            ui.add_space(4.0);
                                            // ---- AHORA / subtítulo actual + confianza ----
                                            let selected_text = self
                                                .selected
                                                .and_then(|i| {
                                                    self.srt
                                                        .as_ref()
                                                        .and_then(|s| s.cues.get(i))
                                                        .map(|c| c.text.clone())
                                                });
                                            let (now_label, now_text, now_active) = match &active_text {
                                                Some(t) => ("AHORA", Some(t.clone()), true),
                                                None => match selected_text {
                                                    Some(t) => ("SELECCIONADO", Some(t), false),
                                                    None => ("AHORA", None, false),
                                                },
                                            };
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                ui.label(
                                                    RichText::new(now_label)
                                                        .size(9.0)
                                                        .color(dim())
                                                        .strong(),
                                                );
                                                match &now_text {
                                                    Some(txt) => {
                                                        let col = if now_active { text() } else { muted() };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(txt)
                                                                    .font(bold(if now_active { 15.0 } else { 13.0 }))
                                                                    .color(col),
                                                            )
                                                            .truncate(),
                                                        );
                                                    }
                                                    None => {
                                                        ui.label(
                                                            RichText::new("Sin subtítulo en este punto")
                                                                .size(11.5)
                                                                .color(dim()),
                                                        );
                                                    }
                                                }
                                                let active_conf = {
                                                    let p_ms = pos * 1000.0;
                                                    self.srt.as_ref().and_then(|s| {
                                                        s.cues
                                                            .iter()
                                                            .find(|c| p_ms >= c.start_ms as f64 && p_ms <= c.end_ms as f64)
                                                            .and_then(|c| c.confidence)
                                                    })
                                                };
                                                if let Some(c) = active_conf {
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                        pill(ui, &format!("● {:.0} % confianza", c * 100.0), OK, Color32::from_rgba_unmultiplied(92, 242, 184, 28));
                                                    });
                                                }
                                            });
                                        });
                                    },
                                );
                                ui.add_space(col_gap);

                                // ---- subtítulos (al costado del video) ----
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col2_w, row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(col2_w);
                                        card_frame(transparent).show(ui, |ui| {
                                            ui.set_min_width(col2_w - 26.0);
                                            ui.set_max_width(col2_w - 26.0);
                                            ui.set_min_height((row_h - 24.0).max(200.0));
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("Subtítulos")
                                                        .font(bold(13.0))
                                                        .color(text()),
                                                );
                                                let count = self
                                                    .srt
                                                    .as_ref()
                                                    .map(|s| s.cues.len())
                                                    .unwrap_or(0);
                                                ui.label(
                                                    RichText::new(format!("{count} cues"))
                                                        .size(11.0)
                                                        .color(dim()),
                                                );
                                                if !self.warnings.is_empty() {
                                                    let r = ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!(
                                                                "⚠ {}",
                                                                self.warnings.len()
                                                            ))
                                                            .size(10.5)
                                                            .color(WARN),
                                                        )
                                                        .sense(Sense::hover()),
                                                    );
                                                    r.on_hover_text(self.warnings.join("\n"));
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui
                                                            .add_enabled(
                                                                !self.redo.is_empty(),
                                                                egui::Button::new("↷"),
                                                            )
                                                            .on_hover_text("Rehacer")
                                                            .clicked()
                                                        {
                                                            self.redo();
                                                        }
                                                        if ui
                                                            .add_enabled(
                                                                !self.undo.is_empty(),
                                                                egui::Button::new("↶"),
                                                            )
                                                            .on_hover_text("Deshacer")
                                                            .clicked()
                                                        {
                                                            self.undo();
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(4.0);
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.srt_search)
                                                    .hint_text("🔍  Buscar texto o tiempo…")
                                                    .desired_width(f32::INFINITY),
                                            );
                                            ui.add_space(4.0);
                                            let list_h = (row_h - 104.0).max(80.0);
                                            let q = self.srt_search.trim().to_lowercase();
                                            let scroll_target = self.list_scroll.take();
                                            let mut list_seek: Option<f64> = None;
                                            let mut list_click_cue: Option<usize> = None;
                                            let mut edit_focus_start: Option<(usize, String)> = None;
                                            let mut text_edited = false;
                                            let Some(srt) = self.srt.as_mut() else {
                                                return;
                                            };
                                            let overlaps: Vec<bool> = {
                                                let mut v = vec![false; srt.cues.len()];
                                                for i in 1..srt.cues.len() {
                                                    if srt.cues[i].start_ms
                                                        < srt.cues[i - 1].end_ms
                                                    {
                                                        v[i] = true;
                                                        v[i - 1] = true;
                                                    }
                                                }
                                                v
                                            };
                                            let selected = &mut self.selected;
                                            egui::ScrollArea::vertical()
                                                .max_height(list_h)
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    for (i, cue) in
                                                        srt.cues.iter_mut().enumerate()
                                                    {
                                                        if !q.is_empty()
                                                            && *selected != Some(i)
                                                            && !cue.text.to_lowercase().contains(&q)
                                                            && !ms_to_timestamp(cue.start_ms).contains(&q)
                                                        {
                                                            continue;
                                                        }
                                                        let is_selected = *selected == Some(i);
                                                        let active = pos
                                                            >= cue.start_ms as f64 / 1000.0
                                                            && pos
                                                                <= cue.end_ms as f64 / 1000.0;
                                                        let overl = overlaps.get(i).copied().unwrap_or(false);
                                                        let fill = if is_selected {
                                                            glass(transparent, 32, 38, 64, 230)
                                                        } else {
                                                            glass(transparent, 20, 25, 42, 200)
                                                        };
                                                        let stroke = if is_selected {
                                                            Stroke::new(1.5, accent())
                                                        } else if overl {
                                                            Stroke::new(1.2, Color32::from_rgb(251, 191, 36))
                                                        } else if active {
                                                            Stroke::new(1.0, accent_hover())
                                                        } else {
                                                            Stroke::new(1.0, border())
                                                        };
                                                        let frame = egui::Frame::new()
                                                            .fill(fill)
                                                            .stroke(stroke)
                                                            .corner_radius(CornerRadius::same(14))
                                                            .shadow(egui::Shadow {
                                                                offset: [0, 0],
                                                                blur: if is_selected { 14 } else { 0 },
                                                                spread: 0,
                                                                color: if is_selected {
                                                                    Color32::from_rgba_unmultiplied(124, 108, 246, 70)
                                                                } else {
                                                                    Color32::TRANSPARENT
                                                                },
                                                            })
                                                            .inner_margin(egui::Margin::symmetric(
                                                                10, 8,
                                                            ));
                                                        let frame_resp = frame.show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                let header_row = ui.horizontal(|ui| {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "#{:03}  {} → {}",
                                                                            cue.index,
                                                                            ms_to_timestamp(
                                                                                cue.start_ms
                                                                            ),
                                                                            ms_to_timestamp(
                                                                                cue.end_ms
                                                                            )
                                                                        ))
                                                                        .size(9.5)
                                                                        .monospace()
                                                                        .color(dim()),
                                                                    );
                                                                    ui.with_layout(
                                                                        egui::Layout::right_to_left(
                                                                            egui::Align::Center,
                                                                        ),
                                                                        |ui| {
                                                                            if cue.end_ms
                                                                                <= cue.start_ms
                                                                            {
                                                                                pill(
                                                                                    ui,
                                                                                    "inválido",
                                                                                    BAD,
                                                                                    Color32::from_rgba_unmultiplied(251, 113, 133, 30),
                                                                                );
                                                                            }
                                                                            if overl {
                                                                                pill(
                                                                                    ui,
                                                                                    "⚠ solapa",
                                                                                    WARN,
                                                                                    Color32::from_rgba_unmultiplied(251, 191, 36, 26),
                                                                                );
                                                                            }
                                                                            if let Some(c) =
                                                                                cue.confidence
                                                                            {
                                                                                let pct = format!(
                                                                                    "{:.0} %",
                                                                                    c * 100.0
                                                                                );
                                                                                if c < 0.5 {
                                                                                    pill(
                                                                                        ui,
                                                                                        &pct,
                                                                                        WARN,
                                                                                        Color32::from_rgba_unmultiplied(251, 191, 36, 26),
                                                                                    );
                                                                                } else {
                                                                                    pill(
                                                                                        ui,
                                                                                        &pct,
                                                                                        OK,
                                                                                        Color32::from_rgba_unmultiplied(92, 242, 184, 24),
                                                                                    );
                                                                                }
                                                                            }
                                                                        },
                                                                    );
                                                                });
                                                                let header_resp =
                                                                    header_row.response.interact(Sense::click());
                                                                if header_resp.hovered() {
                                                                    ui.ctx().set_cursor_icon(
                                                                        egui::CursorIcon::PointingHand,
                                                                    );
                                                                }
                                                                if header_resp.clicked() {
                                                                    list_click_cue = Some(i);
                                                                }
                                                                if header_resp.double_clicked() {
                                                                    list_click_cue = Some(i);
                                                                    list_seek = Some(
                                                                        cue.start_ms as f64 / 1000.0,
                                                                    );
                                                                }
                                                                let text_before = cue.text.clone();
                                                                let text_resp = ui.add(
                                                                    egui::TextEdit::multiline(
                                                                        &mut cue.text,
                                                                    )
                                                                    .desired_width(
                                                                        f32::INFINITY,
                                                                    )
                                                                    .desired_rows(1)
                                                                    .font(egui::FontSelection::from(bold(12.5)))
                                                                    .frame(
                                                                        egui::Frame::new()
                                                                            .fill(glass(transparent, 14, 18, 30, 170))
                                                                            .stroke(Stroke::new(
                                                                                1.0,
                                                                                if is_selected { accent() } else { border() },
                                                                            ))
                                                                            .corner_radius(CornerRadius::same(8))
                                                                            .inner_margin(
                                                                                egui::Margin::symmetric(8, 6),
                                                                            ),
                                                                    )
                                                                    .text_color(text()),
                                                                );
                                                                if text_resp.hovered() {
                                                                    ui.ctx().set_cursor_icon(
                                                                        egui::CursorIcon::Text,
                                                                    );
                                                                }
                                                                if text_resp.gained_focus() {
                                                                    edit_focus_start =
                                                                        Some((i, text_before));
                                                                    list_click_cue = Some(i);
                                                                }
                                                                if text_resp.clicked() {
                                                                    list_click_cue = Some(i);
                                                                }
                                                                if text_resp.changed() {
                                                                    text_edited = true;
                                                                }
                                                                if is_selected && !inspector_visible {
                                                                    ui.add_space(2.0);
                                                                    ui.horizontal(|ui| {
                                                                        ui.spacing_mut().item_spacing.x = 6.0;
                                                                        for (idx_cmd, label) in [
                                                                            (0u8, "Partir aquí"),
                                                                            (1, "Fusionar ↓"),
                                                                        ] {
                                                                            if mini_button(ui, label).clicked() {
                                                                                cue_cmd = Some(idx_cmd);
                                                                            }
                                                                        }
                                                                        if mini_button(ui, "Borrar").clicked() {
                                                                            cue_cmd = Some(4);
                                                                        }
                                                                    });
                                                                }
                                                        });
                                                        if is_selected && scroll_target == Some(i) {
                                                            ui.scroll_to_rect(
                                                                frame_resp.response.rect,
                                                                Some(egui::Align::Center),
                                                            );
                                                        }
                                                        ui.add_space(5.0);
                                                    }
                                                });
                                            if let Some(fs) = edit_focus_start {
                                                self.text_edit_start = Some(fs);
                                            }
                                            if let Some(i) = list_click_cue {
                                                self.selected = Some(i);
                                                self.refresh_loop();
                                                self.reveal_cue_in_timeline(i);
                                            }
                                            if let Some(t) = list_seek {
                                                self.seek(t);
                                            }
                                            if text_edited {
                                                if let Some((idx, prev)) =
                                                    self.text_edit_start.take()
                                                    && let Some(srt) = &self.srt
                                                {
                                                    let mut snap = srt.cues.clone();
                                                    if let Some(c) = snap.get_mut(idx) {
                                                        c.text = prev;
                                                    }
                                                    self.undo.push(snap);
                                                    self.redo.clear();
                                                }
                                                if let Some(srt) = &self.srt {
                                                    self.warnings = srt.validate();
                                                }
                                                self.save_project_now();
                                                self.status = "Subtítulo editado".to_string();
                                            }
                                        });
                                    },
                                );
                            });

                            ui.add_space(10.0);

                            // ---- línea de tiempo (abajo, ancho completo) ----
                            card_frame(transparent).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    ui.label(
                                        RichText::new(format!(
                                            "{} / {}",
                                            ms_to_timestamp((pos * 1000.0) as i64),
                                            ms_to_timestamp((self.duration * 1000.0) as i64)
                                        ))
                                        .size(12.0)
                                        .monospace()
                                        .color(text()),
                                    );
                                    if ui.available_width() > 380.0 {
                                        ui.label(
                                            RichText::new(format!(
                                                "vista {} – {} · {:.0} s visibles",
                                                ms_to_timestamp((view.0 * 1000.0) as i64),
                                                ms_to_timestamp((view.1 * 1000.0) as i64),
                                                (view.1 - view.0).max(0.0)
                                            ))
                                            .size(10.0)
                                            .color(dim()),
                                        );
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.add_enabled_ui(self.audio.is_some(), |ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                if ghost_button(ui, "Ajustar")
                                                    .on_hover_text("Ver todo el audio (sin zoom)")
                                                    .clicked()
                                                {
                                                    self.zoom = 1.0;
                                                    self.tl_start = 0.0;
                                                }
                                                if ghost_button(ui, "＋")
                                                    .on_hover_text(
                                                        "Acercar (Ctrl + rueda sobre la línea)",
                                                    )
                                                    .clicked()
                                                {
                                                    self.timeline_zoom_to(self.zoom * 1.35, None);
                                                }
                                                ui.label(
                                                    RichText::new(format!("{:.1}×", self.zoom))
                                                        .size(11.5)
                                                        .monospace()
                                                        .color(muted()),
                                                );
                                                if ghost_button(ui, "−")
                                                    .on_hover_text(
                                                        "Alejar (Ctrl + rueda sobre la línea)",
                                                    )
                                                    .clicked()
                                                {
                                                    self.timeline_zoom_to(self.zoom / 1.35, None);
                                                }
                                                let mut z_tmp = self.zoom;
                                                if let Some(nz) = zoom_slider(ui, &mut z_tmp) {
                                                    self.timeline_zoom_to(nz, None);
                                                }
                                            });
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                if self.peaks.is_empty() {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 228.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(8),
                                        glass(transparent, 10, 13, 22, 180),
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        if self.audio.is_some() {
                                            "Decodificando audio…"
                                        } else {
                                            "La línea de tiempo aparece cuando abras un audio o video"
                                        },
                                        FontId::proportional(13.0),
                                        dim(),
                                    );
                                } else {
                                    let hits = draw_timeline(
                                        ui,
                                        &self.peaks,
                                        self.duration,
                                        pos,
                                        view,
                                        &cue_views,
                                        &mut self.drag,
                                    );
                                    if hits.drag_started {
                                        if let Some(srt) = &self.srt {
                                            self.undo.push(srt.cues.clone());
                                            self.redo.clear();
                                        }
                                    }
                                    if let Some((idx, s_ms, e_ms)) = hits.drag_edit {
                                        let mode = self
                                            .drag
                                            .as_ref()
                                            .map(|op| match op.mode {
                                                DragMode::Move => ResizeMode::Move,
                                                DragMode::Start => ResizeMode::Start,
                                                DragMode::End => ResizeMode::End,
                                            })
                                            .unwrap_or(ResizeMode::Move);
                                        let mut validated = None;
                                        if let Some(srt) = &mut self.srt {
                                            resize_cue(&mut srt.cues, idx, s_ms, e_ms, mode);
                                            validated = Some(srt.validate());
                                        }
                                        if let Some(w) = validated {
                                            self.warnings = w;
                                        }
                                        self.selected = Some(idx);
                                        self.list_scroll = Some(idx);
                                    }
                                    if hits.drag_finished {
                                        self.save_project_now();
                                        self.status = "Tiempos actualizados".to_string();
                                    }
                                    if let Some(s) = hits.scroll_to {
                                        self.timeline_scroll_to(s);
                                    }
                                    if let Some(t) = hits.seek_to {
                                        self.seek(t);
                                    }
                                    if let Some(i) = hits.select_cue {
                                        self.selected = Some(i);
                                        self.refresh_loop();
                                        self.list_scroll = Some(i);
                                    }
                                    // rueda: desplazar · Ctrl+rueda / pinch: zoom alrededor del puntero
                                    if hits.response.hovered() {
                                        let (pointer, zoom_delta, ctrl, alt, scroll) =
                                            ui.ctx().input(|i| {
                                                (
                                                    i.pointer.hover_pos(),
                                                    i.zoom_delta(),
                                                    i.modifiers.ctrl,
                                                    i.modifiers.alt,
                                                    i.smooth_scroll_delta,
                                                )
                                            });
                                        let (v0, v1) = self.wave_view();
                                        let span = (v1 - v0).max(0.001);
                                        let r = hits.response.rect;
                                        let plot_w = (r.width() - 8.0).max(1.0);
                                        let anchor = pointer.map(|p| {
                                            let fx = ((p.x - (r.left() + 4.0)) / plot_w)
                                                .clamp(0.0, 1.0);
                                            v0 + fx as f64 * span
                                        });
                                        if (zoom_delta - 1.0).abs() > 0.001 {
                                            self.timeline_zoom_to(self.zoom * zoom_delta, anchor);
                                        } else if (ctrl || alt) && scroll.y.abs() > 0.0 {
                                            let factor = (1.0 + scroll.y * 0.003).clamp(0.5, 2.0);
                                            self.timeline_zoom_to(self.zoom * factor, anchor);
                                        } else {
                                            let delta_px = if scroll.x.abs() > 0.5 {
                                                scroll.x as f64
                                            } else {
                                                -(scroll.y as f64) * 3.0
                                            };
                                            if delta_px.abs() > 0.01 {
                                                let dx = delta_px / plot_w as f64 * span;
                                                self.timeline_scroll_to(self.tl_start + dx);
                                            }
                                        }
                                    }
                                }
                            });
                        },
                    );
                });
                if let Some(cmd) = cue_cmd {
                    match cmd {
                        0 => self.split_at_playhead(),
                        1 => self.merge_selected(),
                        4 => self.delete_selected(),
                        _ => {}
                    }
                }
            });

        // ---------------- New project dialog ----------------
        if self.show_new_project {
            let mut pick = false;
            let mut create = false;
            let mut cancel = false;
            let mut open_gemini = false;
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            let dialog_frame = egui::Frame::new()
                .fill(glass(transparent, 24, 29, 48, 250))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
                .corner_radius(CornerRadius::same(22))
                .inner_margin(egui::Margin::symmetric(24, 22))
                .shadow(egui::Shadow {
                    offset: [0, 24],
                    blur: 60,
                    spread: 0,
                    color: Color32::from_black_alpha(150),
                });
            let dialog_w = (ctx.content_rect().width() - 64.0).clamp(430.0, 760.0);
            egui::Window::new("nuevo_proyecto")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .movable(false)
                .min_width(dialog_w)
                .max_width(dialog_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .frame(dialog_frame)
                .show(&ctx, |ui| {
                    ui.set_width(dialog_w - 48.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Nuevo proyecto").font(bold(20.0)).color(text()));
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(
                                    "Arrastrá tus archivos desde el explorador a la zona de abajo, o elegilos a mano: necesitás el SRT y el audio o video.",
                                )
                                .size(12.0)
                                .color(muted()),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            let close = ui.add(
                                egui::Button::new(RichText::new("✕").size(12.0).color(muted()))
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(9))
                                    .min_size(egui::vec2(30.0, 30.0)),
                            );
                            if close.clicked() {
                                cancel = true;
                            }
                        });
                    });
                    ui.add_space(10.0);
                    let drag_count = ctx.input(|i| i.raw.hovered_files.len());
                    let dragging = drag_count > 0;
                    let has_any = self.new_srt.is_some() || self.new_media.is_some();
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 200.0),
                        Sense::click(),
                    );
                    let hovered = resp.hovered();
                    if hovered {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let painter = ui.painter_at(rect);
                    let zone_fill = if dragging {
                        Color32::from_rgba_unmultiplied(124, 108, 246, 60)
                    } else if hovered {
                        Color32::from_rgba_unmultiplied(124, 108, 246, 38)
                    } else {
                        Color32::from_rgba_unmultiplied(124, 108, 246, 22)
                    };
                    painter.rect_filled(rect, CornerRadius::same(18), zone_fill);
                    if dragging {
                        painter.rect_stroke(
                            rect.shrink(1.0),
                            CornerRadius::same(18),
                            Stroke::new(2.2, accent()),
                            egui::StrokeKind::Inside,
                        );
                    } else {
                        dashed_rect(
                            &painter,
                            rect.shrink(1.0),
                            if hovered {
                                Color32::from_rgba_unmultiplied(147, 133, 255, 220)
                            } else {
                                Color32::from_rgba_unmultiplied(147, 133, 255, 140)
                            },
                        );
                    }
                    let mut zone_child_clicked = false;
                    let mut remove: Option<u8> = None;
                    if dragging {
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, rect.top() + 62.0),
                            egui::vec2(46.0, 46.0),
                        );
                        painter.rect_filled(icon_rect, CornerRadius::same(14), accent());
                        paint_transfer_arrow(&painter, icon_rect.center(), false, Color32::WHITE);
                        painter.text(
                            egui::pos2(rect.center().x, rect.top() + 106.0),
                            Align2::CENTER_CENTER,
                            "Soltá los archivos acá",
                            bold(14.5),
                            text(),
                        );
                        painter.text(
                            egui::pos2(rect.center().x, rect.top() + 127.0),
                            Align2::CENTER_CENTER,
                            format!("{drag_count} archivo(s) listo(s) para soltar"),
                            FontId::proportional(11.0),
                            dim(),
                        );
                        painter.text(
                            egui::pos2(rect.center().x, rect.bottom() - 18.0),
                            Align2::CENTER_CENTER,
                            "Se reemplazan los que ya tengas elegidos",
                            FontId::proportional(9.5),
                            dim(),
                        );
                    } else if !has_any {
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, rect.top() + 52.0),
                            egui::vec2(46.0, 46.0),
                        );
                        painter.rect_filled(icon_rect, CornerRadius::same(14), accent());
                        paint_transfer_arrow(&painter, icon_rect.center(), true, Color32::WHITE);
                        painter.text(
                            egui::pos2(rect.center().x, rect.top() + 96.0),
                            Align2::CENTER_CENTER,
                            "Arrastrá acá tus archivos",
                            bold(14.5),
                            text(),
                        );
                        painter.text(
                            egui::pos2(rect.center().x, rect.top() + 117.0),
                            Align2::CENTER_CENTER,
                            "o hacé clic acá para elegir el SRT y el audio o video juntos",
                            FontId::proportional(11.0),
                            dim(),
                        );
                        painter.text(
                            egui::pos2(rect.center().x, rect.bottom() - 18.0),
                            Align2::CENTER_CENTER,
                            "SRT · MP4 · MKV · WEBM · MOV · MP3 · WAV · FLAC · OGG · M4A",
                            FontId::proportional(9.5),
                            dim(),
                        );
                    } else {
                        painter.text(
                            egui::pos2(rect.left() + 16.0, rect.top() + 20.0),
                            Align2::LEFT_CENTER,
                            "ARCHIVOS ELEGIDOS",
                            bold(9.0),
                            dim(),
                        );
                        let pad = 14.0;
                        let gap = 12.0;
                        let card_w = (rect.width() - pad * 2.0 - gap) / 2.0;
                        let card_h = 62.0;
                        let card_y = rect.top() + 34.0;
                        let items: [(u8, Option<PathBuf>); 2] = [
                            (0, self.new_srt.clone()),
                            (1, self.new_media.clone()),
                        ];
                        let mut placed = 0usize;
                        for (i, path) in items {
                            let Some(path) = path else { continue };
                            let x = rect.left() + pad + placed as f32 * (card_w + gap);
                            placed += 1;
                            let crect = egui::Rect::from_min_size(
                                egui::pos2(x, card_y),
                                egui::vec2(card_w, card_h),
                            );
                            painter.rect_filled(
                                crect,
                                CornerRadius::same(12),
                                glass(transparent, 20, 25, 42, 225),
                            );
                            painter.rect_stroke(
                                crect,
                                CornerRadius::same(12),
                                Stroke::new(
                                    1.2,
                                    Color32::from_rgba_unmultiplied(92, 242, 184, 120),
                                ),
                                egui::StrokeKind::Inside,
                            );
                            let (tag, tag_col) = if i == 0 {
                                ("SRT".to_string(), accent())
                            } else {
                                (
                                    path.extension()
                                        .and_then(|e| e.to_str())
                                        .map(|e| e.to_uppercase())
                                        .unwrap_or_else(|| "MEDIA".to_string()),
                                    OK,
                                )
                            };
                            let badge = egui::Rect::from_min_size(
                                egui::pos2(crect.left() + 10.0, crect.center().y - 15.0),
                                egui::vec2(40.0, 30.0),
                            );
                            painter.rect_filled(
                                badge,
                                CornerRadius::same(9),
                                Color32::from_rgba_unmultiplied(
                                    tag_col.r(),
                                    tag_col.g(),
                                    tag_col.b(),
                                    40,
                                ),
                            );
                            painter.text(
                                badge.center(),
                                Align2::CENTER_CENTER,
                                &tag,
                                bold(8.5),
                                tag_col,
                            );
                            let name = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("archivo");
                            let size = std::fs::metadata(&path)
                                .map(|m| format_file_size(m.len()))
                                .unwrap_or_default();
                            let clear_rect = egui::Rect::from_center_size(
                                egui::pos2(crect.right() - 16.0, crect.center().y),
                                egui::vec2(22.0, 22.0),
                            );
                            let text_x = badge.right() + 10.0;
                            let max_w = (clear_rect.left() - 6.0 - text_x).max(24.0);
                            let fitted = fit_text(&painter, name, bold(11.5), max_w);
                            painter.text(
                                egui::pos2(text_x, crect.center().y - 8.0),
                                Align2::LEFT_CENTER,
                                fitted,
                                bold(11.5),
                                text(),
                            );
                            if !size.is_empty() {
                                painter.text(
                                    egui::pos2(text_x, crect.center().y + 9.0),
                                    Align2::LEFT_CENTER,
                                    size,
                                    FontId::proportional(10.0),
                                    dim(),
                                );
                            }
                            let clear_resp = ui.interact(
                                clear_rect,
                                egui::Id::unique(("newp_clear", i)),
                                Sense::click(),
                            );
                            let cc = clear_rect.center();
                            if clear_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                painter.circle_filled(cc, 10.0, hover_overlay(28));
                            }
                            let col = if clear_resp.hovered() { text() } else { muted() };
                            let cs = Stroke::new(1.4, col);
                            painter.line_segment(
                                [egui::pos2(cc.x - 3.5, cc.y - 3.5), egui::pos2(cc.x + 3.5, cc.y + 3.5)],
                                cs,
                            );
                            painter.line_segment(
                                [egui::pos2(cc.x + 3.5, cc.y - 3.5), egui::pos2(cc.x - 3.5, cc.y + 3.5)],
                                cs,
                            );
                            if clear_resp.clicked() {
                                remove = Some(i);
                                zone_child_clicked = true;
                            }
                        }
                        if let Some(i) = remove {
                            if i == 0 {
                                self.new_srt = None;
                            } else {
                                self.new_media = None;
                            }
                        }
                        let both = self.new_srt.is_some() && self.new_media.is_some();
                        let hint = match (self.new_srt.is_some(), self.new_media.is_some()) {
                            (true, true) => {
                                "Listo: SRT y audio o video cargados — soltá otros archivos para reemplazarlos"
                                    .to_string()
                            }
                            (false, true) => "Falta el SRT — hacé clic acá para agregarlo".to_string(),
                            (true, false) => {
                                "Falta el audio o video — hacé clic acá para agregarlo".to_string()
                            }
                            _ => String::new(),
                        };
                        painter.text(
                            egui::pos2(rect.center().x, rect.top() + 122.0),
                            Align2::CENTER_CENTER,
                            hint,
                            FontId::proportional(11.0),
                            if both { OK } else { dim() },
                        );
                        painter.text(
                            egui::pos2(rect.center().x, rect.bottom() - 18.0),
                            Align2::CENTER_CENTER,
                            "SRT · MP4 · MKV · WEBM · MOV · MP3 · WAV · FLAC · OGG · M4A",
                            FontId::proportional(9.5),
                            dim(),
                        );
                    }
                    if resp.clicked() && !zone_child_clicked {
                        self.new_pick = None;
                        pick = true;
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ghost_button(ui, "📂 Elegir archivos…")
                            .on_hover_text(
                                "Un solo selector: elegí el SRT y el audio/video juntos (Ctrl+clic)",
                            )
                            .clicked()
                        {
                            pick = true;
                        }
                        let can_whisper = self.new_media.is_some() && self.rx.is_none();
                        let chosen_model = self.whisper_model();
                        ui.add_enabled_ui(can_whisper, |ui| {
                            if ghost_button(
                                ui,
                                &format!("🎙 SRT con Whisper ({chosen_model})"),
                            )
                            .on_hover_text(format!(
                                "Transcribe el audio/video con el modelo Whisper elegido ({chosen_model}) y completa el SRT del proyecto (gratis, local). Se cambia en Configuración › Whisper.",
                            ))
                            .clicked()
                                && let Some(a) = self.new_media.clone()
                            {
                                self.start_local_srt(a, None, false);
                            }
                        });
                        if self.rx.is_some() {
                            ui.spinner();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ghost_button(ui, "✨ IA de texto").clicked() {
                                open_gemini = true;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    let name_w = ((dialog_w - 48.0) - 330.0).clamp(180.0, 400.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(name_w);
                            ui.label(
                                RichText::new("NOMBRE DEL PROYECTO")
                                    .size(9.5)
                                    .color(dim())
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.new_name)
                                    .desired_width(name_w)
                                    .margin(egui::Margin::symmetric(11, 9)),
                            );
                        });
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            ui.add_space(21.0);
                            let chosen_model = self.whisper_model();
                            ui.checkbox(
                                &mut self.new_align,
                                format!("Alinear con Whisper al crear ({chosen_model})"),
                            );
                        });
                    });
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let (krect, _) =
                            ui.allocate_exact_size(egui::vec2(28.0, 18.0), Sense::hover());
                        ui.painter().rect_filled(
                            krect,
                            CornerRadius::same(6),
                            glass(transparent, 22, 27, 42, 245),
                        );
                        ui.painter().text(
                            krect.center(),
                            Align2::CENTER_CENTER,
                            "Esc",
                            FontId::monospace(9.0),
                            dim(),
                        );
                        ui.label(RichText::new("cancelar").size(11.0).color(dim()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ready = self.new_srt.is_some() && self.new_media.is_some();
                            ui.add_enabled_ui(ready, |ui| {
                                if primary_button(ui, "Crear proyecto y abrir").clicked() {
                                    create = true;
                                }
                            });
                            if ghost_button(ui, "Cancelar").clicked() {
                                cancel = true;
                            }
                            if !ready {
                                let msg = match (self.new_srt.is_some(), self.new_media.is_some()) {
                                    (false, false) => "Elegí el SRT y el audio o video",
                                    (false, true) => "Falta el SRT",
                                    (true, false) => "Falta el audio o video",
                                    _ => "",
                                };
                                ui.label(RichText::new(msg).size(10.5).color(dim()));
                            }
                        });
                    });
                });
            if cancel {
                self.show_new_project = false;
            }
            if pick {
                self.pick_new_files();
            }
            if open_gemini {
                self.show_gemini = true;
            }
            if create {
                self.create_project_from_dialog();
            }
        }

        // ---------------- Ventana Generar SRT ----------------
        if self.show_gemini {
            let mut open = true;
            let mut go_whisper_settings = false;
            let mut go_gemini_settings = false;
            let mut cancel_worker_click = false;
            let win_w = (ctx.content_rect().width() - 40.0).clamp(460.0, 620.0);
            egui::Window::new("Generar SRT")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .min_width(win_w)
                .max_width(win_w)
                .show(&ctx, |ui| {
                    let busy = self.rx.is_some() || self.gemini_busy;
                    let media = self.local_media_for_gen();
                    let has_lyrics = !self.gemini_lyrics.trim().is_empty();
                    let chosen_model = self.whisper_model();
                    let has_llm = !self.settings.gemini_api_key.trim().is_empty()
                        || (!self.settings.extra_api_url.trim().is_empty()
                            && !self.settings.extra_model.trim().is_empty());

                    ui.label(
                        RichText::new("Elegí cómo armar el SRT")
                            .font(bold(16.0))
                            .color(text()),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Desde el audio se obtienen tiempos reales (Whisper); desde la letra, tiempos estimados (IA).")
                            .size(11.0)
                            .color(muted()),
                    );
                    ui.add_space(10.0);

                    egui::Frame::new()
                        .fill(surface2(transparent))
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            field_label(ui, "LETRA O TEXTO (OPCIONAL)");
                            ui.add(
                                egui::TextEdit::multiline(&mut self.gemini_lyrics)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::symmetric(10, 8))
                                    .hint_text(
                                        "Pegá la letra (una línea por subtítulo). Solo hace falta para «Alinear mi letra» o para IA de texto.",
                                    ),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Para transcribir desde el audio no hace falta pegar nada.")
                                    .size(10.0)
                                    .color(dim()),
                            );
                        });
                    ui.add_space(10.0);

                    // 1) Whisper local
                    egui::Frame::new()
                        .fill(glass(transparent, 22, 27, 46, 150))
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            method_header(
                                ui,
                                "1",
                                "Whisper local",
                                "Gratis y sin internet · escucha el audio y arma el SRT con tiempos reales",
                                accent(),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new("Modelo:").size(11.5).color(muted()));
                                egui::ComboBox::from_id_salt("whisper-model-win")
                                    .selected_text(
                                        RichText::new(chosen_model.clone())
                                            .size(12.0)
                                            .color(text()),
                                    )
                                    .width(190.0)
                                    .show_ui(ui, |ui| {
                                        for (id, desc) in MODEL_OPTIONS {
                                            if ui
                                                .selectable_label(
                                                    self.settings.whisper_model == *id,
                                                    format!("{id} · {desc}"),
                                                )
                                                .clicked()
                                            {
                                                self.settings.whisper_model =
                                                    (*id).to_string();
                                            }
                                        }
                                    });
                                ui.label(
                                    RichText::new("se usa en toda la app")
                                        .size(10.0)
                                        .color(dim()),
                                );
                            });
                            ui.add_space(6.0);
                            match &media {
                                Some(p) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "● Audio cargado: {}",
                                            p.file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("archivo")
                                        ))
                                        .size(11.0)
                                        .color(OK),
                                    );
                                }
                                None => {
                                    ui.label(
                                        RichText::new("⚠ Falta el audio: abrilo desde «← Proyectos › Nuevo proyecto» o con «Abrir › Elegir audio o video».")
                                            .size(11.0)
                                            .color(WARN),
                                    );
                                }
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                                let can = media.is_some() && !busy;
                                ui.add_enabled_ui(can, |ui| {
                                    if primary_button(
                                        ui,
                                        &format!("Generar SRT con {chosen_model}"),
                                    )
                                    .on_hover_text("Transcribe el audio y arma los subtítulos con Whisper local.")
                                    .clicked()
                                        && let Some(a) = media.clone()
                                    {
                                        self.start_local_srt(a, None, false);
                                    }
                                });
                                let can_lyrics = media.is_some() && has_lyrics && !busy;
                                ui.add_enabled_ui(can_lyrics, |ui| {
                                    if ghost_button(ui, "Alinear mi letra")
                                        .on_hover_text(
                                            "Usa la letra de arriba (una línea por subtítulo) con los tiempos que detecta Whisper.",
                                        )
                                        .clicked()
                                        && let Some(a) = media.clone()
                                    {
                                        let lyrics = self.gemini_lyrics.clone();
                                        self.start_local_srt(a, Some(lyrics), false);
                                    }
                                });
                            });
                            if media.is_some() && !has_lyrics {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("«Alinear mi letra» se activa cuando pegás la letra arriba.")
                                        .size(10.0)
                                        .color(dim()),
                                );
                            }
                        });
                    ui.add_space(10.0);

                    // 2) Groq
                    egui::Frame::new()
                        .fill(glass(transparent, 22, 27, 46, 150))
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            method_header(
                                ui,
                                "2",
                                "Whisper large en la nube (Groq)",
                                "Gratis con tu API key · mejor texto, sin CPU ni descarga",
                                OK,
                            );
                            ui.add_space(8.0);
                            if self.settings.groq_api_key.trim().is_empty() {
                                ui.label(
                                    RichText::new("Falta tu API key de Groq (es gratis en console.groq.com/keys).")
                                        .size(11.0)
                                        .color(WARN),
                                );
                                ui.add_space(6.0);
                                if ghost_button(ui, "Configurar Groq en Ajustes › Whisper")
                                    .clicked()
                                {
                                    go_whisper_settings = true;
                                }
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "Sube el audio y transcribe con {} (nube de Groq).",
                                        self.settings.groq_model
                                    ))
                                    .size(11.0)
                                    .color(muted()),
                                );
                                ui.add_space(8.0);
                                ui.add_enabled_ui(media.is_some() && !busy, |ui| {
                                    if ghost_button(ui, "Transcribir con Groq").clicked()
                                        && let Some(a) = media.clone()
                                    {
                                        self.start_local_srt(a, None, true);
                                    }
                                });
                            }
                        });
                    ui.add_space(10.0);

                    // 3) IA de texto
                    egui::Frame::new()
                        .fill(glass(transparent, 22, 27, 46, 150))
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            method_header(
                                ui,
                                "3",
                                "IA de texto (Gemini o respaldo)",
                                "Arma el SRT desde la letra con tiempos estimados · no escucha el audio",
                                Color32::from_rgb(251, 191, 36),
                            );
                            ui.add_space(8.0);
                            if !has_llm {
                                ui.label(
                                    RichText::new("Falta la API key de Gemini o del respaldo de texto.")
                                        .size(11.0)
                                        .color(WARN),
                                );
                                ui.add_space(6.0);
                                if ghost_button(ui, "Configurar Gemini en Ajustes › Gemini")
                                    .clicked()
                                {
                                    go_gemini_settings = true;
                                }
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                                    let ready = !busy && has_lyrics;
                                    ui.add_enabled_ui(ready, |ui| {
                                        if primary_button(ui, "Generar SRT con IA").clicked() {
                                            self.gemini_busy = true;
                                            self.status = "Generando SRT con IA…".to_string();
                                            let (tx, rx) = channel();
                                            self.gemini_rx = Some(rx);
                                            let key = self.settings.gemini_api_key.clone();
                                            let model = self.settings.gemini_model.clone();
                                            let lyrics = self.gemini_lyrics.clone();
                                            let prompt = self.settings.gemini_prompt.clone();
                                            let extra_url = self.settings.extra_api_url.clone();
                                            let extra_key = self.settings.extra_api_key.clone();
                                            let extra_model = self.settings.extra_model.clone();
                                            std::thread::spawn(move || {
                                                let _ = tx.send(generate_srt_multi(
                                                    &key,
                                                    &model,
                                                    &lyrics,
                                                    &prompt,
                                                    &extra_url,
                                                    &extra_key,
                                                    &extra_model,
                                                ));
                                            });
                                        }
                                    });
                                    if !has_lyrics {
                                        ui.label(
                                            RichText::new("Pegá la letra arriba para activar esto")
                                                .size(10.5)
                                                .color(dim()),
                                        );
                                    }
                                });
                            }
                        });

                    if busy {
                        ui.add_space(10.0);
                        egui::Frame::new()
                            .fill(surface2(transparent))
                            .stroke(Stroke::new(1.0, border()))
                            .corner_radius(CornerRadius::same(11))
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(&self.stage).size(11.5).color(text()),
                                    );
                                    if self.rx.is_some()
                                        && mini_button(ui, "Cancelar").clicked()
                                    {
                                        cancel_worker_click = true;
                                    }
                                });
                                if self.rx.is_some() {
                                    ui.add_space(6.0);
                                    ui.add(
                                        egui::ProgressBar::new(self.progress.clamp(0.0, 1.0))
                                            .desired_width(ui.available_width())
                                            .animate(true),
                                    );
                                }
                            });
                    }
                });
            if cancel_worker_click {
                self.cancel_worker();
            }
            if go_whisper_settings {
                self.show_gemini = false;
                self.view = View::Settings;
                self.settings_section = 2;
            }
            if go_gemini_settings {
                self.show_gemini = false;
                self.view = View::Settings;
                self.settings_section = 3;
            }
            if !open {
                self.show_gemini = false;
            }
        }

        if self.notices_open {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.notices_open = false;
            }
            let screen = ctx.content_rect();
            let anchor = self.bell_rect.unwrap_or_else(|| {
                egui::Rect::from_min_size(
                    egui::pos2(screen.right() - 160.0, 44.0),
                    egui::vec2(34.0, 26.0),
                )
            });
            let panel_w = 352.0_f32.min((screen.width() - 24.0).max(240.0));
            let x = (anchor.right() - panel_w).clamp(
                screen.left() + 12.0,
                (screen.right() - panel_w - 12.0).max(screen.left() + 12.0),
            );
            let y = anchor.bottom() + 8.0;
            let mut cancel_action: Option<NoticeCancel> = None;
            let area = egui::Area::new(egui::Id::unique("notices-popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, y))
                .constrain(true)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill({
                            let (sr, sg, sb) = surface_rgb();
                            Color32::from_rgba_unmultiplied(sr, sg, sb, 250)
                        })
                        .stroke(Stroke::new(1.0, border()))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .shadow(egui::Shadow {
                            offset: [0, 12],
                            blur: 28,
                            spread: 0,
                            color: Color32::from_black_alpha(110),
                        })
                        .show(ui, |ui| {
                            ui.set_width(panel_w - 28.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(
                                    RichText::new("Notificaciones")
                                        .font(bold(13.0))
                                        .color(text()),
                                );
                                if !self.notices.is_empty() {
                                    pill(
                                        ui,
                                        &self.notices.len().to_string(),
                                        muted(),
                                        glass(transparent, 26, 31, 48, 220),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !self.notices.is_empty()
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Limpiar todo")
                                                            .size(11.0)
                                                            .color(muted()),
                                                    )
                                                    .fill(Color32::TRANSPARENT)
                                                    .stroke(Stroke::NONE)
                                                    .corner_radius(CornerRadius::same(8)),
                                                )
                                                .on_hover_text("Eliminar todas las notificaciones")
                                                .clicked()
                                        {
                                            self.notices.clear();
                                        }
                                    },
                                );
                            });
                            ui.add_space(10.0);
                            settings_divider(ui);
                            ui.add_space(10.0);
                            if self.notices.is_empty() {
                                ui.vertical_centered(|ui| {
                                    ui.add_space(18.0);
                                    let (r, _) = ui.allocate_exact_size(
                                        egui::vec2(24.0, 24.0),
                                        Sense::hover(),
                                    );
                                    paint_bell(ui.painter(), r.center(), 18.0, dim());
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new("No hay notificaciones.")
                                            .size(12.0)
                                            .color(muted()),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new("Las descargas y avisos aparecen acá.")
                                            .size(10.5)
                                            .color(dim()),
                                    );
                                    ui.add_space(18.0);
                                });
                            } else {
                                let max_h = (screen.height() - y - 64.0).clamp(160.0, 360.0);
                                let mut dismiss: Option<u64> = None;
                                egui::ScrollArea::vertical()
                                    .max_height(max_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 8.0;
                                        for n in &self.notices {
                                            egui::Frame::new()
                                                .fill(glass(transparent, 28, 33, 52, 230))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(egui::Margin::symmetric(12, 10))
                                                .show(ui, |ui| {
                                                    ui.horizontal_top(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 10.0;
                                                        let (dot, _) = ui.allocate_exact_size(
                                                            egui::vec2(10.0, 18.0),
                                                            Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            egui::pos2(
                                                                dot.center().x,
                                                                dot.center().y,
                                                            ),
                                                            4.0,
                                                            n.kind.color(),
                                                        );
                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 3.0;
                                                            ui.horizontal(|ui| {
                                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                                if n.active && n.progress.is_none() {
                                                                    ui.spinner();
                                                                }
                                                                ui.label(
                                                                    RichText::new(&n.title)
                                                                        .size(12.5)
                                                                        .color(text())
                                                                        .strong(),
                                                                );
                                                            });
                                                            if !n.detail.is_empty() {
                                                                ui.label(
                                                                    RichText::new(&n.detail)
                                                                        .size(11.0)
                                                                        .color(muted()),
                                                                );
                                                            }
                                                            if let Some(p) = n.progress {
                                                                ui.add_space(4.0);
                                                                ui.add(
                                                                    egui::ProgressBar::new(
                                                                        p.clamp(0.0, 1.0),
                                                                    )
                                                                    .desired_width(238.0)
                                                                    .animate(true),
                                                                );
                                                            }
                                                        });
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Min,
                                                            ),
                                                            |ui| {
                                                                if n.active
                                                                    && n.cancel.is_some()
                                                                    && mini_button(ui, "Cancelar")
                                                                        .on_hover_text("Cancelar este proceso")
                                                                        .clicked()
                                                                {
                                                                    cancel_action =
                                                                        n.cancel.clone();
                                                                }
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new("✕")
                                                                                .size(11.0)
                                                                                .color(dim()),
                                                                        )
                                                                        .fill(Color32::TRANSPARENT)
                                                                        .stroke(Stroke::NONE)
                                                                        .corner_radius(
                                                                            CornerRadius::same(6),
                                                                        )
                                                                        .min_size(egui::vec2(
                                                                            22.0, 22.0,
                                                                        )),
                                                                    )
                                                                    .on_hover_text("Descartar")
                                                                    .clicked()
                                                                {
                                                                    dismiss = Some(n.id);
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });
                                if let Some(id) = dismiss {
                                    self.notices.retain(|n| n.id != id);
                                }
                            }
                        });
                });
            if let Some(action) = cancel_action {
                match action {
                    NoticeCancel::Worker => self.cancel_worker(),
                    NoticeCancel::Demucs => self.cancel_demucs(),
                    NoticeCancel::Download(name) => self.cancel_download(&name),
                }
            }
            // Cerrar al hacer clic fuera del panel (y fuera de la campana).
            if self.notices_open
                && ctx.input(|i| i.pointer.any_click())
                && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
                && !area.response.rect.contains(pos)
                && !self.bell_rect.map(|r| r.contains(pos)).unwrap_or(false)
            {
                self.notices_open = false;
            }
        }

        window_resize_grips(ui);

        // Ajustes: se aplican al instante y también se guardan solos.
        if self.settings != self.saved_settings && save_settings(&self.settings).is_ok() {
            self.saved_settings = self.settings.clone();
        }
    }
}

fn stat_box_w(
    ui: &mut egui::Ui,
    transparent: bool,
    value: &str,
    label: &str,
    color: Color32,
    width: f32,
) {
    egui::Frame::new()
        .fill(surface2(transparent))
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(14)))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width((width - 20.0).max(40.0));
                ui.label(RichText::new(value).font(bold(18.0)).color(color));
                ui.add_space(1.0);
                ui.label(RichText::new(label).size(9.5).color(dim()));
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
        None,
        None,
        Arc::new(AtomicBool::new(false)),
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

/// Wayland compositors (niri) do not export the configured cursor theme to
/// clients; winit then falls back to the default theme and the resize cursor
/// looks different from other apps. Read the GTK cursor settings when the
/// environment does not carry them.
fn ensure_cursor_theme() {
    if std::env::var_os("XCURSOR_THEME").is_none()
        && let Some(home) = std::env::var_os("HOME")
    {
        let home = PathBuf::from(home);
        for rel in [".config/gtk-4.0/settings.ini", ".config/gtk-3.0/settings.ini"] {
            let ini = home.join(rel);
            let Ok(text) = std::fs::read_to_string(&ini) else {
                continue;
            };
            let mut found = false;
            for line in text.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("gtk-cursor-theme-name=") {
                    let v = v.trim();
                    if !v.is_empty() {
                        // SAFETY: called before any thread is spawned.
                        unsafe { std::env::set_var("XCURSOR_THEME", v) };
                        found = true;
                    }
                } else if let Some(v) = line.strip_prefix("gtk-cursor-theme-size=")
                    && std::env::var_os("XCURSOR_SIZE").is_none()
                {
                    let v = v.trim();
                    if !v.is_empty() {
                        unsafe { std::env::set_var("XCURSOR_SIZE", v) };
                    }
                }
            }
            if found {
                break;
            }
        }
    }
}

fn main() -> eframe::Result {
    ensure_cursor_theme();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|a| a == "align").unwrap_or(false) {
        if let Err(err) = run_cli(&args[1..]) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // ---- una sola instancia ----
    let data_dir = sincro::settings::app_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let lock_path = data_dir.join("instance.pid");
    if let Ok(raw) = std::fs::read_to_string(&lock_path)
        && let Ok(pid) = raw.trim().parse::<u32>()
        && pid != std::process::id()
        && std::path::Path::new(&format!("/proc/{pid}")).exists()
    {
        eprintln!("Sincro ya está abierto (pid {pid}).");
        std::process::exit(0);
    }
    let _ = std::fs::write(&lock_path, std::process::id().to_string());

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
    let result = eframe::run_native(
        "Sincro",
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
            let mut app = App::default();
            match std::env::var("SINCRO_START").as_deref() {
                Ok("settings") => app.view = View::Settings,
                Ok("whisper") => {
                    app.view = View::Settings;
                    app.settings_section = 2;
                }
                Ok("new") => app.reset_new_project(),
                Ok("gemini") => {
                    app.view = View::Settings;
                    app.settings_section = 3;
                }
                Ok("notices") => {
                    app.view = View::Settings;
                    app.settings_section = 2;
                    app.notices_open = true;
                    app.notify(
                        "Descargando modelo small",
                        "Se descarga una sola vez; podés seguir usando la app.",
                        NoticeKind::Info,
                        Some(0.42),
                    );
                    app.notify(
                        "Modelo descargado",
                        "base ya está listo para transcribir.",
                        NoticeKind::Ok,
                        None,
                    );
                }
                Ok("ia") => app.show_gemini = true,
                _ => {}
            }
            let has_files = initial_srt.is_some() || initial_audio.is_some();
            if let Some(path) = initial_srt {
                app.open_srt(path);
            }
            if let Some(audio) = initial_audio {
                app.open_media(audio);
            }
            if has_files {
                app.view = View::Editor;
            }
            Ok(Box::new(app))
        }),
    );
    let _ = std::fs::remove_file(&lock_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_notice_detail_uses_megabytes() {
        assert_eq!(
            download_notice_detail("Descargando modelo… 32 MB"),
            "32 MB descargados"
        );
        assert_eq!(
            download_notice_detail("Descargando modelo…"),
            "Descargando el modelo…"
        );
        assert_eq!(
            download_notice_detail("Transcribiendo con Whisper…"),
            "Transcribiendo con Whisper…"
        );
    }

    #[test]
    fn cue_time_parser_accepts_common_formats() {
        assert_eq!(parse_cue_time_ms("00:00:46,180"), Some(46180));
        assert_eq!(parse_cue_time_ms("00:00:46.180"), Some(46180));
        assert_eq!(parse_cue_time_ms("0:46,18"), Some(46180));
        assert_eq!(parse_cue_time_ms("46,180"), Some(46180));
        assert_eq!(parse_cue_time_ms("1:02:03,4"), Some(3_723_400));
        assert_eq!(parse_cue_time_ms("  "), None);
        assert_eq!(parse_cue_time_ms("abc"), None);
        assert_eq!(parse_cue_time_ms("00:61:00,000"), None);
        assert_eq!(parse_cue_time_ms("00:00:00,12a"), None);
    }

    #[test]
    fn whisper_language_filters_map_to_iso() {
        assert_eq!(whisper_language_iso("es"), Some("es"));
        assert_eq!(whisper_language_iso("en"), Some("en"));
        assert_eq!(whisper_language_iso("pt"), Some("pt"));
        assert_eq!(whisper_language_iso("auto"), None);
        assert_eq!(whisper_language_iso(""), None);
    }

    #[test]
    fn alignment_guide_takes_initial_words_and_caps_length() {
        let srt = SrtFile {
            cues: (0..80)
                .map(|i| SrtCue::new(i + 1, (i as i64) * 1000, (i as i64) * 1000 + 900, "palabra larga de prueba"))
                .collect(),
            path: None,
        };
        let guide = srt_prompt_guide(&srt);
        assert!(guide.starts_with("palabra larga"));
        assert!(guide.len() <= 640);
        assert!(guide.split_whitespace().count() >= 20);
    }

    #[test]
    fn video_preview_quality_maps_to_width_and_fps() {
        assert_eq!(video_preview_params("rapida"), (480, 2.0));
        assert_eq!(video_preview_params("equilibrada"), (640, 4.0));
        assert_eq!(video_preview_params("alta"), (854, 6.0));
        assert_eq!(video_preview_params("otra"), (640, 4.0));
    }

    #[test]
    fn inline_download_fraction_maps_worker_progress() {
        assert_eq!(inline_download_fraction(0.05), 0.0);
        assert!((inline_download_fraction(0.10) - 0.5).abs() < 1e-6);
        assert_eq!(inline_download_fraction(0.15), 1.0);
        assert_eq!(inline_download_fraction(0.8), 1.0);
        assert_eq!(inline_download_fraction(0.0), 0.0);
    }
}
