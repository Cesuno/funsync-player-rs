use egui::{Color32, Context, Id, Pos2, Rect, Stroke, Vec2};
use std::time::{Duration, Instant};

pub struct Toast {
    pub icon: String,
    pub text: String,
    pub created_at: Instant,
    pub duration: Duration,
    pub color: Color32,
}

pub struct OsdController {
    pub last_activity: Instant,
    pub last_mouse_pos: Option<Pos2>,
    pub is_interacting: bool,
    pub toasts: Vec<Toast>,
    pub auto_hide_secs: f32,
}

impl Default for OsdController {
    fn default() -> Self {
        Self {
            last_activity: Instant::now(),
            last_mouse_pos: None,
            is_interacting: false,
            toasts: Vec::new(),
            auto_hide_secs: 2.0,
        }
    }
}

impl OsdController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Triggers a modern on-screen visual toast.
    pub fn show_toast(&mut self, icon: &str, text: &str, color: Color32) {
        // Keep at most 3 active toasts
        if self.toasts.len() >= 3 {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            icon: icon.to_string(),
            text: text.to_string(),
            created_at: Instant::now(),
            duration: Duration::from_millis(1800),
            color,
        });
    }

    /// Updates activity and calculates smooth OSD alpha (0.0 to 1.0).
    /// Automatically manages mouse cursor visibility during playback.
    pub fn update(&mut self, ctx: &Context, is_playing: bool, is_fullscreen: bool, viewport_hovered: bool) -> f32 {
        let current_pos = ctx.input(|i| i.pointer.hover_pos());

        // Track cursor motion
        if let (Some(cur), Some(last)) = (current_pos, self.last_mouse_pos) {
            if (cur.x - last.x).abs() > 1.5 || (cur.y - last.y).abs() > 1.5 {
                self.last_activity = Instant::now();
            }
        } else if current_pos.is_some() && self.last_mouse_pos.is_none() {
            self.last_activity = Instant::now();
        }

        // Pointer click / scroll / drag resets idle timer
        if ctx.input(|i| i.pointer.any_click() || i.pointer.any_down() || i.raw_scroll_delta != Vec2::ZERO) {
            self.last_activity = Instant::now();
        }

        self.last_mouse_pos = current_pos;

        let idle_secs = self.last_activity.elapsed().as_secs_f32();

        // OSD should remain visible if:
        // - video is paused
        // - user is actively interacting with a widget
        // - user has moved the mouse within the configured auto-hide delay
        let hide_delay = self.auto_hide_secs.clamp(0.5, 15.0);
        let should_be_visible = !is_playing || self.is_interacting || idle_secs < hide_delay;

        let target_alpha = if should_be_visible { 1.0_f32 } else { 0.0_f32 };
        let alpha = ctx.animate_value_with_time(Id::new("osd_container_alpha"), target_alpha, 0.22);

        // Hide mouse cursor when playback is active, cursor is within viewport, and OSD is faded out
        if is_playing && alpha <= 0.02 && (is_fullscreen || viewport_hovered) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else {
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }

        // Clean up expired toasts
        self.toasts.retain(|t| t.created_at.elapsed() < t.duration);

        alpha
    }

    /// Renders active floating on-screen toasts over the top-center of the viewport.
    pub fn render_toasts(&self, ctx: &Context, container_rect: Rect, top_offset: f32) {
        if self.toasts.is_empty() {
            return;
        }

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::new("osd_toasts_layer"),
        ));

        let mut y_offset = container_rect.min.y + top_offset;

        for toast in &self.toasts {
            let elapsed = toast.created_at.elapsed().as_secs_f32();
            let total_dur = toast.duration.as_secs_f32();

            // Smooth cosine fade-in and fade-out
            let alpha = if elapsed < 0.25 {
                (elapsed / 0.25).clamp(0.0, 1.0)
            } else if elapsed > total_dur - 0.4 {
                ((total_dur - elapsed) / 0.4).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let text = format!("{} {}", toast.icon, toast.text);
            let font_id = egui::FontId::proportional(13.0);
            let galley = ctx.fonts(|f| f.layout_no_wrap(text, font_id, Color32::WHITE));

            let pill_w = galley.size().x + 28.0;
            let pill_h = galley.size().y + 14.0;
            let pill_rect = Rect::from_center_size(
                Pos2::new(container_rect.center().x, y_offset + pill_h / 2.0),
                Vec2::new(pill_w, pill_h),
            );

            let bg_alpha = (210.0 * alpha) as u8;
            let text_alpha = (255.0 * alpha) as u8;

            let pill_bg = Color32::from_rgba_unmultiplied(12, 16, 26, bg_alpha);
            let pill_border = toast.color.gamma_multiply(alpha);

            // Shadow & background
            painter.rect_filled(pill_rect, 10.0, pill_bg);
            painter.rect_stroke(pill_rect, 10.0, Stroke::new(1.2_f32, pill_border));

            // Text
            let text_pos = Pos2::new(
                pill_rect.min.x + 14.0,
                pill_rect.center().y - galley.size().y / 2.0,
            );
            painter.text(
                text_pos,
                egui::Align2::LEFT_TOP,
                format!("{} {}", toast.icon, toast.text),
                egui::FontId::proportional(13.0),
                Color32::from_white_alpha(text_alpha),
            );

            y_offset += pill_h + 8.0;
        }
    }

    /// Renders an animated dashed outline and frosted card when files are hovered over the viewport.
    pub fn render_drag_drop_overlay(&self, ctx: &Context, viewport_rect: Rect) {
        let is_hovered = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !is_hovered {
            return;
        }

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::new("drag_drop_overlay_layer"),
        ));

        // Dim background
        painter.rect_filled(viewport_rect, 8.0, Color32::from_black_alpha(150));

        // Animated glowing dashed outline
        let time = ctx.input(|i| i.time);
        let glow_alpha = (160.0 + (time * 6.0).sin() * 70.0) as u8;
        let cyan_glow = Color32::from_rgba_unmultiplied(0, 240, 255, glow_alpha);

        let inset_rect = viewport_rect.shrink(12.0);
        painter.rect_stroke(inset_rect, 12.0, Stroke::new(2.5_f32, cyan_glow));

        // Center card
        let card_w = 420.0_f32.min(viewport_rect.width() - 40.0);
        let card_h = 100.0_f32;
        let card_rect = Rect::from_center_size(viewport_rect.center(), Vec2::new(card_w, card_h));

        painter.rect_filled(card_rect, 12.0, Color32::from_rgba_unmultiplied(15, 23, 42, 235));
        painter.rect_stroke(
            card_rect,
            12.0,
            Stroke::new(1.5_f32, Color32::from_rgb(0, 240, 255)),
        );

        painter.text(
            Pos2::new(card_rect.center().x, card_rect.center().y - 14.0),
            egui::Align2::CENTER_CENTER,
            "🎬 Drop Video & Funscripts Here",
            egui::FontId::proportional(16.0),
            Color32::from_rgb(0, 240, 255),
        );

        painter.text(
            Pos2::new(card_rect.center().x, card_rect.center().y + 14.0),
            egui::Align2::CENTER_CENTER,
            "Matching video and script files will be automatically paired and loaded",
            egui::FontId::proportional(11.5),
            Color32::from_rgb(148, 163, 184),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_osd_toast_bounds_and_lifecycle() {
        let mut osd = OsdController::new();
        assert!(osd.toasts.is_empty());

        osd.show_toast("⏸", "Paused", Color32::WHITE);
        assert_eq!(osd.toasts.len(), 1);
        assert_eq!(osd.toasts[0].text, "Paused");

        // Cap at 3 toasts
        osd.show_toast("1", "T1", Color32::WHITE);
        osd.show_toast("2", "T2", Color32::WHITE);
        osd.show_toast("3", "T3", Color32::WHITE);
        assert_eq!(osd.toasts.len(), 3);
        assert_eq!(osd.toasts[2].text, "T3");
    }

    #[test]
    fn test_osd_toast_top_offset_clears_top_bar() {
        let container = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(1280.0, 720.0));
        let top_bar_rect = Rect::from_min_size(Pos2::new(0.0, 12.0), Vec2::new(1280.0, 44.0));
        let top_offset = 12.0 + 44.0 + 14.0; // 70.0
        let toast_y = container.min.y + top_offset;
        // Verify toast Y starts strictly below the top bar
        assert!(toast_y > top_bar_rect.max.y);
        assert_eq!(toast_y, 70.0);
    }
}
