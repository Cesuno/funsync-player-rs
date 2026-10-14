#![allow(dead_code)]

use egui::{epaint::Shadow, Color32, Rounding, Stroke};

pub const COLOR_CANVAS: Color32 = Color32::from_rgb(11, 15, 25);
pub const COLOR_PANEL: Color32 = Color32::from_rgb(15, 23, 42);
pub const COLOR_PANEL_TRANSLUCENT: Color32 = Color32::from_rgba_premultiplied(12, 13, 18, 200);
pub const COLOR_PANEL_OSD: Color32 = Color32::from_rgba_premultiplied(10, 13, 20, 215);
pub const COLOR_BORDER: Color32 = Color32::from_rgb(30, 41, 59);
pub const COLOR_CARD: Color32 = Color32::from_rgb(24, 34, 52);
pub const COLOR_CYAN: Color32 = Color32::from_rgb(0, 240, 255);
pub const COLOR_VIOLET: Color32 = Color32::from_rgb(168, 85, 247);
pub const COLOR_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
pub const COLOR_ROSE: Color32 = Color32::from_rgb(244, 63, 94);
pub const COLOR_TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
pub const COLOR_TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);

/// Applies the cinematic obsidian/slate immediate-mode theme.
pub fn setup_custom_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = COLOR_PANEL;
    visuals.window_fill = COLOR_PANEL;
    visuals.extreme_bg_color = COLOR_CANVAS;

    // Non-interactive widgets
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(20, 28, 44);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, COLOR_BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(226, 232, 240));
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    // Inactive interactive widgets
    visuals.widgets.inactive.bg_fill = COLOR_BORDER;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(45, 60, 85));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(226, 232, 240));
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    // Hovered widgets
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(51, 65, 85);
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
        offset: egui::vec2(0.0, 4.0),
        blur: 16.0,
        spread: 0.0,
        color: Color32::from_black_alpha(120),
    };
    visuals.popup_shadow = Shadow {
        offset: egui::vec2(0.0, 2.0),
        blur: 10.0,
        spread: 0.0,
        color: Color32::from_black_alpha(90),
    };

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    style.spacing.window_margin = egui::Margin::same(12.0);
    ctx.set_style(style);
}
