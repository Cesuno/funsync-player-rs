use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineAction {
    pub seek_to_sec: Option<f64>,
    pub drag_started: bool,
    pub drag_stopped: bool,
}

pub struct TimelineWidget<'a> {
    pub cur_secs: f64,
    pub dur_secs: f64,
    pub metrics: &'a LivePlaybackMetrics,
    pub buffer_secs: Option<f64>,
    pub physical_pos_pct: f32, // 0.0..=1.0 physical actuator position/power
    pub track_height: f32,
    pub thumbnail_manager: Option<&'a Arc<ThumbnailManager>>,
    pub video_path: Option<&'a Path>,
}

impl<'a> TimelineWidget<'a> {
    pub fn new(
        cur_secs: f64,
        dur_secs: f64,
        metrics: &'a LivePlaybackMetrics,
    ) -> Self {
        Self {
            cur_secs,
            dur_secs: dur_secs.max(0.1),
            metrics,
            buffer_secs: None,
            physical_pos_pct: metrics.edge_m1_power,
            track_height: 38.0,
            thumbnail_manager: None,
            video_path: None,
        }
    }

    pub fn buffer_secs(mut self, secs: Option<f64>) -> Self {
        self.buffer_secs = secs;
        self
    }

    pub fn track_height(mut self, height: f32) -> Self {
        self.track_height = height;
        self
    }

    pub fn thumbnail_manager(
        mut self,
        mgr: Option<&'a Arc<ThumbnailManager>>,
        video_path: Option<&'a Path>,
    ) -> Self {
        self.thumbnail_manager = mgr;
        self.video_path = video_path;
        self
    }

    pub fn show(&self, ui: &mut Ui) -> TimelineAction {
        let mut action = TimelineAction::default();

        let avail_w = ui.available_width().max(100.0);
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(avail_w, self.track_height),
            egui::Sense::click_and_drag(),
        );

        if !ui.is_rect_visible(rect) {
            return action;
        }

        let is_hovered = response.hovered() || response.dragged();
        let hover_anim = ui.ctx().animate_bool_responsive(response.id.with("timeline_hover_anim"), is_hovered);

        // Smoothly interpolate track height: 16px at rest -> full track_height (e.g. 30px) when hovered
        let resting_h = 16.0_f32;
        let active_h = resting_h + hover_anim * (self.track_height - resting_h);
        let visual_rect = Rect::from_center_size(
            rect.center(),
            Vec2::new(rect.width(), active_h),
        );

        let painter = ui.painter();
        let dur = self.dur_secs;
        let progress = (self.cur_secs / dur).clamp(0.0, 1.0) as f32;

        // 1. Layer 1: Glassmorphic Background Track
        let track_bg = Color32::from_rgb(15, 23, 42); // #0f172a
        let track_border = Color32::from_rgb(30, 41, 59); // #1e293b
        painter.rect_filled(visual_rect, 6.0, track_bg);
        painter.rect_stroke(visual_rect, 6.0, Stroke::new(1.0_f32, track_border));

        // 2. Layer 2: Buffered Range Indicator
        if let Some(buf_s) = self.buffer_secs {
            let buf_pct = (buf_s / dur).clamp(0.0, 1.0) as f32;
            if buf_pct > 0.0 {
                let buf_rect = Rect::from_min_max(
                    visual_rect.min,
                    Pos2::new(visual_rect.min.x + buf_pct * visual_rect.width(), visual_rect.max.y),
                );
                painter.rect_filled(buf_rect, 6.0, Color32::from_rgba_unmultiplied(30, 45, 68, 120));
            }
        }

        // 2.5 Layer 2.5: A-B Loop Span & Boundary Markers (F-16)
        if let Some((loop_a, loop_b)) = self.metrics.a_b_loop {
            let a_pct = (loop_a / dur).clamp(0.0, 1.0) as f32;
            let b_pct = (loop_b / dur).clamp(0.0, 1.0) as f32;
            if b_pct > a_pct {
                let loop_x_start = visual_rect.min.x + a_pct * visual_rect.width();
                let loop_x_end = visual_rect.min.x + b_pct * visual_rect.width();
                let loop_rect = Rect::from_min_max(
                    Pos2::new(loop_x_start, visual_rect.min.y),
                    Pos2::new(loop_x_end, visual_rect.max.y),
                );

                // Cyan translucent fill with luminous border
                painter.rect_filled(loop_rect, 4.0, Color32::from_rgba_unmultiplied(0, 240, 255, 45));
                painter.rect_stroke(loop_rect, 4.0, Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 140)));

                // [A flag marker
                painter.line_segment(
                    [Pos2::new(loop_x_start, visual_rect.min.y - 3.0), Pos2::new(loop_x_start, visual_rect.max.y + 3.0)],
                    Stroke::new(2.0_f32, Color32::from_rgb(0, 240, 255)),
                );
                let badge_font = egui::FontId::monospace(10.0);
                painter.text(
                    Pos2::new(loop_x_start + 2.0, visual_rect.min.y - 4.0),
                    egui::Align2::LEFT_BOTTOM,
                    "[A",
                    badge_font.clone(),
                    Color32::from_rgb(0, 240, 255),
                );

                // B] flag marker
                painter.line_segment(
                    [Pos2::new(loop_x_end, visual_rect.min.y - 3.0), Pos2::new(loop_x_end, visual_rect.max.y + 3.0)],
                    Stroke::new(2.0_f32, Color32::from_rgb(0, 240, 255)),
                );
                painter.text(
                    Pos2::new(loop_x_end - 2.0, visual_rect.min.y - 4.0),
                    egui::Align2::RIGHT_BOTTOM,
                    "B]",
                    badge_font,
                    Color32::from_rgb(0, 240, 255),
                );
            }
        }

        // 3. Layer 3: Stroke Velocity Heatmap & Funscript Spline with Vertex Gradients
        let has_curve = self.metrics.curve_points.len() >= 2;
        let has_heatmap = !self.metrics.heatmap.is_empty();

        if has_heatmap {
            let num_bars = self.metrics.heatmap.len();
            let bucket_w = visual_rect.width() / num_bars as f32;
            for (i, &intensity) in self.metrics.heatmap.iter().enumerate() {
                let x = visual_rect.min.x + i as f32 * bucket_w;
                // Velocity color mapping: deep teal -> warm amber -> vivid magenta
                let col = if intensity < 0.35 {
                    let t = intensity / 0.35;
                    Color32::from_rgb(
                        (14.0 + t * 40.0) as u8,
                        (116.0 + t * 40.0) as u8,
                        (144.0 + t * 40.0) as u8,
                    )
                } else if intensity < 0.70 {
                    let t = (intensity - 0.35) / 0.35;
                    Color32::from_rgb(
                        (54.0 + t * 195.0) as u8,
                        (156.0 - t * 40.0) as u8,
                        (184.0 - t * 160.0) as u8,
                    )
                } else {
                    let t = (intensity - 0.70) / 0.30;
                    Color32::from_rgb(
                        (217.0 + t * 20.0) as u8,
                        (70.0 - t * 25.0) as u8,
                        (239.0 - t * 85.0) as u8,
                    )
                };

                let bar_h = (intensity * (visual_rect.height() - 4.0)).max(2.0);
                let bar_rect = Rect::from_min_max(
                    Pos2::new(x, visual_rect.max.y - bar_h - 1.0),
                    Pos2::new(x + bucket_w + 0.5, visual_rect.max.y - 1.0),
                );
                painter.rect_filled(bar_rect, 0.0, col.gamma_multiply(0.35));
            }
        }

        // 4. Render Stroke Spline with Viewport Downsampling / LOD
        if has_curve {
            let pts = &self.metrics.curve_points;
            let total_pts = pts.len();

            // Screen space downsampling: cap at 1 point per 2 pixels
            let max_samples = (visual_rect.width() / 2.0).clamp(64.0, 800.0) as usize;
            let step = (total_pts / max_samples).max(1);

            let mut prev_pt: Option<Pos2> = None;
            let mut i = 0;
            while i < total_pts {
                let frac = i as f32 / (total_pts - 1) as f32;
                let x = visual_rect.min.x + frac * visual_rect.width();
                let y = visual_rect.max.y - 3.0 - pts[i].clamp(0.0, 1.0) * (visual_rect.height() - 6.0);
                let current_pt = Pos2::new(x, y);

                if let Some(p0) = prev_pt {
                    // Segment velocity intensity proxy
                    let dy = (current_pt.y - p0.y).abs() / (visual_rect.height() - 6.0).max(1.0);
                    let seg_col = if dy > 0.4 {
                        Color32::from_rgb(236, 72, 153) // Neon Pink / Magenta
                    } else if dy > 0.2 {
                        Color32::from_rgb(245, 158, 11) // Amber
                    } else {
                        Color32::from_rgb(0, 240, 255) // Electric Cyan
                    };
                    let stroke_w = if hover_anim > 0.2 { 1.8_f32 } else { 1.2_f32 };
                    painter.line_segment([p0, current_pt], Stroke::new(stroke_w, seg_col));
                }

                prev_pt = Some(current_pt);
                i += step;
                if i >= total_pts && i - step < total_pts - 1 {
                    i = total_pts - 1; // ensure last point connects
                }
            }
        }

        // 5. Layer 5: Auxiliary Real-Time Hardware Position Needle
        let phys_x = visual_rect.min.x + progress * visual_rect.width();
        let phys_y = visual_rect.max.y - 3.0 - self.physical_pos_pct.clamp(0.0, 1.0) * (visual_rect.height() - 6.0);
        painter.circle_filled(Pos2::new(phys_x, phys_y), 3.0, Color32::from_rgb(168, 85, 247)); // Neon Violet

        // 6. Layer 6: Primary Video Playhead Marker
        let playhead_x = visual_rect.min.x + progress * visual_rect.width();
        painter.line_segment(
            [Pos2::new(playhead_x, visual_rect.min.y), Pos2::new(playhead_x, visual_rect.max.y)],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
        // Head glow circle
        painter.circle_filled(Pos2::new(playhead_x, visual_rect.center().y), 4.5, Color32::from_rgb(0, 240, 255));
        painter.circle_stroke(
            Pos2::new(playhead_x, visual_rect.center().y),
            4.5,
            Stroke::new(1.0_f32, Color32::WHITE),
        );

        // 7. Layer 7: Hover Crosshairs & Micro-Scrubber Indicator Badge
        let pointer_pos = response.hover_pos().or_else(|| {
            if response.dragged() {
                ui.ctx().input(|i| i.pointer.interact_pos())
            } else {
                None
            }
        });

        if let Some(hover_pos) = pointer_pos {
            if rect.contains(hover_pos) || response.dragged() {
                let hover_pct = ((hover_pos.x - visual_rect.min.x) / visual_rect.width()).clamp(0.0, 1.0);
                let hover_sec = hover_pct as f64 * dur;
                let target_x = visual_rect.min.x + hover_pct * visual_rect.width();

                // Vertical hairline
                painter.line_segment(
                    [Pos2::new(target_x, visual_rect.min.y), Pos2::new(target_x, visual_rect.max.y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(150)),
                );

                // Projected stroke position preview
                let preview_stroke = if has_curve {
                    let idx = ((hover_pct as f64 * (self.metrics.curve_points.len() - 1) as f64)
                        .round() as usize)
                        .min(self.metrics.curve_points.len() - 1);
                    Some((self.metrics.curve_points[idx] * 100.0).round() as u8)
                } else {
                    None
                };

                // Floating micro-scrubber timecode badge or video preview card above track
                let time_str = format_time_ms(hover_sec);
                let label_text = match preview_stroke {
                    Some(s_val) => format!("{}  •  {}%", time_str, s_val),
                    None => time_str,
                };

                let maybe_thumb = self.thumbnail_manager.and_then(|mgr| {
                    self.video_path
                        .and_then(|vp| mgr.get_timeline_preview_uv(ui.ctx(), vp, hover_sec, dur))
                });

                if let Some((tex, uv_rect)) = maybe_thumb {
                    // Elevated 160x90 Glassmorphic Video Preview Card (F-07)
                    let card_w = 160.0_f32;
                    let thumb_h = 90.0_f32;
                    let cap_h = 22.0_f32;
                    let card_h = thumb_h + cap_h + 8.0;

                    let card_cx = target_x.clamp(rect.min.x + card_w / 2.0, rect.max.x - card_w / 2.0);
                    let card_cy = (visual_rect.min.y - 12.0 - card_h / 2.0).max(card_h / 2.0 + 4.0);
                    let card_rect = Rect::from_center_size(Pos2::new(card_cx, card_cy), Vec2::new(card_w, card_h));

                    // Card background & neon cyan border
                    painter.rect_filled(card_rect, 8.0, Color32::from_rgba_unmultiplied(10, 15, 26, 248));
                    painter.rect_stroke(card_rect, 8.0, Stroke::new(1.2_f32, Color32::from_rgb(0, 240, 255)));

                    // Thumbnail image inside card (UV-cropped storyboard tile or full poster)
                    let thumb_rect = Rect::from_min_size(
                        Pos2::new(card_rect.min.x + 4.0, card_rect.min.y + 4.0),
                        Vec2::new(card_w - 8.0, thumb_h),
                    );
                    painter.image(
                        tex.id(),
                        thumb_rect,
                        uv_rect,
                        Color32::WHITE,
                    );
                    painter.rect_stroke(thumb_rect, 4.0, Stroke::new(1.0_f32, Color32::from_white_alpha(40)));

                    // Timecode pill below thumbnail
                    let font_id = egui::FontId::monospace(10.5);
                    let text_layout = painter.layout_no_wrap(label_text, font_id, Color32::from_rgb(224, 231, 255));
                    let pill_rect = Rect::from_min_size(
                        Pos2::new(card_rect.min.x + 4.0, card_rect.max.y - cap_h - 2.0),
                        Vec2::new(card_w - 8.0, cap_h),
                    );
                    painter.rect_filled(pill_rect, 4.0, Color32::from_rgba_unmultiplied(15, 23, 42, 220));

                    let text_pos = Pos2::new(
                        pill_rect.center().x - text_layout.size().x / 2.0,
                        pill_rect.center().y - text_layout.size().y / 2.0,
                    );
                    painter.galley(text_pos, text_layout, Color32::from_rgb(224, 231, 255));
                } else {
                    // Fallback to compact micro-scrubber capsule
                    let font_id = egui::FontId::proportional(11.0);
                    let text_layout = painter.layout_no_wrap(
                        label_text,
                        font_id,
                        Color32::from_rgb(224, 231, 255),
                    );

                    let badge_w = text_layout.size().x + 16.0;
                    let badge_h = 20.0;
                    let badge_cx = target_x.clamp(rect.min.x + badge_w / 2.0, rect.max.x - badge_w / 2.0);
                    let badge_cy = visual_rect.min.y - 14.0;
                    let badge_rect = Rect::from_center_size(Pos2::new(badge_cx, badge_cy), Vec2::new(badge_w, badge_h));

                    // Badge background & border
                    painter.rect_filled(badge_rect, 5.0, Color32::from_rgba_unmultiplied(10, 15, 26, 240));
                    painter.rect_stroke(badge_rect, 5.0, Stroke::new(1.0_f32, Color32::from_rgb(0, 240, 255)));

                    // Text centered in badge
                    let text_pos = Pos2::new(
                        badge_rect.center().x - text_layout.size().x / 2.0,
                        badge_rect.center().y - text_layout.size().y / 2.0,
                    );
                    painter.galley(text_pos, text_layout, Color32::from_rgb(224, 231, 255));
                }
            }
        }

        // Interaction Handling
        if response.drag_started() {
            action.drag_started = true;
        }

        if response.clicked() || response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let pct = ((pos.x - visual_rect.min.x) / visual_rect.width()).clamp(0.0, 1.0);
                action.seek_to_sec = Some(pct as f64 * dur);
            }
        }

        if response.drag_stopped() {
            action.drag_stopped = true;
        }

        // Mouse wheel scroll seeking when hovering timeline
        if response.hovered() {
            let scroll_delta = ui.input(|i| i.raw_scroll_delta.y);
            if scroll_delta.abs() > 0.2 {
                let seek_delta = (scroll_delta.signum() as f64) * 3.0;
                action.seek_to_sec = Some((self.cur_secs + seek_delta).clamp(0.0, dur));
            }
        }

        action
    }
}

pub fn format_time_ms(seconds: f64) -> String {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as i64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;

    if h > 0 {
        format!("{:02}:{:02}:{:02}.{:03}", h, m, s, ms)
    } else {
        format!("{:02}:{:02}.{:03}", m, s, ms)
    }
}

pub fn format_time(seconds: f64) -> String {
    let total_s = seconds.max(0.0).floor() as i64;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;

    if h > 0 {
        format!("{:02}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}
