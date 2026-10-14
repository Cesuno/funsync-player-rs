#![allow(dead_code)]

use egui::{epaint::Shadow, Color32, Frame, Margin, RichText, Rounding, Stroke, Ui, Response};

pub const COLOR_CANVAS: Color32 = Color32::from_rgb(8, 11, 18);
pub const COLOR_PANEL: Color32 = Color32::from_rgb(13, 17, 28);
pub const COLOR_PANEL_TRANSLUCENT: Color32 = Color32::from_rgba_premultiplied(12, 16, 26, 200);
pub const COLOR_PANEL_OSD: Color32 = Color32::from_rgba_premultiplied(10, 14, 23, 220);
pub const COLOR_BORDER: Color32 = Color32::from_rgb(30, 41, 59);
pub const COLOR_CARD: Color32 = Color32::from_rgb(20, 27, 42);
pub const COLOR_CYAN: Color32 = Color32::from_rgb(0, 240, 255);
pub const COLOR_VIOLET: Color32 = Color32::from_rgb(168, 85, 247);
pub const COLOR_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
pub const COLOR_ROSE: Color32 = Color32::from_rgb(244, 63, 94);
pub const COLOR_EMERALD: Color32 = Color32::from_rgb(52, 211, 153);
pub const COLOR_TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
pub const COLOR_TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);

/// Returns a glassmorphic floating OSD panel frame with smooth alpha.
pub fn osd_frame(alpha: f32) -> Frame {
    let bg_a = (215.0 * alpha) as u8;
    let stroke_a = (55.0 * alpha) as u8;
    Frame::none()
        .fill(Color32::from_rgba_unmultiplied(10, 14, 24, bg_a))
        .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(stroke_a)))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::symmetric(14.0, 10.0))
}

/// Helper for rendering modern rounded pill buttons.
pub fn pill_button(ui: &mut Ui, text: &str, active: bool, accent: Color32) -> Response {
    let text_col = if active { Color32::WHITE } else { Color32::from_rgb(180, 195, 215) };
    let bg_col = if active { accent.gamma_multiply(0.25) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) };
    let stroke_col = if active { accent } else { Color32::from_rgba_unmultiplied(255, 255, 255, 25) };

    let btn = egui::Button::new(RichText::new(text).color(text_col).strong().size(11.5))
        .fill(bg_col)
        .stroke(Stroke::new(1.0_f32, stroke_col))
        .rounding(Rounding::same(13.0));
    ui.add_sized([0.0, 26.0], btn)
}

pub const COLOR_SURFACE_HOVER: Color32 = Color32::from_rgb(28, 38, 58);
pub const COLOR_CARD_HOVER_BORDER: Color32 = Color32::from_rgb(0, 200, 240);

/// Helper for rendering sleek capability badges / pills.
pub fn badge_pill(ui: &mut Ui, text: &str, bg_col: Color32, text_col: Color32) {
    Frame::none()
        .fill(bg_col)
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::symmetric(6.0, 2.5))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(text_col).strong().size(10.0));
        });
}

/// Helper for rendering segmented control items.
pub fn segmented_button(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let (bg, text_color, stroke) = if selected {
        (
            Color32::from_rgb(2, 132, 199),
            Color32::WHITE,
            Stroke::new(1.0_f32, COLOR_CYAN),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 12),
            Color32::from_rgb(148, 163, 184),
            Stroke::NONE,
        )
    };

    let btn = egui::Button::new(RichText::new(text).color(text_color).strong().size(11.5))
        .fill(bg)
        .stroke(stroke)
        .rounding(Rounding::same(6.0));
    ui.add_sized([55.0, 26.0], btn)
}

/// Applies the cinematic obsidian/slate immediate-mode theme.
pub fn setup_custom_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = COLOR_PANEL;
    visuals.window_fill = COLOR_PANEL;
    visuals.extreme_bg_color = COLOR_CANVAS;

    // Non-interactive widgets
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(18, 24, 38);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, COLOR_BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(226, 232, 240));
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    // Inactive interactive widgets
    visuals.widgets.inactive.bg_fill = COLOR_BORDER;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(45, 60, 85));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(226, 232, 240));
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    // Hovered widgets
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(45, 58, 80);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, COLOR_CYAN);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    // Active (pressed) widgets
    visuals.widgets.active.bg_fill = Color32::from_rgb(2, 132, 199);
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, COLOR_CYAN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(8.0);

    // Open menus / dropdowns
    visuals.widgets.open.bg_fill = COLOR_BORDER;
    visuals.widgets.open.rounding = Rounding::same(8.0);

    // Selections
    visuals.selection.bg_fill = Color32::from_rgb(3, 105, 161);
    visuals.selection.stroke = Stroke::new(1.0_f32, COLOR_CYAN);

    // Shadows
    visuals.window_shadow = Shadow {
        offset: egui::vec2(0.0, 6.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(150),
    };
    visuals.popup_shadow = Shadow {
        offset: egui::vec2(0.0, 3.0),
        blur: 14.0,
        spread: 0.0,
        color: Color32::from_black_alpha(110),
    };

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    style.spacing.window_margin = egui::Margin::same(12.0);
    ctx.set_style(style);
}
