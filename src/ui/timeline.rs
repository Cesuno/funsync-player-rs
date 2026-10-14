use crate::sync_worker::LivePlaybackMetrics;
use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2};

#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineAction {
    pub seek_to_sec: Option<f64>,
    pub drag_started: bool,
    pub drag_stopped: bool,
    pub set_loop_a: Option<f64>,
    pub set_loop_b: Option<f64>,
    pub clear_loop: bool,
}

pub struct TimelineWidget<'a> {
    pub cur_secs: f64,
    pub dur_secs: f64,
    pub metrics: &'a LivePlaybackMetrics,
    pub buffer_secs: Option<f64>,
    pub physical_pos_pct: f32, // 0.0..=1.0 physical actuator position/power
    pub track_height: f32,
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

        let painter = ui.painter();
        let dur = self.dur_secs;
        let progress = (self.cur_secs / dur).clamp(0.0, 1.0) as f32;

        // 1. Layer 1: Glassmorphic Background Track
        let track_bg = Color32::from_rgb(15, 23, 42); // #0f172a
        let track_border = Color32::from_rgb(30, 41, 59); // #1e293b
        painter.rect_filled(rect, 8.0, track_bg);
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, track_border));

        // 2. Layer 2: Buffered Range Indicator
        if let Some(buf_s) = self.buffer_secs {
            let buf_pct = (buf_s / dur).clamp(0.0, 1.0) as f32;
            if buf_pct > 0.0 {
                let buf_rect = Rect::from_min_max(
                    rect.min,
                    Pos2::new(rect.min.x + buf_pct * rect.width(), rect.max.y),
                );
                painter.rect_filled(buf_rect, 8.0, Color32::from_rgba_unmultiplied(30, 45, 68, 120));
            }
        }

        // 3. Layer 3: Stroke Velocity Heatmap & Funscript Spline with Vertex Gradients
        let has_curve = self.metrics.curve_points.len() >= 2;
        let has_heatmap = !self.metrics.heatmap.is_empty();

        if has_heatmap {
            let num_bars = self.metrics.heatmap.len();
            let bucket_w = rect.width() / num_bars as f32;
            for (i, &intensity) in self.metrics.heatmap.iter().enumerate() {
                let x = rect.min.x + i as f32 * bucket_w;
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

                let bar_h = (intensity * (rect.height() - 6.0)).max(2.0);
                let bar_rect = Rect::from_min_max(
                    Pos2::new(x, rect.max.y - bar_h - 1.0),
                    Pos2::new(x + bucket_w + 0.5, rect.max.y - 1.0),
                );
                painter.rect_filled(bar_rect, 0.0, col.gamma_multiply(0.35));
            }
        }

        // 4. Render Stroke Spline with Viewport Downsampling / LOD
        if has_curve {
            let pts = &self.metrics.curve_points;
            let total_pts = pts.len();

            // Screen space downsampling: cap at 1 point per 2 pixels
            let max_samples = (rect.width() / 2.0).clamp(64.0, 800.0) as usize;
            let step = (total_pts / max_samples).max(1);

            let mut prev_pt: Option<Pos2> = None;
            let mut i = 0;
            while i < total_pts {
                let frac = i as f32 / (total_pts - 1) as f32;
                let x = rect.min.x + frac * rect.width();
                let y = rect.max.y - 5.0 - pts[i].clamp(0.0, 1.0) * (rect.height() - 10.0);
                let current_pt = Pos2::new(x, y);

                if let Some(p0) = prev_pt {
                    // Segment velocity intensity proxy
                    let dy = (current_pt.y - p0.y).abs() / (rect.height() - 10.0);
                    let seg_col = if dy > 0.4 {
                        Color32::from_rgb(236, 72, 153) // Neon Pink / Magenta
                    } else if dy > 0.2 {
                        Color32::from_rgb(245, 158, 11) // Amber
                    } else {
                        Color32::from_rgb(0, 240, 255) // Electric Cyan
                    };
                    painter.line_segment([p0, current_pt], Stroke::new(1.8_f32, seg_col));
                }

                prev_pt = Some(current_pt);
                i += step;
                if i >= total_pts && i - step < total_pts - 1 {
                    i = total_pts - 1; // ensure last point connects
                }
            }
        }

        // 5. Layer 4: A/B Loop Markers & Shaded Range
        if let Some((loop_a, loop_b)) = self.metrics.a_b_loop {
            let xa = rect.min.x + (loop_a / dur).clamp(0.0, 1.0) as f32 * rect.width();
            let xb = rect.min.x + (loop_b / dur).clamp(0.0, 1.0) as f32 * rect.width();

            let x_left = xa.min(xb);
            let x_right = xa.max(xb);
            let loop_rect = Rect::from_min_max(
                Pos2::new(x_left, rect.min.y),
                Pos2::new(x_right, rect.max.y),
            );
            painter.rect_filled(loop_rect, 0.0, Color32::from_rgba_unmultiplied(245, 158, 11, 40));

            // Flag Marker A
            painter.line_segment(
                [Pos2::new(xa, rect.min.y), Pos2::new(xa, rect.max.y)],
                Stroke::new(2.0_f32, Color32::from_rgb(245, 158, 11)),
            );
            painter.text(
                Pos2::new(xa + 3.0, rect.min.y + 3.0),
                egui::Align2::LEFT_TOP,
                "[A]",
                egui::FontId::monospace(10.0),
                Color32::from_rgb(245, 158, 11),
            );

            // Flag Marker B
            painter.line_segment(
                [Pos2::new(xb, rect.min.y), Pos2::new(xb, rect.max.y)],
                Stroke::new(2.0_f32, Color32::from_rgb(245, 158, 11)),
            );
            painter.text(
                Pos2::new(xb - 3.0, rect.min.y + 3.0),
                egui::Align2::RIGHT_TOP,
                "[B]",
                egui::FontId::monospace(10.0),
                Color32::from_rgb(245, 158, 11),
            );
        }

        // 6. Layer 5: Auxiliary Real-Time Hardware Position Needle
        let phys_x = rect.min.x + progress * rect.width();
        let phys_y = rect.max.y - 5.0 - self.physical_pos_pct.clamp(0.0, 1.0) * (rect.height() - 10.0);
        painter.circle_filled(Pos2::new(phys_x, phys_y), 3.5, Color32::from_rgb(168, 85, 247)); // Neon Violet

        // 7. Layer 6: Primary Video Playhead Marker
        let playhead_x = rect.min.x + progress * rect.width();
        painter.line_segment(
            [Pos2::new(playhead_x, rect.min.y), Pos2::new(playhead_x, rect.max.y)],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
        // Head glow circle
        painter.circle_filled(Pos2::new(playhead_x, rect.center().y), 4.5, Color32::from_rgb(0, 240, 255));
        painter.circle_stroke(
            Pos2::new(playhead_x, rect.center().y),
            4.5,
            Stroke::new(1.0_f32, Color32::WHITE),
        );

        // 8. Layer 7: Hover Crosshairs & Millisecond Tooltip
        if let Some(hover_pos) = response.hover_pos() {
            if rect.contains(hover_pos) {
                let hover_pct = ((hover_pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
                let hover_sec = hover_pct as f64 * dur;

                // Vertical hairline
                painter.line_segment(
                    [Pos2::new(hover_pos.x, rect.min.y), Pos2::new(hover_pos.x, rect.max.y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(140)),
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

                // Tooltip text
                let tip_text = match preview_stroke {
                    Some(stroke_val) => {
                        format!("{} | Stroke: {}%", format_time_ms(hover_sec), stroke_val)
                    }
                    None => format_time_ms(hover_sec),
                };

                response.clone().on_hover_text(tip_text);
            }
        }

        // Interaction Handling
        if response.drag_started() {
            action.drag_started = true;
        }

        if response.clicked() || response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let pct = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
                action.seek_to_sec = Some(pct as f64 * dur);
            }
        }

        if response.drag_stopped() {
            action.drag_stopped = true;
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
