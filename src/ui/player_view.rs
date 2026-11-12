use crate::config::{AspectRatioMode, PlaybackRepeatMode};
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::{ConnectionStatus, IntifaceState};
use crate::mpv_controller::MpvStatus;
use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use crate::ui::osd::OsdController;
use crate::ui::theme::{COLOR_AMBER, COLOR_CYAN, COLOR_ROSE};
use crate::ui::timeline::{format_time, TimelineWidget};
use egui::{Color32, Context, Pos2, Rect, RichText, Rounding, Stroke, Ui, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Texture UV coordinates for libmpv OpenGL FBO rendering into egui.
/// Vertically inverted to align OpenGL bottom-left origin with egui top-left origin.
const VIDEO_TEXTURE_UV: Rect = Rect::from_min_max(egui::pos2(0.0, 1.0), egui::pos2(1.0, 0.0));

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    ReturnToLibrary,
    TogglePause,
    CanvasSingleClick,
    SeekAbsolute(f64),
    SetVolume(f64),
    AdjustVolume(f64),
    ToggleFullscreen,
    PlayNext,
    PlayPrev,
    ToggleShuffle,
    CycleRepeatMode,
    SetSpeed(f64),
    ToggleToysDrawer,
    ToggleShadersDrawer,
    OpenAiDialog(PathBuf),
    TogglePanic,
    SwitchScript(PathBuf),
    SetScrubbing(bool),
    ToggleMute,
    CycleAspectRatio,
    ToggleQueueDrawer,
    SetLoopA(f64),
    SetLoopB(f64),
    ClearLoop,
    SetAudioTrack(i64),
    AdjustAudioDelay(f64),
    SetSubtitleTrack(i64),
    AdjustSubtitleDelay(f64),
    PickExternalSubtitle,
    PickExternalFunscript,
    FrameStepForward,
    FrameStepBack,
    TakeScreenshot,
    OpenSettings,
}

fn render_audio_menu_contents(
    ui: &mut Ui,
    player: &EmbeddedPlayer,
    events: &mut Vec<PlayerEvent>,
    close_on_pick: bool,
) {
    let audio_tracks = player.get_audio_tracks();
    if audio_tracks.is_empty() {
        ui.label(RichText::new("No selectable audio streams").size(11.0).color(Color32::GRAY));
    } else {
        for track in audio_tracks {
            if ui.selectable_label(track.is_selected, track.display_name()).clicked() {
                events.push(PlayerEvent::SetAudioTrack(track.id));
                if close_on_pick {
                    ui.close_menu();
                }
            }
        }
    }
    ui.separator();
    let cur_audio_delay = player.get_audio_delay();
    ui.label(
        RichText::new(format!("Audio Delay: {:+.2}s", cur_audio_delay))
            .size(11.0)
            .color(Color32::from_rgb(148, 163, 184)),
    );
    ui.horizontal(|ui| {
        if ui.small_button("-100ms").clicked() {
            events.push(PlayerEvent::AdjustAudioDelay(-0.100));
        }
        if ui.small_button("+100ms").clicked() {
            events.push(PlayerEvent::AdjustAudioDelay(0.100));
        }
        if cur_audio_delay.abs() > 0.001 && ui.small_button("Reset").clicked() {
            events.push(PlayerEvent::AdjustAudioDelay(-cur_audio_delay));
        }
    });
}

fn render_subtitle_menu_contents(
    ui: &mut Ui,
    player: &EmbeddedPlayer,
    events: &mut Vec<PlayerEvent>,
    close_on_pick: bool,
) {
    let sub_tracks = player.get_subtitle_tracks();
    let has_selected_sub = sub_tracks.iter().any(|t| t.is_selected);
    if ui.selectable_label(!has_selected_sub, "Disable Subtitles").clicked() {
        events.push(PlayerEvent::SetSubtitleTrack(0));
        if close_on_pick {
            ui.close_menu();
        }
    }
    if !sub_tracks.is_empty() {
        ui.separator();
        for track in sub_tracks {
            if ui.selectable_label(track.is_selected, track.display_name()).clicked() {
                events.push(PlayerEvent::SetSubtitleTrack(track.id));
                if close_on_pick {
                    ui.close_menu();
                }
            }
        }
    }
    ui.separator();
    if ui.button("📂 Load Subtitle...").clicked() {
        events.push(PlayerEvent::PickExternalSubtitle);
        if close_on_pick {
            ui.close_menu();
        }
    }
    ui.separator();
    let cur_sub_delay = player.get_subtitle_delay();
    ui.label(
        RichText::new(format!("Sub Delay: {:+.2}s", cur_sub_delay))
            .size(11.0)
            .color(Color32::from_rgb(148, 163, 184)),
    );
    ui.horizontal(|ui| {
        if ui.small_button("-100ms").clicked() {
            events.push(PlayerEvent::AdjustSubtitleDelay(-0.100));
        }
        if ui.small_button("+100ms").clicked() {
            events.push(PlayerEvent::AdjustSubtitleDelay(0.100));
        }
        if cur_sub_delay.abs() > 0.001 && ui.small_button("Reset").clicked() {
            events.push(PlayerEvent::AdjustSubtitleDelay(-cur_sub_delay));
        }
    });
}

pub struct PlayerView;

/// Sleek top-bar dropdown menu button matching the standard 26px pill button aesthetic.
fn top_bar_dropdown_button(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    tooltip: &str,
    menu_contents: impl FnOnce(&mut Ui),
) -> egui::Response {
    let popup_id = ui.make_persistent_id(id_salt);
    let is_open = ui.memory(|mem| mem.is_popup_open(popup_id));
    let color = if is_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_rgb(180, 195, 215) };
    let bg = if is_open { Color32::from_rgba_unmultiplied(0, 240, 255, 30) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) };
    let stroke = Stroke::new(1.0_f32, if is_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_white_alpha(25) });

    let btn = egui::Button::new(
        RichText::new(format!("{} 🔻", label)).color(color).size(11.0).strong()
    )
    .fill(bg)
    .stroke(stroke)
    .rounding(Rounding::same(8.0));

    let resp = ui.add_sized([0.0, 26.0], btn).on_hover_text(tooltip);
    if resp.clicked() {
        ui.memory_mut(|mem| mem.toggle_popup(popup_id));
    }
    egui::popup::popup_below_widget(ui, popup_id, &resp, egui::popup::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(180.0);
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            menu_contents(ui);
        });
    });
    resp
}

impl PlayerView {
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        ctx: &Context,
        ui: &mut Ui,
        cur_secs: f64,
        dur_secs: f64,
        volume: f64,
        last_volume_hud: Option<(Instant, f64)>,
        watermark_hud: Option<(Instant, bool)>,
        is_fullscreen: bool,
        aspect_mode: AspectRatioMode,
        embedded_player: &mut Option<EmbeddedPlayer>,
        gl: Option<&glow::Context>,
        metrics: &LivePlaybackMetrics,
        mpv_stat: &MpvStatus,
        intiface_stat: &IntifaceState,
        is_panic: bool,
        shuffle_mode: bool,
        repeat_mode: PlaybackRepeatMode,
        calibration_drawer_open: bool,
        osd: &mut OsdController,
        thumbnails: &Arc<ThumbnailManager>,
        ai_generating_video: Option<&PathBuf>,
    ) -> Vec<PlayerEvent> {
        let mut events = Vec::new();

        let screen_rect = ui.available_rect_before_wrap();

        // 1. Edge-to-edge obsidian letterbox background
        ui.painter().rect_filled(screen_rect, 0.0, Color32::from_rgb(8, 11, 18));

        // 2. Aspect-ratio preserved video frame geometry with selectable modes
        let aspect = match aspect_mode {
            AspectRatioMode::Auto => {
                if let Some(player) = embedded_player.as_ref() {
                    player.video_aspect_ratio()
                } else {
                    16.0 / 9.0
                }
            }
            AspectRatioMode::Ratio16x9 => 16.0 / 9.0,
            AspectRatioMode::Ratio4x3 => 4.0 / 3.0,
            AspectRatioMode::Ratio21x9 => 21.0 / 9.0,
            AspectRatioMode::FillCrop => {
                if let Some(player) = embedded_player.as_ref() {
                    player.video_aspect_ratio()
                } else {
                    16.0 / 9.0
                }
            }
        };

        let video_rect = if aspect_mode == AspectRatioMode::FillCrop {
            let screen_aspect = screen_rect.width() / screen_rect.height().max(1.0);
            let (vid_w, vid_h) = if aspect > screen_aspect {
                (screen_rect.height() * aspect, screen_rect.height())
            } else {
                (screen_rect.width(), screen_rect.width() / aspect)
            };
            Rect::from_center_size(screen_rect.center(), Vec2::new(vid_w, vid_h))
        } else {
            let mut vid_w = screen_rect.width();
            let mut vid_h = vid_w / aspect;
            if vid_h > screen_rect.height() {
                vid_h = screen_rect.height();
                vid_w = vid_h * aspect;
            }
            Rect::from_center_size(screen_rect.center(), Vec2::new(vid_w, vid_h))
        };

        // 3. Render hardware-accelerated frame to FBO
        if let (Some(gl_ctx), Some(player)) = (gl, embedded_player.as_mut()) {
            let p_w = (video_rect.width() * ctx.pixels_per_point()).round() as u32;
            let p_h = (video_rect.height() * ctx.pixels_per_point()).round() as u32;
            let _ = player.render_frame(gl_ctx, p_w, p_h);
        }

        // Draw video texture clipped to screen
        if let Some(player) = embedded_player.as_ref() {
            if let Some(tex_id) = player.egui_texture_id {
                ui.painter().with_clip_rect(screen_rect).image(tex_id, video_rect, VIDEO_TEXTURE_UV, Color32::WHITE);
            }
        }

        // 4. Geometry calculation for top & bottom OSD bars (needed for hover keep-alive)
        let top_bar_margin = if is_fullscreen { 20.0 } else { 12.0 };
        let top_w = (screen_rect.width() - 40.0).clamp(400.0, 1300.0);
        let top_h = 44.0;
        let top_rect = Rect::from_center_size(
            Pos2::new(screen_rect.center().x, screen_rect.min.y + top_bar_margin + top_h / 2.0),
            Vec2::new(top_w, top_h),
        );

        let bot_margin = if is_fullscreen { 24.0 } else { 14.0 };
        let bot_w = (screen_rect.width() - 40.0).clamp(400.0, 1300.0);
        let bot_h = 96.0;
        let bot_rect = Rect::from_center_size(
            Pos2::new(screen_rect.center().x, screen_rect.max.y - bot_margin - bot_h / 2.0),
            Vec2::new(bot_w, bot_h),
        );

        // Keep OSD visible if calibration drawer is open, OR if mouse is hovering top or bottom bar
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let hovering_bars = pointer_pos.map_or(false, |p| top_rect.contains(p) || bot_rect.contains(p));
        let is_interacting = calibration_drawer_open || hovering_bars;
        osd.is_interacting = is_interacting;
        let osd_alpha = osd.update(ctx, metrics.is_playing, is_fullscreen, pointer_pos.is_some());

        // Mouse Gestures on Video Canvas
        let response = ui.interact(screen_rect, ui.id().with("video_canvas_interaction"), egui::Sense::click());
        let is_double = response.double_clicked()
            || (response.hovered() && ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)));

        if is_double {
            events.push(PlayerEvent::ToggleFullscreen);
        } else if response.clicked_by(egui::PointerButton::Middle) {
            // Middle mouse click instantly toggles pause
            events.push(PlayerEvent::TogglePause);
        } else if response.clicked() {
            events.push(PlayerEvent::CanvasSingleClick);
        }

        // Right-Click Context Menu on Video Canvas
        response.context_menu(|ui| {
            ui.set_min_width(210.0);
            let pause_label = if mpv_stat.paused { "▶ Play [Space]" } else { "⏸ Pause [Space]" };
            if ui.button(pause_label).clicked() {
                events.push(PlayerEvent::TogglePause);
                ui.close_menu();
            }
            if ui.button("◀| Step Back [,]").clicked() {
                events.push(PlayerEvent::FrameStepBack);
                ui.close_menu();
            }
            if ui.button("|▶ Step Forward [.]").clicked() {
                events.push(PlayerEvent::FrameStepForward);
                ui.close_menu();
            }
            let fs_label = if is_fullscreen { "⛶ Exit Fullscreen [F]" } else { "⛶ Fullscreen [F]" };
            if ui.button(fs_label).clicked() {
                events.push(PlayerEvent::ToggleFullscreen);
                ui.close_menu();
            }
            if ui.button("🖥 Save Screenshot [S]").clicked() {
                events.push(PlayerEvent::TakeScreenshot);
                ui.close_menu();
            }
            ui.separator();

            // A-B Loop Controls (F-16)
            ui.menu_button("🔁 A-B Loop", |ui| {
                if ui.button(format!("Set Loop Point A ({:.2}s) [ [ ]", cur_secs)).clicked() {
                    events.push(PlayerEvent::SetLoopA(cur_secs));
                    ui.close_menu();
                }
                if ui.button(format!("Set Loop Point B ({:.2}s) [ ] ]", cur_secs)).clicked() {
                    events.push(PlayerEvent::SetLoopB(cur_secs));
                    ui.close_menu();
                }
                if metrics.a_b_loop.is_some() {
                    ui.separator();
                    if ui.button("Clear Loop [ \\ ]").clicked() {
                        events.push(PlayerEvent::ClearLoop);
                        ui.close_menu();
                    }
                }
            });

            if ui.button("📂 Load Funscript...").clicked() {
                events.push(PlayerEvent::PickExternalFunscript);
                ui.close_menu();
            }

            // Audio Track Selection & Delay
            if let Some(player) = embedded_player.as_ref() {
                ui.menu_button("🔊 Audio Stream", |ui| {
                    render_audio_menu_contents(ui, player, &mut events, true);
                });

                // Subtitle Track Selection, External Load & Sync Delay
                ui.menu_button("💬 Subtitles", |ui| {
                    render_subtitle_menu_contents(ui, player, &mut events, true);
                });
            }

            ui.separator();
            if ui.button(format!("📐 Aspect: {} [A]", aspect_mode.display_name())).clicked() {
                events.push(PlayerEvent::CycleAspectRatio);
                ui.close_menu();
            }
            if ui.button(format!("🔁 Repeat: {} [R]", repeat_mode.display_name())).clicked() {
                events.push(PlayerEvent::CycleRepeatMode);
                ui.close_menu();
            }
            ui.menu_button("⏱ Playback Speed", |ui| {
                for spd in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
                    if ui.selectable_label((mpv_stat.speed - spd).abs() < 0.05, format!("{:.2}x", spd)).clicked() {
                        events.push(PlayerEvent::SetSpeed(spd));
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            if ui.button("⚡ Toys & Calibration Drawer").clicked() {
                events.push(PlayerEvent::ToggleToysDrawer);
                ui.close_menu();
            }
            if ui.button("🎨 Video Shaders").clicked() {
                events.push(PlayerEvent::ToggleShadersDrawer);
                ui.close_menu();
            }
            if ui.button("⚙ Application Settings...").clicked() {
                events.push(PlayerEvent::OpenSettings);
                ui.close_menu();
            }
            ui.separator();
            if ui.button(RichText::new("⏹ EMERGENCY STOP [Shift+Esc / X]").color(Color32::from_rgb(239, 68, 68)).strong()).clicked() {
                events.push(PlayerEvent::TogglePanic);
                ui.close_menu();
            }
        });

        // Centered Animated Watermark HUD Badge (Play / Pause pulses)
        if let Some((hud_time, is_paused)) = watermark_hud {
            let elapsed = hud_time.elapsed().as_secs_f32();
            if elapsed < 0.45 {
                ctx.request_repaint();
                let alpha = (1.0 - elapsed / 0.45).clamp(0.0, 1.0);
                let scale = 1.0 + elapsed * 0.35;
                let size = 70.0 * scale;
                let bg_col = Color32::from_rgba_unmultiplied(12, 18, 30, (190.0 * alpha) as u8);
                ui.painter().circle_filled(screen_rect.center(), size / 2.0, bg_col);
                ui.painter().circle_stroke(
                    screen_rect.center(),
                    size / 2.0,
                    Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, (220.0 * alpha) as u8)),
                );
                let icon = if is_paused { "⏸" } else { "▶" };
                let font_size = 30.0 * scale;
                ui.painter().text(
                    screen_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    icon,
                    egui::FontId::proportional(font_size),
                    Color32::from_rgba_unmultiplied(255, 255, 255, (240.0 * alpha) as u8),
                );
            }
        }

        // Mouse wheel volume control on video canvas (playing or paused)
        // Active whenever hovering the video, excluding floating top/bottom bars when visible and open popovers/drawers
        let is_over_bars = osd_alpha > 0.05 && pointer_pos.map_or(false, |p| top_rect.contains(p) || bot_rect.contains(p));
        let is_over_drawers = calibration_drawer_open
            && pointer_pos.map_or(false, |p| p.x > screen_rect.max.x - 560.0 && p.y < screen_rect.min.y + 800.0);
        let in_screen = pointer_pos.map_or(false, |p| screen_rect.contains(p));
        if (response.hovered() || in_screen) && !is_over_bars && !is_over_drawers {
            let scroll_y = ui.input(|i| i.raw_scroll_delta.y);
            if scroll_y.abs() > 0.5 {
                let delta = if scroll_y.abs() >= 8.0 {
                    scroll_y.signum() as f64 * 5.0
                } else {
                    (scroll_y as f64 * 0.4).clamp(-2.5, 2.5)
                };
                events.push(PlayerEvent::AdjustVolume(delta));
            }
        }

        // Floating Volume HUD overlay
        if let Some((hud_time, hud_vol)) = last_volume_hud {
            if hud_time.elapsed().as_secs_f32() < 1.5 {
                ctx.request_repaint();
            }
            render_volume_hud(&ui.painter(), video_rect, hud_time, hud_vol);
        }

        // Overlays: drag-and-drop
        osd.render_drag_drop_overlay(ctx, video_rect);

        // 5. Floating Top OSD Bar
        if osd_alpha > 0.01 {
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
                            .size(11.5),
                    )
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                    .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                    .rounding(Rounding::same(8.0));

                    if ui.add_sized([0.0, 26.0], back_btn).on_hover_text("Return to Media Library").clicked() {
                        events.push(PlayerEvent::ReturnToLibrary);
                    }

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Video Title
                    let is_compact = screen_rect.width() < 960.0;
                    let title_reserved = if is_compact { 380.0 } else { 520.0 };
                    let avail_title_w = (ui.available_width() - title_reserved).clamp(60.0, 320.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(avail_title_w, ui.available_height()),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(
                                RichText::new(&metrics.current_title).strong().size(13.0).color(Color32::WHITE)
                            ).truncate())
                            .on_hover_text(&metrics.current_title);
                        },
                    );

                    if metrics.has_primary_script || metrics.available_scripts.len() > 1 {
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                    }

                    // Script Selector / Badge (also allows loading external funscript)
                    if !metrics.available_scripts.is_empty() || metrics.has_primary_script {
                        let cur_name = metrics
                            .current_primary_script_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("Script");

                        let mut switch_to = None;
                        let mut pick_ext = false;
                        top_bar_dropdown_button(
                            ui,
                            "player_top_script_dropdown",
                            &format!("⚡ {}", cur_name),
                            "Switch or load funscript",
                            |ui| {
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
                                ui.separator();
                                if ui.button("📂 Load Funscript...").clicked() {
                                    pick_ext = true;
                                }
                            },
                        );

                        if let Some(new_s) = switch_to {
                            events.push(PlayerEvent::SwitchScript(new_s));
                        }
                        if pick_ext {
                            events.push(PlayerEvent::PickExternalFunscript);
                        }
                    } else if !is_compact {
                        let script_btn = egui::Button::new(
                            RichText::new("📂 Script").color(Color32::from_rgb(180, 195, 215)).size(11.0).strong(),
                        )
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                        .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                        .rounding(Rounding::same(8.0));
                        if ui.add_sized([0.0, 26.0], script_btn).on_hover_text("Load an external .funscript file").clicked() {
                            events.push(PlayerEvent::PickExternalFunscript);
                        }
                    }

                    // Active Multi-Axis Live Telemetry Badges (F-21, hidden on compact displays)
                    if !is_compact {
                        for (axis_name, &pos_pct) in &metrics.axis_positions {
                            let pct_100 = (pos_pct * 100.0).round() as u8;
                            let badge_txt = format!("{}: {}%", axis_name.to_uppercase(), pct_100);
                            let badge_col = match axis_name.as_str() {
                                "roll" => Color32::from_rgb(0, 240, 255),
                                "pitch" => Color32::from_rgb(245, 158, 11),
                                "surge" => Color32::from_rgb(168, 85, 247),
                                "sway" => Color32::from_rgb(52, 211, 153),
                                _ => Color32::from_rgb(244, 63, 94),
                            };
                            ui.label(RichText::new(badge_txt).size(10.5).color(badge_col).strong());
                        }
                    }

                    // Right Actions
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Emergency Panic Stop Button (using ⏹ to avoid □ tofu boxes)
                        let (panic_txt, panic_bg, panic_border) = if is_panic {
                            ("⚠ RESUME", Color32::from_rgb(180, 83, 9), Color32::from_rgb(245, 158, 11))
                        } else {
                            ("⏹ STOP", Color32::from_rgb(185, 28, 28), Color32::from_rgb(239, 68, 68))
                        };

                        let panic_btn = egui::Button::new(
                            RichText::new(panic_txt).color(Color32::WHITE).strong().size(11.0)
                        )
                        .fill(panic_bg)
                        .stroke(Stroke::new(1.0_f32, panic_border))
                        .rounding(Rounding::same(8.0));

                        if ui.add_sized([0.0, 26.0], panic_btn).on_hover_text("Emergency stop all haptic toys [Shift+Esc / X]").clicked() {
                            events.push(PlayerEvent::TogglePanic);
                        }

                        ui.add_space(3.0);
                        ui.separator();
                        ui.add_space(3.0);

                        // Settings Page Button
                        let settings_btn = egui::Button::new(
                            RichText::new("⚙").color(Color32::from_rgb(180, 195, 215)).size(12.0).strong()
                        )
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                        .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                        .rounding(Rounding::same(8.0));

                        if ui.add_sized([28.0, 26.0], settings_btn).on_hover_text("Open Application Settings").clicked() {
                            events.push(PlayerEvent::OpenSettings);
                        }

                        ui.add_space(3.0);

                        if is_compact {
                            // Responsive compact collapse menu for smaller viewports (< 960px)
                            let mut compact_events: Vec<PlayerEvent> = Vec::new();
                            top_bar_dropdown_button(
                                ui,
                                "player_top_more_dropdown",
                                "» More",
                                "Queue, Subtitles, Audio, Shaders, Aspect Ratio, Screenshot & Script tools",
                                |ui| {
                                    if ui.button("📑 Queue [Q]").clicked() {
                                        compact_events.push(PlayerEvent::ToggleQueueDrawer);
                                    }
                                    if ui.button("🎨 Video Shaders").clicked() {
                                        compact_events.push(PlayerEvent::ToggleShadersDrawer);
                                    }
                                    if ui.button(format!("📐 Aspect: {} [A]", aspect_mode.display_name())).clicked() {
                                        compact_events.push(PlayerEvent::CycleAspectRatio);
                                    }
                                    if ui.button(format!("🔁 Repeat: {} [R]", repeat_mode.display_name())).clicked() {
                                        compact_events.push(PlayerEvent::CycleRepeatMode);
                                    }
                                    if ui.button("🖥 Save Screenshot [S]").clicked() {
                                        compact_events.push(PlayerEvent::TakeScreenshot);
                                    }
                                    if ui.button("📂 Load Funscript...").clicked() {
                                        compact_events.push(PlayerEvent::PickExternalFunscript);
                                    }
                                    if let Some(player) = embedded_player.as_ref() {
                                        ui.separator();
                                        ui.menu_button("💬 Subtitles", |ui| {
                                            render_subtitle_menu_contents(ui, player, &mut compact_events, true);
                                        });
                                        ui.menu_button("🔊 Audio Stream", |ui| {
                                            render_audio_menu_contents(ui, player, &mut compact_events, true);
                                        });
                                    }
                                },
                            );
                            events.extend(compact_events);
                            ui.add_space(3.0);
                        } else {
                            // In-Player Queue Drawer Button
                            let q_btn = egui::Button::new(
                                RichText::new("📑 Queue").color(Color32::from_rgb(180, 195, 215)).size(11.0).strong()
                            )
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));

                            if ui.add_sized([0.0, 26.0], q_btn).on_hover_text("Open In-Player Queue Drawer [Q]").clicked() {
                                events.push(PlayerEvent::ToggleQueueDrawer);
                            }

                            ui.add_space(3.0);

                            // Subtitle & Audio Selectors in Top Bar
                            if let Some(player) = embedded_player.as_ref() {
                                let sub_tracks = player.get_subtitle_tracks();
                                let sel_sub = sub_tracks.iter().find(|t| t.is_selected);
                                let sub_title = sel_sub.map(|s| s.display_name()).unwrap_or_else(|| "Off".to_string());

                                let mut sub_events: Vec<PlayerEvent> = Vec::new();
                                top_bar_dropdown_button(
                                    ui,
                                    "top_osd_sub_dropdown",
                                    &format!("💬 Subs: {}", sub_title),
                                    "Subtitles, external load & sync delay",
                                    |ui| {
                                        render_subtitle_menu_contents(ui, player, &mut sub_events, false);
                                    },
                                );
                                events.extend(sub_events);

                                ui.add_space(3.0);

                                let audio_tracks = player.get_audio_tracks();
                                let sel_audio = audio_tracks.iter().find(|t| t.is_selected);
                                let audio_title = sel_audio.map(|a| a.display_name()).unwrap_or_else(|| "Default".to_string());

                                let mut audio_events: Vec<PlayerEvent> = Vec::new();
                                top_bar_dropdown_button(
                                    ui,
                                    "top_osd_audio_dropdown",
                                    &format!("🔊 Audio: {}", audio_title),
                                    "Audio stream & sync delay",
                                    |ui| {
                                        render_audio_menu_contents(ui, player, &mut audio_events, false);
                                    },
                                );
                                events.extend(audio_events);

                                ui.add_space(3.0);
                            }

                            // Aspect Ratio Toggle Button
                            let ar_btn = egui::Button::new(
                                RichText::new(format!("📐 {}", aspect_mode.display_name())).color(Color32::from_rgb(180, 195, 215)).size(11.0).strong()
                            )
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));

                            if ui.add_sized([0.0, 26.0], ar_btn).on_hover_text("Cycle Aspect Ratio Mode [A]").clicked() {
                                events.push(PlayerEvent::CycleAspectRatio);
                            }

                            ui.add_space(3.0);

                            // Shaders Tab Toggle Button inside Live Tuning Drawer
                            let shaders_btn = egui::Button::new(
                                RichText::new("🎨 Shaders").color(Color32::from_rgb(180, 195, 215)).size(11.5).strong()
                            )
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));

                            if ui.add_sized([0.0, 26.0], shaders_btn).on_hover_text("Open video picture & shader controls").clicked() {
                                events.push(PlayerEvent::ToggleShadersDrawer);
                            }

                            ui.add_space(3.0);
                        }

                        // Toy Calibration Drawer Toggle Button
                        let dev_badge = format!("⚡ Toys ({})", intiface_stat.devices.len());
                        let calib_color = if calibration_drawer_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_rgb(180, 195, 215) };
                        let calib_btn = egui::Button::new(
                            RichText::new(dev_badge).color(calib_color).size(11.5).strong()
                        )
                        .fill(if calibration_drawer_open { Color32::from_rgba_unmultiplied(0, 240, 255, 30) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) })
                        .stroke(Stroke::new(1.0_f32, if calibration_drawer_open { Color32::from_rgb(0, 240, 255) } else { Color32::from_white_alpha(25) }))
                        .rounding(Rounding::same(8.0));

                        if ui.add_sized([0.0, 26.0], calib_btn).on_hover_text("Open Live Haptic & Motor Calibration Drawer").clicked() {
                            events.push(PlayerEvent::ToggleToysDrawer);
                        }

                        ui.add_space(3.0);

                        // Intiface Connection Pill
                        let (pill_txt, pill_col, pill_bg) = match intiface_stat.status {
                            ConnectionStatus::Connected => {
                                let ping = match intiface_stat.ping_ms {
                                    Some(p) => format!(" • {}ms", p),
                                    None => String::new(),
                                };
                                (format!("• Synced{}", ping), Color32::from_rgb(52, 211, 153), Color32::from_rgb(6, 78, 59))
                            }
                            ConnectionStatus::Connecting => ("• Connecting...".to_string(), Color32::from_rgb(250, 204, 21), Color32::from_rgb(113, 63, 18)),
                            ConnectionStatus::Reconnecting => ("• Reconnecting...".to_string(), Color32::from_rgb(251, 146, 60), Color32::from_rgb(124, 45, 18)),
                            ConnectionStatus::Disconnected => ("• Offline".to_string(), Color32::from_rgb(248, 113, 113), Color32::from_rgb(127, 29, 29)),
                        };

                        let pill_btn = egui::Button::new(
                            RichText::new(pill_txt).color(pill_col).strong().size(11.0)
                        )
                        .fill(pill_bg)
                        .stroke(Stroke::new(1.0_f32, pill_col.gamma_multiply(0.4)))
                        .rounding(Rounding::same(8.0));

                        if ui.add_sized([0.0, 26.0], pill_btn).on_hover_text("Toggle Hardware Calibration").clicked() {
                            events.push(PlayerEvent::ToggleToysDrawer);
                        }

                        ui.add_space(3.0);

                        // AI Generation shortcut / Live background indicator
                        if let Some(ref vid_path) = metrics.current_video_path {
                            let is_generating_this = ai_generating_video == Some(vid_path);
                            let (btn_txt, btn_bg, btn_stroke, tooltip) = if is_generating_this {
                                let time = ctx.input(|i| i.time);
                                let pulse = ((time * 4.0).sin() * 0.5 + 0.5) as f32;
                                let a = (40.0 + 50.0 * pulse) as u8;
                                (
                                    "⏱ Generating AI...",
                                    Color32::from_rgba_unmultiplied(0, 240, 255, a),
                                    Color32::from_rgb(0, 240, 255),
                                    "AI funscript generation in progress in background... Click to view details",
                                )
                            } else {
                                (
                                    "✨ AI",
                                    Color32::from_rgba_unmultiplied(0, 240, 255, 20),
                                    Color32::from_rgba_unmultiplied(0, 240, 255, 60),
                                    "Generate AI funscript for this video",
                                )
                            };

                            let ai_btn = egui::Button::new(
                                RichText::new(btn_txt).color(Color32::from_rgb(0, 240, 255)).size(11.0).strong()
                            )
                            .fill(btn_bg)
                            .stroke(Stroke::new(1.0_f32, btn_stroke))
                            .rounding(Rounding::same(8.0));

                            if ui.add_sized([0.0, 26.0], ai_btn).on_hover_text(tooltip).clicked() {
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
                let current_video_path = metrics.current_video_path.as_deref();
                let timeline = TimelineWidget::new(cur_secs, dur_secs, metrics)
                    .buffer_secs(cache_secs)
                    .track_height(30.0)
                    .thumbnail_manager(Some(thumbnails), current_video_path);

                let action = timeline.show(bot_ui);
                if action.drag_started {
                    events.push(PlayerEvent::SetScrubbing(true));
                }
                if let Some(seek_s) = action.seek_to_sec {
                    events.push(PlayerEvent::SeekAbsolute(seek_s));
                }
                if action.drag_stopped {
                    events.push(PlayerEvent::SetScrubbing(false));
                }

                bot_ui.add_space(4.0);

                // ROW 2: Playback Transport Controls
                bot_ui.horizontal_centered(|ui| {
                    let nav_btn = |icon: &'static str| {
                        egui::Button::new(RichText::new(icon).size(13.0).color(Color32::from_rgb(220, 230, 245)))
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0))
                    };

                    // Left Transport Controls
                    if ui.add_sized([28.0, 28.0], nav_btn("⏮")).on_hover_text("Previous video [P]").clicked() {
                        events.push(PlayerEvent::PlayPrev);
                    }
                    if ui.add_sized([28.0, 28.0], nav_btn("◀|")).on_hover_text("Step backward 1 frame [,]").clicked() {
                        events.push(PlayerEvent::FrameStepBack);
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

                    if ui.add_sized([0.0, 28.0], play_btn).on_hover_text("Play/Pause [Space]").clicked() {
                        events.push(PlayerEvent::TogglePause);
                    }

                    if ui.add_sized([28.0, 28.0], nav_btn("|▶")).on_hover_text("Step forward 1 frame [.]").clicked() {
                        events.push(PlayerEvent::FrameStepForward);
                    }
                    if ui.add_sized([28.0, 28.0], nav_btn("⏭")).on_hover_text("Next video [N]").clicked() {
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

                    let is_compact = screen_rect.width() < 960.0;

                    // Volume slider & speaker mute toggle with hover scroll wheel support
                    let vol_ui_response = ui.horizontal(|ui| {
                        let vol_icon = if volume <= 0.0 { "🔇" } else if volume < 50.0 { "🔉" } else { "🔊" };
                        let vol_btn = egui::Button::new(RichText::new(vol_icon).size(12.5).color(Color32::from_rgb(220, 230, 245)))
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));
                        if ui.add_sized([28.0, 28.0], vol_btn).on_hover_text("Click to mute/unmute [M]").clicked() {
                            events.push(PlayerEvent::ToggleMute);
                        }

                        let mut vol = volume;
                        let vol_slider = egui::Slider::new(&mut vol, 0.0..=100.0)
                            .show_value(false)
                            .trailing_fill(true);
                        let slider_w = if is_compact { 50.0 } else { 70.0 };
                        if ui.add_sized([slider_w, 20.0], vol_slider).changed() {
                            events.push(PlayerEvent::SetVolume(vol));
                        }

                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{:.0}%", volume)).size(11.0).strong().color(Color32::from_rgb(180, 195, 215)));
                    }).response;

                    let is_vol_hovered = vol_ui_response.hovered()
                        || pointer_pos.map_or(false, |p| vol_ui_response.rect.expand(4.0).contains(p));
                    if is_vol_hovered {
                        let scroll_y = ui.input(|i| i.raw_scroll_delta.y);
                        if scroll_y.abs() > 0.5 {
                            let delta = if scroll_y.abs() >= 8.0 {
                                scroll_y.signum() as f64 * 5.0
                            } else {
                                (scroll_y as f64 * 0.4).clamp(-2.5, 2.5)
                            };
                            events.push(PlayerEvent::AdjustVolume(delta));
                        }
                    }

                    // Center: Live Mini Motor Status Badges (hidden on compact displays)
                    if !is_compact {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);

                        let e1_pct = (metrics.edge_m1_power * 100.0).round() as u8;
                        let e2_pct = (metrics.edge_m2_power * 100.0).round() as u8;
                        let g1_pct = (metrics.gush_m1_power * 100.0).round() as u8;

                        let telemetry_pill = |ui: &mut Ui, text: &str, bg: Color32, fg: Color32, tip: &str| {
                            egui::Frame::none()
                                .fill(bg)
                                .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.35)))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(egui::Margin::symmetric(7.0, 3.5))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(text).color(fg).strong().size(10.5))
                                })
                                .response
                                .on_hover_text(tip);
                        };

                        telemetry_pill(
                            ui,
                            &format!("E1: {}%", e1_pct),
                            Color32::from_rgba_unmultiplied(0, 240, 255, 25),
                            COLOR_CYAN,
                            "Edge Motor 1 (Prostate Tip)",
                        );

                        ui.add_space(4.0);

                        telemetry_pill(
                            ui,
                            &format!("E2: {}%", e2_pct),
                            Color32::from_rgba_unmultiplied(245, 158, 11, 25),
                            COLOR_AMBER,
                            "Edge Motor 2 (Perineum Base)",
                        );

                        ui.add_space(4.0);

                        telemetry_pill(
                            ui,
                            &format!("G: {}%", g1_pct),
                            Color32::from_rgba_unmultiplied(244, 63, 94, 25),
                            COLOR_ROSE,
                            "Gush Motor (Suction / Thrust)",
                        );
                    }

                    // Right Actions: Fullscreen, Speed Slider, Shuffle, Loop
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Fullscreen button
                        let fs_icon = if is_compact {
                            "⛶"
                        } else if is_fullscreen {
                            "⛶ Exit"
                        } else {
                            "⛶ Fullscreen"
                        };
                        let fs_btn = egui::Button::new(RichText::new(fs_icon).size(11.5).strong().color(Color32::from_rgb(220, 230, 245)))
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));
                        if ui.add_sized([0.0, 28.0], fs_btn).on_hover_text("Toggle fullscreen [F]").clicked() {
                            events.push(PlayerEvent::ToggleFullscreen);
                        }

                        ui.add_space(4.0);

                        // Screenshot button (non-compact bar; also available in » More & Context Menu)
                        if !is_compact {
                            let shot_btn = egui::Button::new(
                                RichText::new("🖥").size(12.0).color(Color32::from_rgb(220, 230, 245)),
                            )
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
                            .rounding(Rounding::same(8.0));
                            if ui.add_sized([28.0, 28.0], shot_btn).on_hover_text("Save Screenshot [S]").clicked() {
                                events.push(PlayerEvent::TakeScreenshot);
                            }
                            ui.add_space(4.0);
                        }

                        // Speed slider (0.25x to 2.50x in 0.05 steps)
                        let mut spd = mpv_stat.speed;
                        let spd_slider = egui::Slider::new(&mut spd, 0.25..=2.50)
                            .step_by(0.05)
                            .custom_formatter(|n, _| format!("{:.2}x", n))
                            .trailing_fill(true);
                        let spd_w = if is_compact { 65.0 } else { 80.0 };
                        let spd_resp = ui.add_sized([spd_w, 20.0], spd_slider).on_hover_text("Playback speed (0.25x - 2.50x). Secondary click to reset to 1.0x.");
                        if spd_resp.changed() {
                            events.push(PlayerEvent::SetSpeed(spd));
                        }
                        if spd_resp.secondary_clicked() {
                            events.push(PlayerEvent::SetSpeed(1.0));
                        }

                        ui.add_space(4.0);

                        // Repeat mode toggle (Off -> All -> 1)
                        let rep_active = repeat_mode != PlaybackRepeatMode::Off;
                        let (rep_bg, rep_stroke, rep_col) = if rep_active {
                            (
                                Color32::from_rgba_unmultiplied(0, 240, 255, 30),
                                Stroke::new(1.0_f32, Color32::from_rgb(0, 240, 255)),
                                Color32::from_rgb(0, 240, 255),
                            )
                        } else {
                            (
                                Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                                Stroke::new(1.0_f32, Color32::from_white_alpha(25)),
                                Color32::from_rgb(148, 163, 184),
                            )
                        };
                        let rep_label = format!("🔁 {}", repeat_mode.short_label());
                        let rep_btn = egui::Button::new(RichText::new(rep_label).color(rep_col).size(11.0).strong())
                            .fill(rep_bg)
                            .stroke(rep_stroke)
                            .rounding(Rounding::same(8.0));
                        if ui
                            .add_sized([0.0, 28.0], rep_btn)
                            .on_hover_text(format!("Repeat mode: {} [R]", repeat_mode.display_name()))
                            .clicked()
                        {
                            events.push(PlayerEvent::CycleRepeatMode);
                        }

                        ui.add_space(4.0);

                        // Shuffle toggle with active highlight
                        let (shuf_bg, shuf_stroke, shuf_col) = if shuffle_mode {
                            (
                                Color32::from_rgba_unmultiplied(52, 211, 153, 30),
                                Stroke::new(1.0_f32, Color32::from_rgb(52, 211, 153)),
                                Color32::from_rgb(52, 211, 153),
                            )
                        } else {
                            (
                                Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                                Stroke::new(1.0_f32, Color32::from_white_alpha(25)),
                                Color32::from_rgb(148, 163, 184),
                            )
                        };
                        let shuf_btn = egui::Button::new(RichText::new("🔀").color(shuf_col).size(12.0).strong())
                            .fill(shuf_bg)
                            .stroke(shuf_stroke)
                            .rounding(Rounding::same(8.0));
                        if ui.add_sized([28.0, 28.0], shuf_btn).on_hover_text("Toggle shuffle mode").clicked() {
                            events.push(PlayerEvent::ToggleShuffle);
                        }

                        ui.add_space(4.0);

                        // A-B Loop Toggle Button (F-16)
                        let loop_active = metrics.a_b_loop.is_some();
                        let loop_col = if loop_active { Color32::from_rgb(0, 240, 255) } else { Color32::from_rgb(148, 163, 184) };
                        let loop_label = match metrics.a_b_loop {
                            Some((a, b)) => format!("🔁 [{:.1}s-{:.1}s]", a, b),
                            None => "🔁 Loop".to_string(),
                        };
                        let loop_btn = egui::Button::new(RichText::new(loop_label).color(loop_col).size(11.5).strong())
                            .fill(if loop_active { Color32::from_rgba_unmultiplied(0, 240, 255, 30) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 12) })
                            .stroke(Stroke::new(1.0_f32, if loop_active { Color32::from_rgb(0, 240, 255) } else { Color32::from_white_alpha(25) }))
                            .rounding(Rounding::same(8.0));
                        let loop_resp = ui.add_sized([0.0, 28.0], loop_btn).on_hover_text("A-B Loop (Click to set A / clear. Right-click for options. [ [ / ] / \\ ])");
                        if loop_resp.clicked() {
                            if loop_active {
                                events.push(PlayerEvent::ClearLoop);
                            } else {
                                events.push(PlayerEvent::SetLoopA(cur_secs));
                            }
                        }
                        loop_resp.context_menu(|ui| {
                            if ui.button(format!("Set Loop Point A ({:.2}s) [ [ ]", cur_secs)).clicked() {
                                events.push(PlayerEvent::SetLoopA(cur_secs));
                                ui.close_menu();
                            }
                            if ui.button(format!("Set Loop Point B ({:.2}s) [ ] ]", cur_secs)).clicked() {
                                events.push(PlayerEvent::SetLoopB(cur_secs));
                                ui.close_menu();
                            }
                            if loop_active {
                                ui.separator();
                                if ui.button("Clear Loop [ \\ ]").clicked() {
                                    events.push(PlayerEvent::ClearLoop);
                                    ui.close_menu();
                                }
                            }
                        });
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
            Pos2::new(video_rect.center().x, video_rect.min.y + 86.0),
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;

    #[test]
    fn test_player_view_renders_without_panic() {
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let metrics = LivePlaybackMetrics::default();
                let mpv_stat = MpvStatus::default();
                let intiface_stat = IntifaceState::default();
                let mut osd = OsdController::new();
                let thumbs = ThumbnailManager::new();
                let events = PlayerView::render(
                    ctx,
                    ui,
                    10.0,
                    100.0,
                    100.0,
                    None,
                    None,
                    false,
                    AspectRatioMode::Auto,
                    &mut None,
                    None,
                    &metrics,
                    &mpv_stat,
                    &intiface_stat,
                    false,
                    false,
                    PlaybackRepeatMode::Off,
                    false,
                    &mut osd,
                    &thumbs,
                    None,
                );
                assert!(events.is_empty());
            });
        });
    }
}
