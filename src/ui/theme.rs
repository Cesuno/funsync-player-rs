#![allow(dead_code)]

use crate::config::ThemePreset;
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

#[derive(Debug, Clone)]
pub struct ThemeTokens {
    pub canvas: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub border: Color32,
    pub accent_primary: Color32,
    pub accent_secondary: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub border_width: f32,
}

impl ThemeTokens {
    pub fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::MidnightDark => Self {
                canvas: COLOR_CANVAS,
                panel: COLOR_PANEL,
                card: COLOR_CARD,
                border: COLOR_BORDER,
                accent_primary: COLOR_CYAN,
                accent_secondary: COLOR_VIOLET,
                text_primary: COLOR_TEXT_PRIMARY,
                text_muted: COLOR_TEXT_MUTED,
                border_width: 1.0,
            },
            ThemePreset::OledBlack => Self {
                canvas: Color32::from_rgb(0, 0, 0),
                panel: Color32::from_rgb(4, 4, 4),
                card: Color32::from_rgb(12, 12, 12),
                border: Color32::from_rgb(32, 32, 32),
                accent_primary: Color32::from_rgb(0, 255, 200),
                accent_secondary: Color32::from_rgb(192, 132, 252),
                text_primary: Color32::WHITE,
                text_muted: Color32::from_rgb(160, 160, 160),
                border_width: 1.0,
            },
            ThemePreset::HighContrast => Self {
                canvas: Color32::from_rgb(0, 0, 0),
                panel: Color32::from_rgb(8, 8, 8),
                card: Color32::from_rgb(22, 22, 22),
                border: Color32::from_rgb(148, 163, 184),
                accent_primary: Color32::from_rgb(250, 204, 21),
                accent_secondary: Color32::from_rgb(56, 189, 248),
                text_primary: Color32::WHITE,
                text_muted: Color32::from_rgb(226, 232, 240),
                border_width: 1.8,
            },
        }
    }
}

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
pub fn badge_pill(ui: &mut Ui, text: &str, bg_col: Color32, text_col: Color32) -> egui::Response {
    Frame::none()
        .fill(bg_col)
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::symmetric(6.0, 2.5))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(text_col).strong().size(10.0))
        })
        .response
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

/// Sets up default theme for backward compatibility.
pub fn setup_custom_theme(ctx: &egui::Context) {
    apply_theme(ctx, ThemePreset::MidnightDark);
}

/// Applies theme tokens to egui visuals based on the selected ThemePreset (F-28).
pub fn apply_theme(ctx: &egui::Context, preset: ThemePreset) {
    let tokens = ThemeTokens::for_preset(preset);
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = tokens.panel;
    visuals.window_fill = tokens.panel;
    visuals.extreme_bg_color = tokens.canvas;

    // Non-interactive widgets
    visuals.widgets.noninteractive.bg_fill = tokens.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(tokens.border_width, tokens.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, tokens.text_primary);
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    // Inactive interactive widgets
    visuals.widgets.inactive.bg_fill = tokens.border;
    visuals.widgets.inactive.bg_stroke = Stroke::new(tokens.border_width, tokens.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, tokens.text_primary);
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    // Hovered widgets
    visuals.widgets.hovered.bg_fill = tokens.card;
    visuals.widgets.hovered.bg_stroke = Stroke::new(tokens.border_width + 0.3, tokens.accent_primary);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    // Active (pressed) widgets
    visuals.widgets.active.bg_fill = tokens.accent_primary.gamma_multiply(0.4);
    visuals.widgets.active.bg_stroke = Stroke::new(tokens.border_width + 0.5, tokens.accent_primary);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(8.0);

    // Open menus / dropdowns
    visuals.widgets.open.bg_fill = tokens.card;
    visuals.widgets.open.rounding = Rounding::same(8.0);

    // Selections
    visuals.selection.bg_fill = tokens.accent_primary.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0_f32, tokens.accent_primary);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_theme_tokens_presets() {
        let midnight = ThemeTokens::for_preset(ThemePreset::MidnightDark);
        assert_eq!(midnight.canvas, Color32::from_rgb(8, 11, 18));
        assert_eq!(midnight.border_width, 1.0);

        let oled = ThemeTokens::for_preset(ThemePreset::OledBlack);
        assert_eq!(oled.canvas, Color32::from_rgb(0, 0, 0));
        assert_eq!(oled.panel, Color32::from_rgb(4, 4, 4));

        let hi_con = ThemeTokens::for_preset(ThemePreset::HighContrast);
        assert_eq!(hi_con.canvas, Color32::from_rgb(0, 0, 0));
        assert_eq!(hi_con.border_width, 1.8);
        assert_eq!(hi_con.text_primary, Color32::WHITE);
    }
}
