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
use sincro::domain::edit::{
    add_cue_at, delete_cue, merge_with_next, merge_with_prev, move_cue, paste_cue, resize_cue,
    split_cue,
};
use sincro::domain::srt::{SrtCue, SrtFile, ms_to_timestamp, parse_srt, serialize_srt};
use sincro::domain::vtt::serialize_vtt;
use sincro::gemini::{generate_srt_with_fallback, test_key};
use sincro::player::Player;
use sincro::projects::{
    self, Project, delete_project, format_modified, list_projects, load_project_srt,
};
use sincro::settings::{Settings, load_settings, save_settings};
use sincro::whisper::{DEFAULT_MODEL, ensure_model, transcribe_words};

const ACCENT: Color32 = Color32::from_rgb(124, 108, 246);
const ACCENT_HOVER: Color32 = Color32::from_rgb(147, 133, 255);
const TEXT: Color32 = Color32::from_rgb(238, 241, 248);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const DIM: Color32 = Color32::from_rgb(100, 116, 139);
const WARN: Color32 = Color32::from_rgb(251, 191, 36);
const OK: Color32 = Color32::from_rgb(92, 242, 184);
const BAD: Color32 = Color32::from_rgb(251, 113, 133);
const BORDER: Color32 = Color32::from_rgb(43, 49, 68);
const WAVE_BASE: Color32 = Color32::from_rgb(59, 74, 102);
const WAVE_PLAYED: Color32 = Color32::from_rgb(139, 124, 246);
const PLAYHEAD: Color32 = Color32::from_rgb(251, 113, 133);
const SURFACE_RGB: (u8, u8, u8) = (16, 20, 32);
const SURFACE2_RGB: (u8, u8, u8) = (22, 27, 42);

fn glass(transparent: bool, r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    if transparent {
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    } else {
        Color32::from_rgb(r, g, b)
    }
}

fn surface(transparent: bool) -> Color32 {
    glass(
        transparent,
        SURFACE_RGB.0,
        SURFACE_RGB.1,
        SURFACE_RGB.2,
        215,
    )
}

fn surface2(transparent: bool) -> Color32 {
    glass(
        transparent,
        SURFACE2_RGB.0,
        SURFACE2_RGB.1,
        SURFACE2_RGB.2,
        220,
    )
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
    visuals.panel_fill = glass(transparent, 13, 17, 28, 226);
    visuals.window_fill = glass(transparent, 14, 18, 30, 244);
    visuals.extreme_bg_color = glass(transparent, 10, 13, 22, 230);
    visuals.faint_bg_color = glass(transparent, 20, 25, 38, 200);
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(124, 108, 246, 90);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.hyperlink_color = ACCENT_HOVER;

    let r = CornerRadius::same(9);
    visuals.widgets.inactive.bg_fill = glass(transparent, 23, 28, 43, 210);
    visuals.widgets.inactive.weak_bg_fill = glass(transparent, 23, 28, 43, 210);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = r;
    visuals.widgets.hovered.bg_fill = glass(transparent, 34, 41, 62, 230);
    visuals.widgets.hovered.weak_bg_fill = glass(transparent, 34, 41, 62, 230);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = r;
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = r;
    visuals.widgets.open.bg_fill = glass(transparent, 30, 36, 55, 230);
    visuals.widgets.open.weak_bg_fill = glass(transparent, 30, 36, 55, 230);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.open.corner_radius = r;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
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
    });
}

fn card_frame(transparent: bool) -> egui::Frame {
    egui::Frame::new()
        .fill(glass(
            transparent,
            SURFACE_RGB.0,
            SURFACE_RGB.1,
            SURFACE_RGB.2,
            200,
        ))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::same(14))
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
            .fill(ACCENT)
            .stroke(Stroke::new(1.0, ACCENT_HOVER))
            .corner_radius(CornerRadius::same(9)),
    )
}

fn ghost_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(TEXT))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(9)),
    )
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(9.5).color(DIM).strong());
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
    let height = 196.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let painter = ui.painter_at(rect);

    let dur = duration.max(0.001);
    let span = (view.1 - view.0).max(0.001);
    let inner_left = rect.left() + 4.0;
    let plot_w = (width - 8.0).max(1.0);
    let time_to_x = |t: f64| inner_left + ((t - view.0) / span).clamp(0.0, 1.0) as f32 * plot_w;

    // ---- waveform area (top) ----
    let wave_mid = rect.top() + 56.0;
    let max_half = 46.0;
    painter.line_segment(
        [
            egui::pos2(rect.left(), wave_mid),
            egui::pos2(rect.right(), wave_mid),
        ],
        Stroke::new(1.0, BORDER),
    );

    // selected cue tint behind the wave
    if let Some(c) = cues.iter().find(|c| c.selected) {
        let a = c.start as f64 / 1000.0;
        let b = c.end as f64 / 1000.0;
        if b >= view.0 && a <= view.1 {
            let x1 = time_to_x(a);
            let x2 = time_to_x(b).max(x1 + 2.0);
            let r = egui::Rect::from_min_max(
                egui::pos2(x1, rect.top() + 2.0),
                egui::pos2(x2, wave_mid + max_half + 2.0),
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

    // ---- time ticks (debajo de la banda de la onda) ----
    let tick_y = rect.top() + 112.0;
    let raw = span / 5.0;
    let steps = [
        0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0,
    ];
    let step = steps.iter().copied().find(|s| *s >= raw).unwrap_or(600.0);
    let mut t = (view.0 / step).ceil() * step;
    while t <= view.1 + 1e-6 {
        let x = time_to_x(t);
        painter.line_segment(
            [egui::pos2(x, tick_y), egui::pos2(x, tick_y + 10.0)],
            Stroke::new(1.0, Color32::from_rgb(35, 40, 56)),
        );
        let label = if step < 1.0 {
            format!("{:.1}s", t)
        } else {
            format!("{:.0}:{:02}", (t / 60.0) as i64, (t % 60.0) as i32)
        };
        painter.text(
            egui::pos2(x, tick_y + 12.0),
            Align2::CENTER_TOP,
            label,
            FontId::monospace(10.0),
            DIM,
        );
        t += step;
    }

    // ---- bloques de cues: ocupan toda la banda de la onda (la onda queda fija) ----
    let lane_top = rect.top() + 4.0;
    let lane_bottom = rect.top() + 106.0;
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
        if block.width() > 18.0 {
            let clipped = painter.with_clip_rect(block.shrink(1.0));
            clipped.text(
                egui::pos2(block.left() + 5.0, block.center().y),
                Align2::LEFT_CENTER,
                &cue.text,
                FontId::proportional(11.0),
                text_color,
            );
        }
        blocks.push((cue.idx, block));
    }
    if blocks.is_empty() && !cues.is_empty() {
        painter.text(
            lane.center(),
            Align2::CENTER_CENTER,
            "Sin subtítulos en la vista — reducí el zoom",
            FontId::proportional(10.0),
            DIM,
        );
    }

    // ---- hint de la línea de tiempo ----
    painter.text(
        egui::pos2(rect.right() - 4.0, rect.bottom() - 4.0),
        Align2::RIGHT_BOTTOM,
        "arrastrar los bloques mueve el cue · la onda queda fija",
        FontId::proportional(10.0),
        DIM,
    );

    // ---- playhead over both lanes ----
    if pos >= view.0 && pos <= view.1 {
        let px = time_to_x(pos);
        painter.line_segment(
            [egui::pos2(px, rect.top()), egui::pos2(px, lane_bottom)],
            Stroke::new(2.0, PLAYHEAD),
        );
        let pill = egui::Rect::from_center_size(
            egui::pos2(
                px.clamp(rect.left() + 36.0, rect.right() - 36.0),
                rect.top() + 12.0,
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
                let edge = 7.0;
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

    if response.drag_stopped() {
        if drag.is_some() {
            drag_finished = true;
        }
        *drag = None;
    }

    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        if let Some((idx, _)) = blocks.iter().find(|(_, r)| r.contains(p)) {
            select_cue = Some(*idx);
        } else {
            seek_to = Some(time_at_x(p.x));
        }
    }
    TimelineHits {
        response,
        seek_to,
        select_cue,
        drag_started,
        drag_finished,
        drag_edit,
    }
}

enum Msg {
    Progress(f32, String),
    Done(Box<Result<(SrtFile, AlignStats), String>>),
    AudioLoaded(Box<Result<(Vec<f32>, Vec<f32>), String>>),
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
enum View {
    Editor,
    Projects,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjFilter {
    All,
    Aligned,
    Unaligned,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DateFilter {
    Any,
    Today,
    Week,
    Month,
    Older,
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
    view: View,
    show_gemini: bool,
    gemini_lyrics: String,
    gemini_busy: bool,
    gemini_rx: Option<Receiver<Result<String, String>>>,
    separate_vocals: bool,
    has_demucs: bool,
    speed: f64,
    volume: f32,
    muted: bool,
    projects: Vec<Project>,
    project: Option<Project>,
    rename_target: Option<String>,
    rename_buffer: String,
    confirm_delete: Option<String>,
    clipboard_cue: Option<SrtCue>,
    video: Option<PathBuf>,
    video_frames: Vec<(f64, PathBuf)>,
    video_texture: Option<(usize, egui::TextureHandle)>,
    video_rx: Option<Receiver<Result<Vec<PathBuf>, String>>>,
    video_error: Option<String>,
    drag: Option<DragOp>,
    test_rx: Option<Receiver<Result<String, String>>>,
    proj_search: String,
    proj_filter: ProjFilter,
    proj_date: DateFilter,
    focus_search: bool,
    show_new_project: bool,
    new_srt: Option<PathBuf>,
    new_media: Option<PathBuf>,
    new_name: String,
    new_align: bool,
}

impl Default for App {
    fn default() -> Self {
        let settings = load_settings();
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
            view: View::Projects,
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
            volume: 0.9,
            muted: false,
            projects: list_projects(),
            project: None,
            rename_target: None,
            rename_buffer: String::new(),
            confirm_delete: None,
            clipboard_cue: None,
            video: None,
            video_frames: Vec::new(),
            video_texture: None,
            video_rx: None,
            video_error: None,
            drag: None,
            test_rx: None,
            proj_search: String::new(),
            proj_filter: ProjFilter::All,
            proj_date: DateFilter::Any,
            focus_search: false,
            show_new_project: false,
            new_srt: None,
            new_media: None,
            new_name: String::new(),
            new_align: true,
        }
    }
}

impl App {
    fn settings_page(&mut self, ui: &mut egui::Ui, transparent: bool) {
        ui.horizontal(|ui| {
            if ghost_button(ui, "← Volver").clicked() {
                self.view = if self.srt.is_some() {
                    View::Editor
                } else {
                    View::Projects
                };
            }
            ui.label(RichText::new("Configuración").font(bold(15.5)).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(RichText::new("Guardar ajustes").strong()).fill(ACCENT))
                    .clicked()
                {
                    match save_settings(&self.settings) {
                        Ok(()) => self.status = "Ajustes guardados".to_string(),
                        Err(err) => self.status = err,
                    }
                }
            });
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Apariencia").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.settings.transparent_window,
                    "Ventana translúcida (efecto glass en toda la app)",
                );
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Whisper").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Modelo: {}",
                        std::env::var("SINCRO_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string())
                    ))
                    .size(11.5)
                    .color(MUTED),
                );
                ui.label(
                    RichText::new(
                        "Se descarga automáticamente en la carpeta de datos si falta; se puede cambiar con la variable SINCRO_MODEL.",
                    )
                    .size(10.5)
                    .color(DIM),
                );
                ui.add_space(4.0);
                let resp = ui.add_enabled(
                    self.has_demucs,
                    egui::Checkbox::new(
                        &mut self.separate_vocals,
                        "Separar voz antes de transcribir (Demucs)",
                    ),
                );
                if !self.has_demucs {
                    resp.on_hover_text("Requiere Demucs instalado (pip install demucs)");
                } else {
                    resp.on_hover_text(
                        "Separa la voz del instrumental con Demucs antes de transcribir (más lento)",
                    );
                }
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Gemini").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.label(RichText::new("Gemini API key").size(11.0).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.gemini_api_key)
                        .password(true)
                        .desired_width(f32::INFINITY)
                        .hint_text("AIza…"),
                );
                ui.add_space(6.0);
                ui.label(RichText::new("Modelo").size(11.0).color(MUTED));
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("gemini-model")
                        .selected_text(self.settings.gemini_model.clone())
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
                    if ui
                        .button("Probar key")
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
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Prompt de Gemini (usá {lyrics} donde va la letra; vacío = por defecto)",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut self.settings.gemini_prompt)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text(sincro::gemini::DEFAULT_PROMPT),
                );
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Reproductor").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Velocidad").size(11.5).color(MUTED));
                    let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
                    if ghost_button(ui, &format!("{:.2}×", self.speed)).clicked() {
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
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Volumen").size(11.5).color(MUTED));
                    let before = self.volume;
                    ui.add_sized(
                        [140.0, 18.0],
                        egui::Slider::new(&mut self.volume, 0.0..=1.0),
                    );
                    if (self.volume - before).abs() > f32::EPSILON {
                        if self.muted && self.volume > 0.0 {
                            self.muted = false;
                        }
                        self.apply_volume();
                    }
                });
                ui.checkbox(
                    &mut self.loop_enabled,
                    "Loop del subtítulo seleccionado",
                );
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Proyectos y datos").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Carpeta de datos: ~/.local/share/sincro/")
                        .size(11.0)
                        .monospace()
                        .color(MUTED),
                );
                ui.add_space(4.0);
                if ui.button("Ver proyectos").clicked() {
                    self.view = View::Projects;
                }
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Atajos").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                for (k, v) in [
                    ("Reproducir / pausar", "Espacio"),
                    ("Cue anterior / siguiente", "↑ ↓"),
                    ("Loop del cue", "L"),
                    ("Agregar / partir", "N"),
                    ("Borrar cue", "Supr"),
                    ("Deshacer / rehacer", "Ctrl+Z / Ctrl+Y"),
                    ("Copiar / pegar", "Ctrl+C / Ctrl+V"),
                    ("Guardar", "Ctrl+S"),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(k).size(11.5).color(MUTED));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(v).size(10.5).monospace().color(DIM));
                        });
                    });
                }
            });
            ui.add_space(8.0);

            card_frame(transparent).show(ui, |ui| {
                ui.label(RichText::new("Acerca de Sincro").font(bold(13.0)).color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "v0.1.0 — alineador de subtítulos nativo en Rust + egui + whisper-rs. Vista previa de video con ffmpeg (opcional) y separación vocal con Demucs (opcional).",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
            });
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
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Elegí el SRT y el audio o video")
            .add_filter(
                "SRT y audio/video",
                &[
                    "srt", "mp4", "mkv", "webm", "mov", "avi", "mp3", "wav", "flac", "ogg", "m4a",
                ],
            )
            .pick_files()
        {
            self.classify_new_files(&paths);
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

    fn projects_page(&mut self, ui: &mut egui::Ui, transparent: bool) {
        // ---- cabecera ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("Proyectos").font(bold(22.0)).color(TEXT));
            ui.label(
                RichText::new(format!("{} guardados", self.projects.len()))
                    .size(11.5)
                    .color(DIM),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, "＋ Nuevo proyecto").clicked() {
                    self.reset_new_project();
                }
                if ghost_button(ui, "⚙ Configuración").clicked() {
                    self.view = View::Settings;
                }
            });
        });
        ui.add_space(8.0);

        // ---- búsqueda y filtros ----
        ui.horizontal(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.proj_search)
                    .hint_text("🔍  Buscar proyecto, archivo o ruta…  (Ctrl+K)")
                    .desired_width(340.0),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            egui::ComboBox::from_id_salt("proj-date")
                .selected_text(match self.proj_date {
                    DateFilter::Any => "Cualquier fecha",
                    DateFilter::Today => "Hoy",
                    DateFilter::Week => "Esta semana",
                    DateFilter::Month => "Este mes",
                    DateFilter::Older => "Más de un mes",
                })
                .show_ui(ui, |ui| {
                    for (d, label) in [
                        (DateFilter::Any, "Cualquier fecha"),
                        (DateFilter::Today, "Hoy"),
                        (DateFilter::Week, "Esta semana"),
                        (DateFilter::Month, "Este mes"),
                        (DateFilter::Older, "Más de un mes"),
                    ] {
                        if ui.selectable_label(self.proj_date == d, label).clicked() {
                            self.proj_date = d;
                        }
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (f, label, count) in [
                    (ProjFilter::All, "Todos", self.projects.len()),
                    (
                        ProjFilter::Aligned,
                        "Alineados",
                        self.projects.iter().filter(|p| p.aligned).count(),
                    ),
                    (
                        ProjFilter::Unaligned,
                        "Sin alinear",
                        self.projects.iter().filter(|p| !p.aligned).count(),
                    ),
                ] {
                    let active = self.proj_filter == f;
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(format!("{label} {count}"))
                                .size(11.5)
                                .color(if active { TEXT } else { MUTED }),
                        )
                        .fill(if active {
                            Color32::from_rgba_unmultiplied(124, 108, 246, 44)
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(if active {
                            Stroke::new(1.0, Color32::from_rgba_unmultiplied(124, 108, 246, 140))
                        } else {
                            Stroke::new(1.0, BORDER)
                        }),
                    );
                    if resp.clicked() {
                        self.proj_filter = f;
                    }
                }
            });
        });
        ui.add_space(8.0);

        // ---- barra de drag & drop ----
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(124, 108, 246, 18))
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(147, 133, 255, 90),
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "⬇  También podés arrastrar tu .srt, audio o video desde el explorador a esta ventana",
                    )
                    .size(11.5)
                    .color(MUTED),
                );
            });
        ui.add_space(10.0);

        // ---- filtro en memoria ----
        let q = self.proj_search.trim().to_lowercase();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filtered: Vec<Project> = self
            .projects
            .iter()
            .filter(|p| {
                let okq = q.is_empty() || {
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
                let okf = match self.proj_filter {
                    ProjFilter::All => true,
                    ProjFilter::Aligned => p.aligned,
                    ProjFilter::Unaligned => !p.aligned,
                };
                let age = now.saturating_sub(p.modified);
                let okd = match self.proj_date {
                    DateFilter::Any => true,
                    DateFilter::Today => age < 86_400,
                    DateFilter::Week => age < 7 * 86_400,
                    DateFilter::Month => age < 30 * 86_400,
                    DateFilter::Older => age >= 30 * 86_400,
                };
                okq && okf && okd
            })
            .cloned()
            .collect();

        let mut action: Option<ProjAction> = None;
        let mut open_new = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            if self.projects.is_empty() {
                ui.label(
                    RichText::new(
                        "Todavía no hay proyectos guardados. Creá uno con «＋ Nuevo proyecto» o arrastrá un SRT y su audio/video.",
                    )
                    .size(12.0)
                    .color(DIM),
                );
                ui.add_space(8.0);
            } else if filtered.is_empty() {
                ui.label(
                    RichText::new("Ningún proyecto coincide con la búsqueda o los filtros.")
                        .size(12.0)
                        .color(DIM),
                );
                ui.add_space(8.0);
            }
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
            let card_w = ((ui.available_width() - 36.0) / 4.0).max(190.0);
            ui.horizontal_wrapped(|ui| {
                // ---- tarjeta «Nuevo proyecto» ----
                let (nrect, nresp) =
                    ui.allocate_exact_size(egui::vec2(card_w, 172.0), Sense::click());
                let np = ui.painter_at(nrect);
                np.rect_filled(
                    nrect,
                    CornerRadius::same(14),
                    Color32::from_rgba_unmultiplied(124, 108, 246, 22),
                );
                dashed_rect(
                    &np,
                    nrect.shrink(1.0),
                    Color32::from_rgba_unmultiplied(147, 133, 255, 120),
                );
                np.circle_filled(egui::pos2(nrect.center().x, nrect.top() + 62.0), 19.0, ACCENT);
                np.text(
                    egui::pos2(nrect.center().x, nrect.top() + 62.0),
                    Align2::CENTER_CENTER,
                    "＋",
                    FontId::proportional(18.0),
                    Color32::WHITE,
                );
                np.text(
                    egui::pos2(nrect.center().x, nrect.top() + 104.0),
                    Align2::CENTER_CENTER,
                    "Nuevo proyecto",
                    bold(12.5),
                    TEXT,
                );
                np.text(
                    egui::pos2(nrect.center().x, nrect.top() + 124.0),
                    Align2::CENTER_CENTER,
                    "SRT + audio o video →",
                    FontId::proportional(10.0),
                    DIM,
                );
                if nresp.clicked() {
                    open_new = true;
                }

                // ---- tarjetas de proyectos ----
                for p in &filtered {
                    let active = self.project.as_ref().is_some_and(|c| c.id == p.id);
                    let mut card_action: Option<ProjAction> = None;
                    let card_inner = ui.allocate_ui_with_layout(
                        egui::vec2(card_w, 176.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::Frame::new()
                                .fill(surface(transparent))
                                .stroke(Stroke::new(
                                    1.0,
                                    if active {
                                        Color32::from_rgba_unmultiplied(124, 108, 246, 170)
                                    } else {
                                        BORDER
                                    },
                                ))
                                .corner_radius(CornerRadius::same(14))
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(card_w - 20.0);
                                    // miniatura
                                    let (thumb, _) = ui.allocate_exact_size(
                                        egui::vec2(card_w - 20.0, 78.0),
                                        Sense::hover(),
                                    );
                                    let painter = ui.painter_at(thumb);
                                    let h = p.id.bytes().fold(0u32, |a, b| {
                                        a.wrapping_mul(31).wrapping_add(b as u32)
                                    });
                                    let tint = match h % 4 {
                                        0 => Color32::from_rgb(42, 35, 80),
                                        1 => Color32::from_rgb(18, 60, 58),
                                        2 => Color32::from_rgb(58, 33, 64),
                                        _ => Color32::from_rgb(31, 48, 80),
                                    };
                                    painter.rect_filled(thumb, CornerRadius::same(9), tint);
                                    if p.aligned {
                                        painter.circle_filled(
                                            egui::pos2(thumb.right() - 12.0, thumb.top() + 12.0),
                                            4.0,
                                            OK,
                                        );
                                    }
                                    painter.circle_filled(
                                        thumb.center(),
                                        14.0,
                                        Color32::from_black_alpha(120),
                                    );
                                    painter.text(
                                        thumb.center(),
                                        Align2::CENTER_CENTER,
                                        "▶",
                                        FontId::proportional(12.0),
                                        Color32::WHITE,
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&p.name).font(bold(13.0)).color(TEXT),
                                        )
                                        .truncate(),
                                    );
                                    ui.horizontal(|ui| {
                                        if p.aligned {
                                            pill(
                                                ui,
                                                "● alineado",
                                                OK,
                                                Color32::from_rgba_unmultiplied(92, 242, 184, 28),
                                            );
                                        } else {
                                            pill(
                                                ui,
                                                "● sin alinear",
                                                WARN,
                                                Color32::from_rgba_unmultiplied(251, 191, 36, 26),
                                            );
                                        }
                                        ui.label(
                                            RichText::new(format_modified(p.modified))
                                                .size(10.0)
                                                .color(DIM),
                                        );
                                    });
                                    let mut files = String::new();
                                    if let Some(s) = &p.srt_source {
                                        files.push_str(
                                            Path::new(s)
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or(""),
                                        );
                                    }
                                    let media = p.video.clone().or_else(|| p.audio.clone());
                                    if let Some(m) = &media {
                                        if !files.is_empty() {
                                            files.push_str(" · ");
                                        }
                                        files.push_str(
                                            Path::new(m)
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or(""),
                                        );
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(files).size(10.0).monospace().color(DIM),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_space(1.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Abrir →")
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(147, 133, 255)),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        )
                                        .clicked()
                                    {
                                        card_action = Some(ProjAction::Open(p.clone()));
                                    }
                                    if self.confirm_delete.as_deref() == Some(p.id.as_str()) {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("¿Borrar?").size(11.0).color(WARN),
                                            );
                                            if ui.button("Sí").clicked() {
                                                card_action =
                                                    Some(ProjAction::Delete(p.id.clone()));
                                            }
                                            if ui.button("No").clicked() {
                                                card_action = Some(ProjAction::CancelDelete);
                                            }
                                        });
                                    }
                                    if self.rename_target.as_deref() == Some(p.id.as_str()) {
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.rename_buffer,
                                                )
                                                .desired_width(100.0),
                                            );
                                            if ui.button("Guardar").clicked() {
                                                card_action =
                                                    Some(ProjAction::RenameDone(p.clone()));
                                            }
                                            if ui.button("X").clicked() {
                                                card_action = Some(ProjAction::CancelRename);
                                            }
                                        });
                                    }
                                })
                        },
                    );
                    let resp = card_inner.response.interact(Sense::click());
                    resp.context_menu(|ui| {
                        if ui.button("Abrir").clicked() {
                            card_action = Some(ProjAction::Open(p.clone()));
                            ui.close();
                        }
                        if ui.button("Renombrar").clicked() {
                            card_action =
                                Some(ProjAction::StartRename(p.id.clone(), p.name.clone()));
                            ui.close();
                        }
                        if ui.button("Borrar").clicked() {
                            card_action = Some(ProjAction::AskDelete(p.id.clone()));
                            ui.close();
                        }
                    });
                    if let Some(a) = card_action {
                        action = Some(a);
                    }
                }
            });
        });
        if open_new {
            self.reset_new_project();
        }
        self.apply_proj_action(action);
    }

    fn apply_proj_action(&mut self, action: Option<ProjAction>) {
        match action {
            Some(ProjAction::Open(p)) => {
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
                    if let Some(audio) = &p.audio {
                        if Path::new(audio).exists() {
                            self.open_audio(PathBuf::from(audio));
                        }
                    }
                    if let Some(video) = &p.video {
                        if Path::new(video).exists() {
                            self.video = Some(PathBuf::from(video));
                            self.start_video_frames(PathBuf::from(video));
                        }
                    }
                    self.status = format!("Proyecto abierto: {}", p.name);
                }
                Err(err) => self.status = format!("El proyecto tiene un SRT inválido: {err}"),
            },
            Err(err) => self.status = err,
        }
    }

    fn start_video_frames(&mut self, path: PathBuf) {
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
        let (tx, rx) = channel();
        self.video_rx = Some(rx);
        self.status = "Extrayendo cuadros del video con ffmpeg…".to_string();
        std::thread::spawn(move || {
            let result = (|| -> Result<Vec<PathBuf>, String> {
                let status = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-y", "-i"])
                    .arg(&path)
                    .args(["-vf", "fps=2,scale=480:-2", "-q:v", "4"])
                    .arg(dir.join("f_%05d.jpg"))
                    .status()
                    .map_err(|e| format!("no se pudo ejecutar ffmpeg: {e}"))?;
                if !status.success() {
                    return Err("ffmpeg no pudo extraer los cuadros del video".to_string());
                }
                let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                    .map_err(|e| e.to_string())?
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jpg"))
                    .collect();
                files.sort();
                if files.is_empty() {
                    return Err("no se generaron cuadros del video".to_string());
                }
                Ok(files)
            })();
            let _ = tx.send(result);
        });
    }

    fn apply_volume(&self) {
        if let Some(p) = &self.player {
            p.set_volume(if self.muted { 0.0 } else { self.volume });
        }
    }

    fn open_media(&mut self, path: PathBuf) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        let is_video = matches!(ext.as_str(), "mp4" | "mkv" | "webm" | "mov" | "avi");
        if is_video {
            self.video = Some(path.clone());
            self.start_video_frames(path.clone());
        } else {
            self.video = None;
            self.video_frames.clear();
            self.video_texture = None;
        }
        self.open_audio(path);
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
                    self.attach_project_for_source();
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
        let samples = Arc::new(samples);
        self.local_pos = 0.0;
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
                    None,
                )?;
                if whisper_words.is_empty() {
                    send(
                        0.64,
                        "Transcripción vacía — reintentando guiado por el texto del SRT…",
                    );
                    let lyrics = srt
                        .cues
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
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
                        Some(&lyrics),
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
                Ok(result) => match result {
                    Ok(files) => {
                        self.video_error = None;
                        self.video_frames = files
                            .into_iter()
                            .enumerate()
                            .map(|(i, p)| (i as f64 / 2.0, p))
                            .collect();
                        self.status = format!("Video listo: {} cuadros", self.video_frames.len());
                    }
                    Err(err) => {
                        self.video_error = Some(err.clone());
                        self.status = format!("Vista previa de video: {err}");
                    }
                },
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.video_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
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
                            self.save_project_now();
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

        // Load the video frame for the current playhead position.
        if !self.video_frames.is_empty() {
            let pos = self.playhead();
            let idx = ((pos * 2.0).floor() as usize).min(self.video_frames.len() - 1);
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
                    egui::Key::N => self.add_cue_here(),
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

        let transparent = self.settings.transparent_window;

        // ---------------- Custom title bar ----------------
        egui::Panel::top("titlebar")
            .frame(
                egui::Frame::new()
                    .fill(surface(transparent))
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    draw_logo(ui, 22.0);
                    ui.add_space(4.0);
                    ui.label(RichText::new("Sincro").font(bold(15.5)).color(TEXT));
                    pill(ui, "v0.1", MUTED, glass(transparent, 24, 29, 45, 210));
                    ui.add_space(6.0);
                    if let Some(proj) = &self.project {
                        pill(
                            ui,
                            &proj.name,
                            Color32::from_rgb(199, 210, 254),
                            Color32::from_rgba_unmultiplied(124, 108, 246, 44),
                        );
                    }
                    ui.add_space(6.0);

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

        // ---------------- Bottom status ----------------
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 13, 17, 28, 222))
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
                    ui.label(RichText::new("●").size(8.0).color(if self.running() {
                        WARN
                    } else if self.srt.is_some() {
                        OK
                    } else {
                        DIM
                    }));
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
        let mut do_add_here = false;
        let mut do_merge_prev = false;
        let mut do_copy = false;
        let mut do_paste = false;
        if self.view == View::Editor && self.srt.is_some() {
            egui::Panel::right("inspector")
                .resizable(false)
                .exact_size(280.0)
                .frame(
                    egui::Frame::new()
                        .fill(glass(transparent, 12, 16, 26, 214))
                        .inner_margin(egui::Margin::symmetric(14, 14)),
                )
                .show(ui, |ui| {
                    section_label(ui, "INSPECTOR · SUBTÍTULO SELECCIONADO");
                    ui.add_space(6.0);
                    if let Some(i) = self.selected
                        && let Some(srt) = &self.srt
                        && let Some(cue) = srt.cues.get(i)
                    {
                        egui::Frame::new()
                            .fill(surface(transparent))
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
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button("＋ Nuevo (N)")
                                .on_hover_text(
                                    "Agrega un subtítulo en el cabezal (parte si ya hay uno)",
                                )
                                .clicked()
                            {
                                do_add_here = true;
                            }
                            if ui
                                .button("Fusionar ↑")
                                .on_hover_text("Une con el subtítulo anterior")
                                .clicked()
                            {
                                do_merge_prev = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button("Copiar")
                                .on_hover_text("Ctrl+C — copia el subtítulo")
                                .clicked()
                            {
                                do_copy = true;
                            }
                            ui.add_enabled_ui(self.clipboard_cue.is_some(), |ui| {
                                if ui
                                    .button("Pegar en cabezal")
                                    .on_hover_text("Ctrl+V — pega el subtítulo copiado")
                                    .clicked()
                                {
                                    do_paste = true;
                                }
                            });
                        });
                    } else {
                        ui.label(
                            RichText::new("Elegí un subtítulo de la lista")
                                .size(12.0)
                                .color(DIM),
                        );
                    }

                    ui.add_space(14.0);
                    section_label(ui, "RESUMEN DE ALINEACIÓN");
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

        // ---------------- Central panel ----------------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(glass(transparent, 7, 10, 20, 190))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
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
                            ui.label(RichText::new("Sincro").font(bold(42.0)).color(TEXT));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Alineá tus subtítulos con el audio o video. Nativo, rápido, sin navegador.")
                                    .size(14.0)
                                    .color(MUTED),
                            );
                            ui.add_space(20.0);
                            ui.horizontal(|ui| {
                                ui.add_space((ui.available_width() - 380.0).max(0.0) / 2.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("  Abrir .SRT  ").size(15.0).strong(),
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
                                    .color(DIM),
                            );
                            if !self.projects.is_empty() {
                                ui.add_space(24.0);
                                ui.label(RichText::new("PROYECTOS").size(10.0).color(DIM).strong());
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
                ui.horizontal(|ui| {
                    if ghost_button(ui, "← Proyectos")
                        .on_hover_text("Volver a la lista de proyectos (se guarda solo)")
                        .clicked()
                    {
                        self.view = View::Projects;
                    }
                    ui.label(RichText::new("Editor").font(bold(15.5)).color(TEXT));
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
                    if let Some(st) = &self.stats {
                        ui.label(
                            RichText::new(format!(
                                "{} palabras · {} emparejadas · {} sin emparejar",
                                st.total_words, st.matched_words, st.missed_words
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("⚙")
                            .on_hover_text("Configuración")
                            .clicked()
                        {
                            self.view = View::Settings;
                        }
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
                        ui.add_enabled_ui(
                            self.srt.is_some() && self.audio.is_some() && !self.running(),
                            |ui| {
                                if primary_button(ui, "Alinear con Whisper")
                                    .on_hover_text(
                                        "Transcribe el audio con Whisper y reajusta los tiempos del SRT",
                                    )
                                    .clicked()
                                {
                                    self.start_alignment();
                                }
                            },
                        );
                        ui.menu_button("Abrir", |ui| {
                            if ui.button("Subtítulos (.srt)").clicked() {
                                ui.close();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Subtítulos SRT", &["srt"])
                                    .pick_file()
                                {
                                    self.open_srt(path);
                                }
                            }
                            if ui.button("Audio (wav, mp3, flac, ogg, m4a)").clicked() {
                                ui.close();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Audio", &["wav", "mp3", "flac", "ogg", "m4a"])
                                    .pick_file()
                                {
                                    self.open_media(path);
                                }
                            }
                            if ui.button("Video (mp4, mkv, webm, mov, avi)").clicked() {
                                ui.close();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Video", &["mp4", "mkv", "webm", "mov", "avi"])
                                    .pick_file()
                                {
                                    self.open_media(path);
                                }
                            }
                        });
                    });
                });
                ui.add_space(6.0);

                let pos = self.playhead();
                let active_text = {
                    let p = pos * 1000.0;
                    self.srt.as_ref().and_then(|s| {
                        s.cues
                            .iter()
                            .find(|c| p >= c.start_ms as f64 && p <= c.end_ms as f64)
                            .map(|c| c.text.clone())
                    })
                };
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
                let row_h = (full_h - 24.0 - 220.0).clamp(220.0, 620.0);

                ui.horizontal_top(|ui| {
                    // ---- panel izquierdo: proyecto + archivos + atajos ----
                    let left_w = 196.0;
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_w, full_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(left_w);
                            section_label(ui, "PROYECTO");
                            ui.add_space(2.0);
                            egui::Frame::new()
                                .fill(surface(transparent))
                                .stroke(Stroke::new(1.0, BORDER))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.vertical(|ui| {
                                        let name = self
                                            .project
                                            .as_ref()
                                            .map(|p| p.name.clone())
                                            .unwrap_or_else(|| "Sin proyecto".to_string());
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name).font(bold(12.5)).color(TEXT),
                                            )
                                            .truncate(),
                                        );
                                        ui.label(
                                            RichText::new("~/.local/share/sincro/")
                                                .size(9.5)
                                                .monospace()
                                                .color(DIM),
                                        );
                                    });
                                });
                            ui.add_space(12.0);
                            section_label(ui, "ARCHIVOS DEL PROYECTO");
                            ui.add_space(2.0);
                            for (ext, path) in [
                                ("SRT", self.srt_source.clone()),
                                ("AUD", self.audio.clone()),
                                ("VID", self.video.clone()),
                            ] {
                                if let Some(p) = path {
                                    let name = p
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("")
                                        .to_string();
                                    ui.horizontal(|ui| {
                                        egui::Frame::new()
                                            .fill(surface2(transparent))
                                            .corner_radius(CornerRadius::same(5))
                                            .inner_margin(egui::Margin::symmetric(4, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(ext)
                                                        .size(8.5)
                                                        .color(MUTED)
                                                        .strong(),
                                                );
                                            });
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name).size(10.5).color(TEXT),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    ui.add_space(3.0);
                                }
                            }
                            ui.add_space(10.0);
                            section_label(ui, "ATAJOS");
                            ui.add_space(2.0);
                            for (k, v) in [
                                ("Reproducir / pausar", "Espacio"),
                                ("Cue anterior / siguiente", "↑ ↓"),
                                ("Loop del cue", "L"),
                                ("Agregar / partir", "N"),
                                ("Borrar cue", "Supr"),
                                ("Guardar", "Ctrl+S"),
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
                        },
                    );

                    ui.add_space(12.0);

                    // ---- centro: reproductor | subtítulos  y  línea de tiempo abajo ----
                    let center_w = ui.available_width();
                    let col_w = ((center_w - 10.0) / 2.0).max(200.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(center_w, full_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(center_w);
                            ui.horizontal_top(|ui| {
                                // ---- reproductor ----
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col_w, row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(col_w);
                                        card_frame(transparent).show(ui, |ui| {
                                            ui.set_min_width(col_w - 26.0);
                                            ui.set_max_width(col_w - 26.0);
                                            let screen_h = (row_h - 168.0).max(110.0);
                                            let (rect, _) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width(), screen_h),
                                                Sense::hover(),
                                            );
                                            let painter = ui.painter_at(rect);
                                            painter.rect_filled(
                                                rect,
                                                CornerRadius::same(12),
                                                Color32::from_rgb(15, 21, 38),
                                            );
                                            painter.rect_stroke(
                                                rect,
                                                CornerRadius::same(12),
                                                Stroke::new(1.0, BORDER),
                                                egui::StrokeKind::Inside,
                                            );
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
                                                    DIM,
                                                );
                                            }
                                            if let Some(v) = &self.video {
                                                let name = v
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("")
                                                    .to_string();
                                                painter.text(
                                                    egui::pos2(rect.left() + 10.0, rect.top() + 10.0),
                                                    Align2::LEFT_TOP,
                                                    format!("VIDEO · {name}"),
                                                    FontId::proportional(9.5),
                                                    Color32::from_rgba_unmultiplied(
                                                        238, 241, 248, 170,
                                                    ),
                                                );
                                                painter.text(
                                                    egui::pos2(
                                                        rect.right() - 10.0,
                                                        rect.top() + 10.0,
                                                    ),
                                                    Align2::RIGHT_TOP,
                                                    ms_to_timestamp((pos * 1000.0) as i64),
                                                    FontId::monospace(10.0),
                                                    Color32::from_rgb(254, 205, 211),
                                                );
                                            }
                                            if let Some(text) = &active_text {
                                                let bar = egui::Rect::from_min_max(
                                                    egui::pos2(
                                                        rect.left() + rect.width() * 0.07,
                                                        rect.bottom() - 46.0,
                                                    ),
                                                    egui::pos2(
                                                        rect.right() - rect.width() * 0.07,
                                                        rect.bottom() - 12.0,
                                                    ),
                                                );
                                                painter.rect_filled(
                                                    bar,
                                                    CornerRadius::same(8),
                                                    Color32::from_black_alpha(180),
                                                );
                                                let clipped = painter.with_clip_rect(bar.shrink(4.0));
                                                clipped.text(
                                                    bar.center(),
                                                    Align2::CENTER_CENTER,
                                                    text,
                                                    FontId::proportional(15.0),
                                                    Color32::WHITE,
                                                );
                                            } else {
                                                painter.text(
                                                    rect.center(),
                                                    Align2::CENTER_CENTER,
                                                    "▶",
                                                    FontId::proportional(30.0),
                                                    Color32::from_rgba_unmultiplied(
                                                        238, 241, 248, 72,
                                                    ),
                                                );
                                            }

                                            ui.add_space(7.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("AHORA")
                                                        .size(9.0)
                                                        .color(DIM)
                                                        .strong(),
                                                );
                                                match &active_text {
                                                    Some(text) => {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(text)
                                                                    .font(bold(15.0))
                                                                    .color(TEXT),
                                                            )
                                                            .truncate(),
                                                        );
                                                    }
                                                    None => {
                                                        ui.label(
                                                            RichText::new("—").size(13.0).color(DIM),
                                                        );
                                                    }
                                                }
                                            });
                                            ui.add_space(6.0);

                                            let cue = self.selected.and_then(|i| {
                                                self.srt
                                                    .as_ref()
                                                    .and_then(|s| s.cues.get(i).cloned())
                                            });
                                            ui.horizontal(|ui| {
                                                let tile_w =
                                                    ((ui.available_width() - 8.0) / 2.0).max(110.0);
                                                egui::Frame::new()
                                                    .fill(glass(transparent, 10, 13, 22, 140))
                                                    .stroke(Stroke::new(1.0, BORDER))
                                                    .corner_radius(CornerRadius::same(10))
                                                    .inner_margin(egui::Margin::symmetric(9, 6))
                                                    .show(ui, |ui| {
                                                        ui.set_width(tile_w - 18.0);
                                                        section_label(ui, "SRT ORIGINAL");
                                                        ui.label(
                                                            RichText::new(
                                                                cue.as_ref()
                                                                    .map(|c| ms_to_timestamp(c.start_ms))
                                                                    .unwrap_or_else(|| "—".to_string()),
                                                            )
                                                            .size(13.0)
                                                            .monospace()
                                                            .color(TEXT),
                                                        );
                                                    });
                                                egui::Frame::new()
                                                    .fill(Color32::from_rgba_unmultiplied(
                                                        124, 108, 246, 26,
                                                    ))
                                                    .stroke(Stroke::new(
                                                        1.0,
                                                        Color32::from_rgba_unmultiplied(
                                                            124, 108, 246, 128,
                                                        ),
                                                    ))
                                                    .corner_radius(CornerRadius::same(10))
                                                    .inner_margin(egui::Margin::symmetric(9, 6))
                                                    .show(ui, |ui| {
                                                        ui.set_width(tile_w - 18.0);
                                                        section_label(ui, "ALINEADO");
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(
                                                                    cue.as_ref()
                                                                        .map(|c| ms_to_timestamp(c.end_ms))
                                                                        .unwrap_or_else(|| "—".to_string()),
                                                                )
                                                                .size(13.0)
                                                                .monospace()
                                                                .color(TEXT),
                                                            );
                                                            if let Some(c) = &cue {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "{} ms",
                                                                        c.duration_ms()
                                                                    ))
                                                                    .size(10.0)
                                                                    .color(OK),
                                                                );
                                                            }
                                                        });
                                                    });
                                            });
                                            ui.add_space(6.0);

                                            ui.horizontal(|ui| {
                                                let has_audio = self.player.is_some();
                                                ui.add_enabled_ui(has_audio, |ui| {
                                                    if ghost_button(ui, "« 2 s").clicked() {
                                                        self.seek(pos - 2.0);
                                                    }
                                                    let label = if self.is_playing() {
                                                        "⏸ Pausar"
                                                    } else {
                                                        "▶ Reproducir"
                                                    };
                                                    if primary_button(ui, label)
                                                        .on_hover_text("Espacio")
                                                        .clicked()
                                                    {
                                                        self.toggle_play();
                                                    }
                                                    if ghost_button(ui, "2 s »").clicked() {
                                                        self.seek(pos + 2.0);
                                                    }
                                                });
                                                ui.add_enabled_ui(has_audio, |ui| {
                                                    let loop_text = if self.loop_enabled {
                                                        "⟲ Loop ON"
                                                    } else {
                                                        "⟲ Loop"
                                                    };
                                                    if ghost_button(ui, loop_text)
                                                        .on_hover_text(
                                                            "Repite el subtítulo seleccionado (L)",
                                                        )
                                                        .clicked()
                                                    {
                                                        self.loop_enabled = !self.loop_enabled;
                                                        self.refresh_loop();
                                                    }
                                                    let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
                                                    let speed_label =
                                                        format!("Vel. {:.2}×", self.speed);
                                                    if ghost_button(ui, &speed_label)
                                                        .on_hover_text("Velocidad de reproducción")
                                                        .clicked()
                                                    {
                                                        let idx = speeds
                                                            .iter()
                                                            .position(|s| {
                                                                (*s - self.speed).abs() < 0.01
                                                            })
                                                            .unwrap_or(2);
                                                        self.speed = speeds[(idx + 1) % speeds.len()];
                                                        if let Some(p) = &self.player {
                                                            p.set_speed(self.speed);
                                                        }
                                                    }
                                                });
                                            });
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                let has_audio = self.player.is_some();
                                                ui.add_enabled_ui(has_audio, |ui| {
                                                    if ui
                                                        .button(if self.muted {
                                                            "🔇"
                                                        } else {
                                                            "🔊"
                                                        })
                                                        .on_hover_text("Silenciar")
                                                        .clicked()
                                                    {
                                                        self.muted = !self.muted;
                                                        self.apply_volume();
                                                    }
                                                    let before = self.volume;
                                                    ui.add_sized(
                                                        [80.0, 18.0],
                                                        egui::Slider::new(
                                                            &mut self.volume,
                                                            0.0..=1.0,
                                                        )
                                                        .show_value(false),
                                                    );
                                                    if (self.volume - before).abs()
                                                        > f32::EPSILON
                                                    {
                                                        if self.muted && self.volume > 0.0 {
                                                            self.muted = false;
                                                        }
                                                        self.apply_volume();
                                                    }
                                                });
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if self.duration > 0.0 {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{} / {}",
                                                                    ms_to_timestamp(
                                                                        (pos * 1000.0) as i64
                                                                    ),
                                                                    ms_to_timestamp(
                                                                        (self.duration * 1000.0)
                                                                            as i64
                                                                    )
                                                                ))
                                                                .size(10.0)
                                                                .monospace()
                                                                .color(DIM),
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    },
                                );
                                ui.add_space(10.0);

                                // ---- subtítulos (al costado del video) ----
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col_w, row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(col_w);
                                        card_frame(transparent).show(ui, |ui| {
                                            ui.set_min_width(col_w - 26.0);
                                            ui.set_max_width(col_w - 26.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("Subtítulos")
                                                        .font(bold(13.0))
                                                        .color(TEXT),
                                                );
                                                let count = self
                                                    .srt
                                                    .as_ref()
                                                    .map(|s| s.cues.len())
                                                    .unwrap_or(0);
                                                ui.label(
                                                    RichText::new(format!("{count} cues"))
                                                        .size(11.0)
                                                        .color(DIM),
                                                );
                                                if !self.warnings.is_empty() {
                                                    let r = ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!(
                                                                "⚠ {} advertencia{}",
                                                                self.warnings.len(),
                                                                if self.warnings.len() == 1 {
                                                                    ""
                                                                } else {
                                                                    "s"
                                                                }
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
                                                                egui::Button::new("Rehacer"),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.redo();
                                                        }
                                                        if ui
                                                            .add_enabled(
                                                                !self.undo.is_empty(),
                                                                egui::Button::new("Deshacer"),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.undo();
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(4.0);
                                            let list_h = (row_h - 64.0).max(80.0);
                                            let Some(srt) = self.srt.as_mut() else {
                                                return;
                                            };
                                            let selected = &mut self.selected;
                                            egui::ScrollArea::vertical()
                                                .max_height(list_h)
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    for (i, cue) in
                                                        srt.cues.iter_mut().enumerate()
                                                    {
                                                        let is_selected = *selected == Some(i);
                                                        let active = pos
                                                            >= cue.start_ms as f64 / 1000.0
                                                            && pos
                                                                <= cue.end_ms as f64 / 1000.0;
                                                        let fill = if is_selected {
                                                            glass(transparent, 30, 36, 58, 225)
                                                        } else {
                                                            surface(transparent)
                                                        };
                                                        let stroke = if is_selected || active {
                                                            Stroke::new(1.0, ACCENT)
                                                        } else {
                                                            Stroke::new(1.0, BORDER)
                                                        };
                                                        let frame_resp = egui::Frame::new()
                                                            .fill(fill)
                                                            .stroke(stroke)
                                                            .corner_radius(CornerRadius::same(10))
                                                            .inner_margin(egui::Margin::symmetric(
                                                                9, 7,
                                                            ))
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                ui.horizontal(|ui| {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "#{:03}",
                                                                            cue.index
                                                                        ))
                                                                        .size(10.0)
                                                                        .color(DIM)
                                                                        .strong(),
                                                                    );
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{} → {}",
                                                                            ms_to_timestamp(
                                                                                cue.start_ms
                                                                            ),
                                                                            ms_to_timestamp(
                                                                                cue.end_ms
                                                                            )
                                                                        ))
                                                                        .size(10.0)
                                                                        .monospace()
                                                                        .color(MUTED),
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
                                                                            } else if let Some(c) =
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
                                                                            } else {
                                                                                pill(
                                                                                    ui,
                                                                                    "—",
                                                                                    DIM,
                                                                                    glass(transparent, 24, 29, 45, 160),
                                                                                );
                                                                            }
                                                                        },
                                                                    );
                                                                });
                                                                ui.add(
                                                                    egui::TextEdit::multiline(
                                                                        &mut cue.text,
                                                                    )
                                                                    .desired_width(
                                                                        f32::INFINITY,
                                                                    )
                                                                    .desired_rows(1)
                                                                    .frame(
                                                                        egui::Frame::new()
                                                                            .fill(glass(
                                                                                transparent,
                                                                                10,
                                                                                13,
                                                                                22,
                                                                                110,
                                                                            ))
                                                                            .corner_radius(
                                                                                CornerRadius::same(8),
                                                                            )
                                                                            .inner_margin(
                                                                                egui::Margin::symmetric(8, 5),
                                                                            ),
                                                                    )
                                                                    .text_color(TEXT),
                                                                );
                                                            });
                                                        let resp =
                                                            frame_resp.response.interact(Sense::click());
                                                        if resp.clicked() && *selected != Some(i) {
                                                            *selected = Some(i);
                                                        }
                                                        ui.add_space(5.0);
                                                    }
                                                });
                                        });
                                    },
                                );
                            });

                            ui.add_space(10.0);

                            // ---- línea de tiempo (abajo, ancho completo) ----
                            card_frame(transparent).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let badge = if self.stats.is_some() {
                                        "ALINEADO"
                                    } else {
                                        "SRT CARGADO"
                                    };
                                    let (bfg, bbg) = if self.stats.is_some() {
                                        (OK, Color32::from_rgba_unmultiplied(92, 242, 184, 28))
                                    } else {
                                        (
                                            Color32::from_rgb(199, 210, 254),
                                            Color32::from_rgba_unmultiplied(124, 108, 246, 44),
                                        )
                                    };
                                    pill(ui, badge, bfg, bbg);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} / {}",
                                            ms_to_timestamp((pos * 1000.0) as i64),
                                            ms_to_timestamp((self.duration * 1000.0) as i64)
                                        ))
                                        .size(12.0)
                                        .monospace()
                                        .color(TEXT),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.add_enabled_ui(self.audio.is_some(), |ui| {
                                                if ghost_button(ui, "Ajustar")
                                                    .on_hover_text("Ver todo el audio")
                                                    .clicked()
                                                {
                                                    self.zoom = 1.0;
                                                }
                                                if ghost_button(ui, "＋")
                                                    .on_hover_text(
                                                        "Acercar la línea de tiempo",
                                                    )
                                                    .clicked()
                                                {
                                                    self.zoom =
                                                        (self.zoom * 1.5).clamp(1.0, 16.0);
                                                }
                                                ui.label(
                                                    RichText::new(format!("{:.1}×", self.zoom))
                                                        .size(11.5)
                                                        .monospace()
                                                        .color(MUTED),
                                                );
                                                if ghost_button(ui, "−")
                                                    .on_hover_text(
                                                        "Alejar la línea de tiempo",
                                                    )
                                                    .clicked()
                                                {
                                                    self.zoom =
                                                        (self.zoom / 1.5).clamp(1.0, 16.0);
                                                }
                                            });
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                if self.peaks.is_empty() {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 196.0),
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
                                            "Abrí un audio o video para ver la onda y reproducir"
                                        },
                                        FontId::proportional(13.0),
                                        DIM,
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
                                    let _ = hits.response;
                                    if hits.drag_started {
                                        if let Some(srt) = &self.srt {
                                            self.undo.push(srt.cues.clone());
                                            self.redo.clear();
                                        }
                                    }
                                    if let Some((idx, s_ms, e_ms)) = hits.drag_edit {
                                        let mut validated = None;
                                        if let Some(srt) = &mut self.srt {
                                            resize_cue(&mut srt.cues, idx, s_ms, e_ms);
                                            validated = Some(srt.validate());
                                        }
                                        if let Some(w) = validated {
                                            self.warnings = w;
                                        }
                                        self.selected = Some(idx);
                                    }
                                    if hits.drag_finished {
                                        self.save_project_now();
                                        self.status = "Tiempos actualizados".to_string();
                                    }
                                    if let Some(t) = hits.seek_to {
                                        self.seek(t);
                                    }
                                    if let Some(i) = hits.select_cue {
                                        self.selected = Some(i);
                                        self.refresh_loop();
                                    }
                                }
                            });
                        },
                    );
                });
            });

        // ---------------- New project dialog ----------------
        if self.show_new_project {
            let mut open = true;
            let mut pick = false;
            let mut create = false;
            let mut cancel = false;
            let mut open_gemini = false;
            egui::Window::new("Nuevo proyecto")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(620.0)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(&ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "Arrastrá tus archivos desde el explorador a la zona de abajo, o elegí los dos de una vez: necesitás el SRT y el audio o video.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.add_space(8.0);
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 200.0),
                        Sense::click(),
                    );
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(
                        rect,
                        CornerRadius::same(14),
                        Color32::from_rgba_unmultiplied(124, 108, 246, 22),
                    );
                    dashed_rect(
                        &painter,
                        rect.shrink(1.0),
                        Color32::from_rgba_unmultiplied(147, 133, 255, 130),
                    );
                    painter.circle_filled(
                        egui::pos2(rect.center().x, rect.top() + 30.0),
                        16.0,
                        ACCENT,
                    );
                    painter.text(
                        egui::pos2(rect.center().x, rect.top() + 30.0),
                        Align2::CENTER_CENTER,
                        "⬆",
                        FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                    painter.text(
                        egui::pos2(rect.center().x, rect.top() + 58.0),
                        Align2::CENTER_CENTER,
                        "Arrastrá acá tu SRT y tu audio o video",
                        bold(13.5),
                        TEXT,
                    );
                    painter.text(
                        egui::pos2(rect.center().x, rect.top() + 77.0),
                        Align2::CENTER_CENTER,
                        "o hacé clic y elegí los dos archivos juntos",
                        FontId::proportional(11.0),
                        DIM,
                    );
                    let slot_y = rect.top() + 94.0;
                    let slot_h = 36.0;
                    let slot_w = (rect.width() - 36.0) / 2.0;
                    for (i, (ext, path)) in [
                        ("SRT", self.new_srt.clone()),
                        ("MEDIA", self.new_media.clone()),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let x = rect.left() + 12.0 + i as f32 * (slot_w + 12.0);
                        let srect = egui::Rect::from_min_size(
                            egui::pos2(x, slot_y),
                            egui::vec2(slot_w, slot_h),
                        );
                        let filled = path.is_some();
                        painter.rect_filled(srect, CornerRadius::same(9), Color32::from_rgb(16, 20, 32));
                        painter.rect_stroke(
                            srect,
                            CornerRadius::same(9),
                            Stroke::new(
                                1.0,
                                if filled {
                                    Color32::from_rgba_unmultiplied(92, 242, 184, 140)
                                } else {
                                    BORDER
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            egui::pos2(srect.left() + 10.0, srect.center().y),
                            Align2::LEFT_CENTER,
                            ext,
                            FontId::monospace(9.0),
                            MUTED,
                        );
                        let name = path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("arrastrá o elegí…")
                            .to_string();
                        let clipped = painter.with_clip_rect(srect.shrink(4.0));
                        clipped.text(
                            egui::pos2(srect.left() + 56.0, srect.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(11.5),
                            if filled { TEXT } else { DIM },
                        );
                        if filled {
                            painter.text(
                                egui::pos2(srect.right() - 10.0, srect.center().y),
                                Align2::RIGHT_CENTER,
                                "✓",
                                FontId::proportional(11.0),
                                OK,
                            );
                        }
                    }
                    painter.text(
                        egui::pos2(rect.center().x, rect.bottom() - 14.0),
                        Align2::CENTER_CENTER,
                        "SRT · MP4 · MKV · WEBM · MOV · MP3 · WAV · FLAC · OGG · M4A",
                        FontId::proportional(9.5),
                        DIM,
                    );
                    if resp.clicked() {
                        pick = true;
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button("📂 Elegir archivos…")
                            .on_hover_text(
                                "Un solo selector: elegí el SRT y el audio/video juntos (Ctrl+clic)",
                            )
                            .clicked()
                        {
                            pick = true;
                        }
                        if ui.button("✨ Generar SRT con IA").clicked() {
                            open_gemini = true;
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new("NOMBRE DEL PROYECTO").size(9.5).color(DIM).strong());
                    ui.add(egui::TextEdit::singleline(&mut self.new_name).desired_width(f32::INFINITY));
                    ui.add_space(6.0);
                    ui.checkbox(&mut self.new_align, "Alinear con Whisper al crear");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancelar").clicked() {
                            cancel = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ready = self.new_srt.is_some() && self.new_media.is_some();
                            ui.add_enabled_ui(ready, |ui| {
                                if primary_button(ui, "Crear proyecto y abrir").clicked() {
                                    create = true;
                                }
                            });
                            if !ready {
                                ui.label(
                                    RichText::new("Elegí el SRT y el audio o video")
                                        .size(10.5)
                                        .color(DIM),
                                );
                            }
                        });
                    });
                });
            if !open || cancel {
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
                                    let _ = tx.send(generate_srt_with_fallback(
                                        &key, &model, &lyrics, &prompt,
                                    ));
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
        .fill(surface2(transparent))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(egui::Margin::symmetric(11, 9))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(104.0);
                ui.label(RichText::new(value).font(bold(19.0)).color(color));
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
        None,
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
    )
}
