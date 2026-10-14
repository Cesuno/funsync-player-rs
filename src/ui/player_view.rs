use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::{ConnectionStatus, IntifaceState};
use crate::mpv_controller::MpvStatus;
use crate::sync_worker::LivePlaybackMetrics;
use crate::ui::osd::OsdController;
use crate::ui::timeline::{format_time, TimelineWidget};
use egui::{Color32, Context, Pos2, Rect, RichText, Rounding, Stroke, Ui, Vec2};
use std::path::PathBuf;
use std::time::Instant;

/// Texture UV coordinates for libmpv OpenGL FBO rendering into egui.
/// Vertically inverted to align OpenGL bottom-left origin with egui top-left origin.
const VIDEO_TEXTURE_UV: Rect = Rect::from_min_max(egui::pos2(0.0, 1.0), egui::pos2(1.0, 0.0));

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    ReturnToLibrary,
    TogglePause,
    SeekRelative(f64),
    SeekAbsolute(f64),
    SetVolume(f64),
    AdjustVolume(f64),
    ToggleFullscreen,
    PlayNext,
    PlayPrev,
    ToggleShuffle,
    SetSpeed(f64),
    SetLoopA(f64),
    SetLoopB(f64),
    ClearLoop,
    ToggleToysDrawer,
    TogglePicturePopover,
    OpenAiDialog(PathBuf),
    TogglePanic,
    SwitchScript(PathBuf),
    ToggleEmbeddedMode,
    SetScrubbing(bool),
}

pub struct PlayerView;

impl PlayerView {
    pub fn render(
        ctx: &Context,
        ui: &mut Ui,
        cur_secs: f64,
        dur_secs: f64,
        volume: f64,
        last_volume_hud: Option<(Instant, f64)>,
        is_fullscreen: bool,
        use_embedded_player: bool,
        embedded_player: &mut Option<EmbeddedPlayer>,
        gl: Option<&glow::Context>,
        metrics: &LivePlaybackMetrics,
        mpv_stat: &MpvStatus,
        intiface_stat: &IntifaceState,
        is_panic: bool,
        shuffle_mode: bool,
        calibration_drawer_open: bool,
        picture_popover_open: bool,
        osd: &mut OsdController,
    ) -> Vec<PlayerEvent> {
        let mut events = Vec::new();

        let screen_rect = ui.available_rect_before_wrap();

        // 1. Edge-to-edge obsidian letterbox background
        ui.painter().rect_filled(screen_rect, 0.0, Color32::from_rgb(8, 11, 18));

        // 2. Aspect-ratio preserved video frame geometry
        let aspect = if let Some(player) = embedded_player.as_ref() {
            player.video_aspect_ratio()
        } else {
            16.0 / 9.0
        };

        let mut vid_w = screen_rect.width();
        let mut vid_h = vid_w / aspect;
        if vid_h > screen_rect.height() {
            vid_h = screen_rect.height();
            vid_w = vid_h * aspect;
        }

        let video_rect = Rect::from_center_size(screen_rect.center(), Vec2::new(vid_w, vid_h));

        // 3. Render hardware-accelerated frame to FBO
        if use_embedded_player {
            if let (Some(gl_ctx), Some(player)) = (gl, embedded_player.as_mut()) {
                let p_w = (video_rect.width() * ctx.pixels_per_point()).round() as u32;
                let p_h = (video_rect.height() * ctx.pixels_per_point()).round() as u32;
                let _ = player.render_frame(gl_ctx, p_w, p_h);
            }

            // Draw video texture
            if let Some(player) = embedded_player.as_ref() {
                if let Some(tex_id) = player.egui_texture_id {
                    ui.painter().image(tex_id, video_rect, VIDEO_TEXTURE_UV, Color32::WHITE);
                }
            }
        } else {
            // External MPV placeholder
            ui.painter().rect_filled(video_rect, 8.0, Color32::from_rgb(18, 24, 38));
            ui.painter().rect_stroke(video_rect, 8.0, Stroke::new(1.0_f32, Color32::from_rgb(30, 45, 68)));
            ui.painter().text(
                video_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Video is running in external MPV window\n(Click '📺 In-App' in top controls to embed inside player)",
                egui::FontId::proportional(15.0),
                Color32::from_rgb(180, 195, 215),
            );
        }

        // 4. Mouse Gestures on Video Canvas
        let response = ui.interact(screen_rect, ui.id().with("video_canvas_interaction"), egui::Sense::click());
        if response.double_clicked() {
            events.push(PlayerEvent::ToggleFullscreen);
        } else if response.clicked() {
            events.push(PlayerEvent::TogglePause);
        }

        // Scroll wheel for volume
        if response.hovered() {
            let scroll_y = ui.input(|i| i.raw_scroll_delta.y);
            if scroll_y.abs() > 0.5 {
                events.push(PlayerEvent::AdjustVolume(scroll_y.signum() as f64 * 5.0));
            }
        }

        // Floating Volume HUD overlay
        if let Some((hud_time, hud_vol)) = last_volume_hud {
            render_volume_hud(&ui.painter(), video_rect, hud_time, hud_vol);
        }

        // 5. OSD Update & Auto-hide Engine
        // Keep OSD visible if drawer or picture popover is open
        let is_interacting = calibration_drawer_open || picture_popover_open;
        osd.is_interacting = is_interacting;
        let osd_alpha = osd.update(ctx, metrics.is_playing, is_fullscreen, response.hovered());

        // Overlays: drag-and-drop & toasts
        osd.render_drag_drop_overlay(ctx, video_rect);
        osd.render_toasts(ctx, video_rect);

        // 6. Floating Top OSD Bar
        if osd_alpha > 0.01 {
            let top_bar_margin = if is_fullscreen { 20.0 } else { 12.0 };
            let top_w = (screen_rect.width() - 40.0).clamp(400.0, 1300.0);
            let top_h = 44.0;
            let top_rect = Rect::from_center_size(
                Pos2::new(screen_rect.center().x, screen_rect.min.y + top_bar_margin + top_h / 2.0),
                Vec2::new(top_w, top_h),
            );

            let bg_a = (220.0 * osd_alpha) as u8;
            let stroke_a = (50.0 * osd_alpha) as u8;
            ui.painter().rect_filled(top_rect, 12.0, Color32::from_rgba_unmultiplied(10, 14, 24, bg_a));
            ui.painter().rect_stroke(top_rect, 12.0, Stroke::new(1.0_f32, Color32::from_white_alpha(stroke_a)));

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(top_rect.shrink(6.0)), |top_ui| {
                top_ui.horizontal_centered(|ui| {
                    // Left: Back to Library Pill
                    let back_btn = egui::Button::new(
                        RichText::new("◀ Library")
                            .color(Color32::WHITE)
                            .strong()
                            .size(12.0),
                    )
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
                    .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(30)))
                    .rounding(Rounding::same(10.0));

                    if ui.add(back_btn).on_hover_text("Return to Media Library").clicked() {
                        events.push(PlayerEvent::ReturnToLibrary);
                    }

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Video Title
                    let avail_title_w = (ui.available_width() - 480.0).max(120.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(avail_title_w, ui.available_height()),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(
                                RichText::new(&metrics.current_title).strong().size(13.5).color(Color32::WHITE)
                            ).truncate())
                            .on_hover_text(&metrics.current_title);
                        },
                    );

                    // Script Selector / Badge
                    if metrics.available_scripts.len() > 1 {
                        let cur_name = metrics.current_primary_script_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("Script");

                        let mut switch_to = None;
                        egui::ComboBox::from_id_salt("player_top_script_combo")
                            .selected_text(format!("⚡ {}", cur_name))
                            .show_ui(ui, |ui| {
                                for script in &metrics.available_scripts {
                                    let s_name = script.file_name().and_then(|s| s.to_str()).unwrap_or("script.funscript");
                                    let is_current = metrics.current_primary_script_path.as_ref() == Some(script);
                                    let tag = if s_name.ends_with(".ai.funscript") {
                                        "✨ AI"
                                    } else if s_name.ends_with(".edge.funscript") {
                                        "⚡ Edge"
                                    } else if s_name.ends_with(".gush.funscript") {
                                        "⚡ Gush"
                                    } else {
                                        "⚡ Primary"
                                    };
                                    if ui.selectable_label(is_current, format!("{} ({})", s_name, tag)).clicked() {
                                        switch_to = Some(script.clone());
                                    }
                                }
                            });

                        if let Some(new_s) = switch_to {
                            events.push(PlayerEvent::SwitchScript(new_s));
                        }
                    } else if metrics.has_primary_script {
                        let s_name = metrics.current_primary_script_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("Funscript Active");
                        ui.label(RichText::new(format!("⚡ {}", s_name)).size(11.0).color(Color32::from_rgb(52, 211, 153)).strong());
                    }

                    // Right Actions
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Emergency Panic Stop Button
                        let (panic_txt, panic_bg, panic_border) = if is_panic {
                            ("⚠️ RESUME", Color32::from_rgb(180, 83, 9), Color32::from_rgb(245, 158, 11))
                        } else {
                            ("🛑 STOP", Color32::from_rgb(185, 28, 28), Color32::from_rgb(239, 68, 68))
                        };

                        let panic_btn = egui::Button::new(
                            RichText::new(panic_txt).color(Color32::WHITE).strong().size(11.0)
                        )
                        .fill(panic_bg)
                        .stroke(Stroke::new(1.0_f32, panic_border))
                        .rounding(Rounding::same(8.0));

                        if ui.add(panic_btn).on_hover_text("Emergency stop all haptic toys").clicked() {
                            events.push(PlayerEvent::TogglePanic);
                        }

                        ui.separator();

                        // Picture Popover Toggle Button
                        let pic_color = if picture_popover_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_rgb(180, 195, 215) };
                        let pic_btn = egui::Button::new(
                            RichText::new("🎨 Picture").color(pic_color).size(11.5).strong()
                        )
                        .fill(if picture_popover_open { Color32::from_rgba_unmultiplied(0, 240, 255, 30) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) })
                        .stroke(Stroke::new(1.0_f32, if picture_popover_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_white_alpha(25) }))
                        .rounding(Rounding::same(8.0));

                        if ui.add(pic_btn).on_hover_text("Tune video brightness, contrast, and filters").clicked() {
                            events.push(PlayerEvent::TogglePicturePopover);
                        }

                        // Toy Calibration Drawer Toggle Button
                        let dev_badge = format!("🎛️ Toys ({})", intiface_stat.devices.len());
                        let calib_color = if calibration_drawer_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_rgb(180, 195, 215) };
                        let calib_btn = egui::Button::new(
                            RichText::new(dev_badge).color(calib_color).size(11.5).strong()
                        )
                        .fill(if calibration_drawer_open { Color32::from_rgba_unmultiplied(0, 240, 255, 30) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) })
                        .stroke(Stroke::new(1.0_f32, if calibration_drawer_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_white_alpha(25) }))
                        .rounding(Rounding::same(8.0));

                        if ui.add(calib_btn).on_hover_text("Open Live Haptic & Motor Calibration Drawer").clicked() {
                            events.push(PlayerEvent::ToggleToysDrawer);
                        }

                        // Intiface Connection Pill
                        let (pill_txt, pill_col, pill_bg) = match intiface_stat.status {
                            ConnectionStatus::Connected => {
                                let ping = match intiface_stat.ping_ms {
                                    Some(p) => format!(" • {}ms", p),
                                    None => String::new(),
                                };
                                (format!("🟢 Synced{}", ping), Color32::from_rgb(52, 211, 153), Color32::from_rgb(6, 78, 59))
                            }
                            ConnectionStatus::Connecting => ("🟡 Connecting...".to_string(), Color32::from_rgb(250, 204, 21), Color32::from_rgb(113, 63, 18)),
                            ConnectionStatus::Reconnecting => ("🟠 Reconnecting...".to_string(), Color32::from_rgb(251, 146, 60), Color32::from_rgb(124, 45, 18)),
                            ConnectionStatus::Disconnected => ("🔴 Offline".to_string(), Color32::from_rgb(248, 113, 113), Color32::from_rgb(127, 29, 29)),
                        };

                        let pill_btn = egui::Button::new(
                            RichText::new(pill_txt).color(pill_col).strong().size(11.0)
                        )
                        .fill(pill_bg)
                        .stroke(Stroke::new(1.0_f32, pill_col.gamma_multiply(0.4)))
                        .rounding(Rounding::same(10.0));

                        if ui.add(pill_btn).on_hover_text("Toggle Hardware Calibration").clicked() {
                            events.push(PlayerEvent::ToggleToysDrawer);
                        }

                        // Player Mode switch (Embedded vs Window)
                        let mode_icon = if use_embedded_player { "📺 In-App" } else { "🪟 Window" };
                        if ui.button(RichText::new(mode_icon).size(11.0)).on_hover_text("Toggle In-App vs External Window player").clicked() {
                            events.push(PlayerEvent::ToggleEmbeddedMode);
                        }

                        // AI Generation shortcut
                        if let Some(ref vid_path) = metrics.current_video_path {
                            let ai_btn = egui::Button::new(
                                RichText::new("✨ AI").color(Color32::from_rgb(0, 240, 255)).size(11.0).strong()
                            )
                            .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 20))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
                            .rounding(Rounding::same(8.0));

                            if ui.add(ai_btn).on_hover_text("Generate AI funscript for this video").clicked() {
                                events.push(PlayerEvent::OpenAiDialog(vid_path.clone()));
                            }
                        }
                    });
                });
            });
        }

        // 7. Floating Bottom OSD Bar (Full-width Timeline + Controls)
        if osd_alpha > 0.01 {
            let bot_margin = if is_fullscreen { 24.0 } else { 14.0 };
            let bot_w = (screen_rect.width() - 40.0).clamp(400.0, 1300.0);
            let bot_h = 96.0;
            let bot_rect = Rect::from_center_size(
                Pos2::new(screen_rect.center().x, screen_rect.max.y - bot_margin - bot_h / 2.0),
                Vec2::new(bot_w, bot_h),
            );

            let bg_a = (225.0 * osd_alpha) as u8;
            let stroke_a = (55.0 * osd_alpha) as u8;
            ui.painter().rect_filled(bot_rect, 14.0, Color32::from_rgba_unmultiplied(10, 14, 24, bg_a));
            ui.painter().rect_stroke(bot_rect, 14.0, Stroke::new(1.0_f32, Color32::from_white_alpha(stroke_a)));

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(bot_rect.shrink(10.0)), |bot_ui| {
                // ROW 1: Heatmap Timeline Widget
                let cache_secs = embedded_player.as_ref().and_then(|p| p.get_demuxer_cache_time());
                let timeline = TimelineWidget::new(cur_secs, dur_secs, metrics)
                    .buffer_secs(cache_secs)
                    .track_height(28.0);

                let action = timeline.show(bot_ui);
                if action.drag_started {
                    events.push(PlayerEvent::SetScrubbing(true));
                }
                if let Some(seek_s) = action.seek_to_sec {
                    events.push(PlayerEvent::SeekAbsolute(seek_s));
                }
                if let Some(loop_a) = action.set_loop_a {
                    events.push(PlayerEvent::SetLoopA(loop_a));
                }
                if let Some(loop_b) = action.set_loop_b {
                    events.push(PlayerEvent::SetLoopB(loop_b));
                }
                if action.clear_loop {
                    events.push(PlayerEvent::ClearLoop);
                }
                if action.drag_stopped {
                    events.push(PlayerEvent::SetScrubbing(false));
                }

                bot_ui.add_space(4.0);

                // ROW 2: Playback Transport Controls
                bot_ui.horizontal_centered(|ui| {
                    // Left Transport Controls
                    if ui.button(RichText::new("⏮").size(14.0)).on_hover_text("Previous video [P]").clicked() {
                        events.push(PlayerEvent::PlayPrev);
                    }
                    if ui.button(RichText::new("⏪ -5s").size(11.5)).on_hover_text("Seek back 5 seconds [←]").clicked() {
                        events.push(PlayerEvent::SeekRelative(-5.0));
                    }

                    // Primary Play/Pause Button with glowing accent
                    let (play_icon, play_bg, play_border) = if mpv_stat.paused {
                        ("▶ Play", Color32::from_rgb(2, 132, 199), Color32::from_rgb(0, 240, 255))
                    } else {
                        ("⏸ Pause", Color32::from_rgb(180, 83, 9), Color32::from_rgb(245, 158, 11))
                    };

                    let play_btn = egui::Button::new(
                        RichText::new(play_icon).color(Color32::WHITE).strong().size(13.0)
                    )
                    .fill(play_bg)
                    .stroke(Stroke::new(1.2_f32, play_border))
                    .rounding(Rounding::same(10.0));

                    if ui.add(play_btn).on_hover_text("Play/Pause [Space]").clicked() {
                        events.push(PlayerEvent::TogglePause);
                    }

                    if ui.button(RichText::new("+5s ⏩").size(11.5)).on_hover_text("Seek forward 5 seconds [→]").clicked() {
                        events.push(PlayerEvent::SeekRelative(5.0));
                    }
                    if ui.button(RichText::new("⏭").size(14.0)).on_hover_text("Next video [N]").clicked() {
                        events.push(PlayerEvent::PlayNext);
                    }

                    ui.add_space(6.0);

                    // Timecode display
                    let cur_str = format_time(cur_secs);
                    let dur_str = format_time(dur_secs);
                    let rem_str = format!("-{}", format_time((dur_secs - cur_secs).max(0.0)));
                    ui.label(RichText::new(cur_str).size(12.5).strong().color(Color32::from_rgb(0, 240, 255)));
                    ui.label(RichText::new(format!("/ {} ({})", dur_str, rem_str)).size(11.0).color(Color32::from_rgb(148, 163, 184)));

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Volume slider & speaker mute toggle
                    let vol_icon = if volume <= 0.0 { "🔇" } else if volume < 50.0 { "🔉" } else { "🔊" };
                    if ui.button(RichText::new(vol_icon).size(13.0)).on_hover_text("Click to mute/unmute").clicked() {
                        if volume > 0.0 {
                            events.push(PlayerEvent::SetVolume(0.0));
                        } else {
                            events.push(PlayerEvent::SetVolume(100.0));
                        }
                    }

                    let mut vol = volume;
                    let vol_slider = egui::Slider::new(&mut vol, 0.0..=100.0)
                        .show_value(false)
                        .trailing_fill(true);
                    if ui.add_sized([75.0, 16.0], vol_slider).changed() {
                        events.push(PlayerEvent::SetVolume(vol));
                    }

                    // Center: Live Mini Motor Status Badges
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // Edge Tip
                    ui.horizontal(|ui| {
                        let e1_pct = (metrics.edge_m1_power * 100.0).round() as u8;
                        ui.label(RichText::new(format!("E1: {}%", e1_pct)).size(11.0).strong().color(Color32::from_rgb(0, 240, 255)));
                    });
                    // Edge Base
                    ui.horizontal(|ui| {
                        let e2_pct = (metrics.edge_m2_power * 100.0).round() as u8;
                        ui.label(RichText::new(format!("E2: {}%", e2_pct)).size(11.0).strong().color(Color32::from_rgb(41, 121, 255)));
                    });
                    // Gush
                    ui.horizontal(|ui| {
                        let g1_pct = (metrics.gush_m1_power * 100.0).round() as u8;
                        ui.label(RichText::new(format!("G1: {}%", g1_pct)).size(11.0).strong().color(Color32::from_rgb(244, 63, 94)));
                    });

                    // Right Actions: Shuffle, Speed, Fullscreen
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Fullscreen button
                        let fs_icon = if is_fullscreen { "⛶ Exit" } else { "⛶ Fullscreen" };
                        if ui.button(RichText::new(fs_icon).size(11.5).strong()).on_hover_text("Toggle fullscreen [F]").clicked() {
                            events.push(PlayerEvent::ToggleFullscreen);
                        }

                        // Speed dropdown
                        egui::ComboBox::from_id_salt("bot_speed_combo")
                            .selected_text(format!("{:.2}x", mpv_stat.speed))
                            .show_ui(ui, |ui| {
                                for &spd in &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
                                    if ui.selectable_label((mpv_stat.speed - spd).abs() < 0.05, format!("{}x", spd)).clicked() {
                                        events.push(PlayerEvent::SetSpeed(spd));
                                    }
                                }
                            });

                        // Shuffle toggle
                        let shuffle_col = if shuffle_mode { Color32::from_rgb(52, 211, 153) } else { Color32::from_rgb(148, 163, 184) };
                        if ui.button(RichText::new("🔀").color(shuffle_col).size(12.0)).on_hover_text("Toggle shuffle mode [S]").clicked() {
                            events.push(PlayerEvent::ToggleShuffle);
                        }

                        // A/B Loop markers
                        if metrics.a_b_loop.is_some() {
                            if ui.small_button("↺ Clear Loop").on_hover_text("Clear A/B loop [\\]").clicked() {
                                events.push(PlayerEvent::ClearLoop);
                            }
                        }
                        if ui.small_button("[B]").on_hover_text("Set Loop Point B [O]").clicked() {
                            events.push(PlayerEvent::SetLoopB(cur_secs));
                        }
                        if ui.small_button("[A]").on_hover_text("Set Loop Point A [I]").clicked() {
                            events.push(PlayerEvent::SetLoopA(cur_secs));
                        }
                    });
                });
            });
        }

        events
    }
}

fn render_volume_hud(painter: &egui::Painter, video_rect: Rect, hud_time: Instant, hud_vol: f64) {
    let elapsed = hud_time.elapsed().as_secs_f32();
    if elapsed < 1.5 {
        let alpha = ((1.5 - elapsed) / 0.3).clamp(0.0, 1.0);
        let hud_w = 170.0;
        let hud_h = 38.0;
        let hud_rect = Rect::from_center_size(
            Pos2::new(video_rect.center().x, video_rect.min.y + 44.0),
            Vec2::new(hud_w, hud_h),
        );
        let bg_col = Color32::from_black_alpha((220.0 * alpha) as u8);
        painter.rect_filled(hud_rect, 8.0, bg_col);
        painter.rect_stroke(hud_rect, 8.0, Stroke::new(1.0_f32, Color32::from_white_alpha((70.0 * alpha) as u8)));

        let text_col = Color32::from_white_alpha((255.0 * alpha) as u8);
        let vol_icon = if hud_vol <= 0.0 { "🔇" } else if hud_vol < 50.0 { "🔉" } else { "🔊" };
        painter.text(
            Pos2::new(hud_rect.min.x + 14.0, hud_rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{} {:.0}%", vol_icon, hud_vol),
            egui::FontId::proportional(13.5),
            text_col,
        );

        let bar_bg = Rect::from_min_max(
            Pos2::new(hud_rect.min.x + 85.0, hud_rect.center().y - 3.5),
            Pos2::new(hud_rect.max.x - 14.0, hud_rect.center().y + 3.5),
        );
        painter.rect_filled(bar_bg, 3.0, Color32::from_black_alpha((160.0 * alpha) as u8));
        let fill_w = bar_bg.width() * (hud_vol as f32 / 100.0).clamp(0.0, 1.0);
        let bar_fill = Rect::from_min_max(bar_bg.min, Pos2::new(bar_bg.min.x + fill_w, bar_bg.max.y));
        painter.rect_filled(bar_fill, 3.0, Color32::from_rgba_unmultiplied(0, 240, 255, (255.0 * alpha) as u8));
    }
}
