use crate::ai_generator::AiStylePreset;
use crate::config::{
    clamp_ui_scale, default_ai_scripts_dir, AiInferStyle, AppConfig, AspectRatioMode,
    KeymapPreset, MpvQualityPreset, PlaybackRepeatMode, StartupDirMode, ThemePreset,
    KEYBINDING_ACTIONS, MAX_UI_SCALE, MIN_UI_SCALE,
};
use crate::intiface::{ConnectionStatus, IntifaceState};
use crate::mpv_controller::MpvStatus;
use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use crate::ui::theme::{apply_theme, badge_pill, pill_button, ThemeTokens, COLOR_AMBER, COLOR_EMERALD, COLOR_ROSE};
use egui::{Align, Color32, Context, Frame, Layout, Margin, RichText, Rounding, Stroke, Ui, Vec2};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Appearance,
    Playback,
    Haptics,
    AiEngine,
    Controls,
    Library,
    Diagnostics,
}

impl SettingsCategory {
    pub const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Playback,
        Self::Haptics,
        Self::AiEngine,
        Self::Controls,
        Self::Library,
        Self::Diagnostics,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Appearance => "🎨 Appearance & Display",
            Self::Playback => "🎬 Playback & Video",
            Self::Haptics => "⚡ Haptics & Sync",
            Self::AiEngine => "✨ AI Funscript",
            Self::Controls => "⌨ Controls & Shortcuts",
            Self::Library => "📁 Library & Storage",
            Self::Diagnostics => "🛠 Diagnostics & Reset",
        }
    }

    pub fn short_title(&self) -> &'static str {
        match self {
            Self::Appearance => "Appearance & Display",
            Self::Playback => "Playback & Video",
            Self::Haptics => "Haptics & Sync",
            Self::AiEngine => "AI Funscript Engine",
            Self::Controls => "Controls & Shortcuts",
            Self::Library => "Library & Storage",
            Self::Diagnostics => "Diagnostics & Reset",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    Back,
    ReturnToPlayer,
    SetUiScale(f32),
    SetThemePreset(ThemePreset),
    SetVolume(f64),
    SetMpvQuality(MpvQualityPreset),
    SetKeybinding(String, String),
    ResetKeybindings,
    ApplyPictureSettings,
    ReconnectIntiface(String),
    ScanIntiface,
    ResetDisabledDevices,
    ClearDeviceOffsets,
    SetShowHidden(bool),
    SetCentralScriptsDir(PathBuf),
    ClearResumeHistory,
    ClearRecentFiles,
    ClearThumbnailCache,
    OpenDebugConsole,
    RevealConfigFolder,
    ResetAllDefaults,
}

pub struct SettingsViewState {
    pub category: SettingsCategory,
    pub search_query: String,
    pub pending_ui_scale: Option<f32>,
    pub intiface_url_buf: String,
    pub intiface_url_dirty: bool,
    pub confirm_reset_all: bool,
    pub rebinding_action: Option<String>,
}

impl Default for SettingsViewState {
    fn default() -> Self {
        Self {
            category: SettingsCategory::Appearance,
            search_query: String::new(),
            pending_ui_scale: None,
            intiface_url_buf: String::new(),
            intiface_url_dirty: false,
            confirm_reset_all: false,
            rebinding_action: None,
        }
    }
}

pub struct SettingsView;

impl SettingsView {
    pub fn render(
        ctx: &Context,
        ui: &mut Ui,
        state: &mut SettingsViewState,
        config: &Arc<RwLock<AppConfig>>,
        intiface_stat: &IntifaceState,
        thumbnails: &Arc<ThumbnailManager>,
        metrics: &LivePlaybackMetrics,
        mpv_stat: &MpvStatus,
        back_label: &str,
    ) -> Vec<SettingsEvent> {
        let mut events = Vec::new();
        let mut cfg = config.read().clone();
        let mut cfg_changed = false;
        let tokens = ThemeTokens::for_preset(cfg.theme_preset);

        if !state.intiface_url_dirty && state.intiface_url_buf != cfg.intiface_url {
            state.intiface_url_buf = cfg.intiface_url.clone();
        }

        let has_active_media = metrics.current_video_path.is_some() || mpv_stat.is_active;

        // Top Header Panel
        egui::TopBottomPanel::top("settings_top_bar")
            .frame(
                Frame::none()
                    .fill(tokens.panel)
                    .stroke(Stroke::new(tokens.border_width, tokens.border))
                    .inner_margin(Margin::symmetric(20.0, 12.0)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let back_btn = egui::Button::new(
                        RichText::new(back_label)
                            .color(tokens.text_primary)
                            .strong()
                            .size(12.5),
                    )
                    .fill(tokens.card)
                    .stroke(Stroke::new(tokens.border_width, tokens.border))
                    .rounding(Rounding::same(8.0));

                    if ui
                        .add_sized([0.0, 30.0], back_btn)
                        .on_hover_text("Close Settings [Esc]")
                        .clicked()
                    {
                        events.push(SettingsEvent::Back);
                    }

                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.heading(
                            RichText::new("⚙ Application Settings")
                                .size(19.0)
                                .strong()
                                .color(tokens.text_primary),
                        );
                        ui.label(
                            RichText::new("Display scaling, playback preferences, hardware sync, AI engine, and library paths")
                                .size(11.5)
                                .color(tokens.text_muted),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if has_active_media && back_label != "◀ Back to Player" {
                            let player_btn = egui::Button::new(
                                RichText::new("🎬 Cinema Player ↗")
                                    .color(Color32::WHITE)
                                    .strong()
                                    .size(12.0),
                            )
                            .fill(Color32::from_rgb(3, 105, 161))
                            .stroke(Stroke::new(1.0_f32, tokens.accent_primary))
                            .rounding(Rounding::same(8.0));
                            if ui.add_sized([0.0, 30.0], player_btn).clicked() {
                                events.push(SettingsEvent::ReturnToPlayer);
                            }
                            ui.add_space(8.0);
                        }

                        // Search bar
                        Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                            .stroke(Stroke::new(1.0_f32, tokens.border))
                            .rounding(Rounding::same(14.0))
                            .inner_margin(Margin::symmetric(10.0, 5.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("🔍").size(12.0).color(tokens.text_muted));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut state.search_query)
                                            .hint_text("Filter settings...")
                                            .desired_width(180.0)
                                            .frame(false),
                                    );
                                    if !state.search_query.is_empty() && ui.small_button("×").clicked() {
                                        state.search_query.clear();
                                    }
                                });
                            });
                    });
                });
            });

        // Left Category Navigation Sidebar
        egui::SidePanel::left("settings_nav_sidebar")
            .resizable(false)
            .exact_width(235.0)
            .frame(
                Frame::none()
                    .fill(tokens.panel)
                    .stroke(Stroke::new(tokens.border_width, tokens.border))
                    .inner_margin(Margin::symmetric(12.0, 14.0)),
            )
            .show_inside(ui, |ui| {
                ui.label(
                    RichText::new("CATEGORIES")
                        .size(10.5)
                        .color(tokens.text_muted)
                        .strong(),
                );
                ui.add_space(8.0);

                for cat in SettingsCategory::ALL {
                    let selected = state.search_query.trim().is_empty() && state.category == cat;
                    let fill = if selected {
                        tokens.accent_primary.gamma_multiply(0.18)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if selected {
                        Stroke::new(1.0_f32, tokens.accent_primary)
                    } else {
                        Stroke::NONE
                    };
                    let text_col = if selected {
                        Color32::WHITE
                    } else {
                        tokens.text_muted
                    };

                    let btn = egui::Button::new(
                        RichText::new(cat.label())
                            .size(12.5)
                            .strong()
                            .color(text_col),
                    )
                    .fill(fill)
                    .stroke(stroke)
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(ui.available_width(), 34.0));

                    if ui.add(btn).clicked() {
                        state.category = cat;
                        state.search_query.clear();
                    }
                    ui.add_space(3.0);
                }

                // Bottom Status Summary Card
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    Frame::none()
                        .fill(tokens.card)
                        .stroke(Stroke::new(tokens.border_width, tokens.border))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let scale_pct = (cfg.ui_scale * 100.0).round() as i32;
                            ui.label(
                                RichText::new(format!("🔍 Scale: {}% ({:.2}×)", scale_pct, cfg.ui_scale))
                                    .size(11.0)
                                    .color(tokens.accent_primary)
                                    .strong(),
                            );
                            let (conn_txt, conn_col) = match intiface_stat.status {
                                ConnectionStatus::Connected => ("• Intiface Connected", COLOR_EMERALD),
                                ConnectionStatus::Connecting => ("• Connecting...", COLOR_AMBER),
                                ConnectionStatus::Reconnecting => ("• Reconnecting...", COLOR_AMBER),
                                ConnectionStatus::Disconnected => ("• Intiface Offline", COLOR_ROSE),
                            };
                            ui.label(RichText::new(conn_txt).size(11.0).color(conn_col));
                            ui.label(
                                RichText::new("FunSync Player v0.1.0")
                                    .size(10.0)
                                    .color(tokens.text_muted),
                            );
                        });
                });
            });

        // Right Main Scrollable Content
        Frame::none()
            .fill(tokens.canvas)
            .inner_margin(Margin::symmetric(28.0, 20.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("settings_content_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let content_w = ui.available_width().min(860.0);
                        ui.set_max_width(content_w);

                        let query = state.search_query.trim().to_lowercase();
                        let searching = !query.is_empty();

                        if searching {
                            ui.heading(
                                RichText::new(format!("Search results for \"{}\"", state.search_query.trim()))
                                    .size(16.0)
                                    .strong()
                                    .color(tokens.text_primary),
                            );
                            ui.add_space(10.0);
                        } else {
                            ui.heading(
                                RichText::new(state.category.short_title())
                                    .size(18.0)
                                    .strong()
                                    .color(tokens.text_primary),
                            );
                            ui.add_space(12.0);
                        }

                        let mut any_match = false;

                        if (!searching && state.category == SettingsCategory::Appearance)
                            || (searching && matches_query(&query, &["scale", "ui", "dpi", "4k", "zoom", "size", "font", "button", "theme", "dark", "oled", "contrast", "osd", "hide", "overlay"]))
                        {
                            any_match = true;
                            render_appearance_section(ctx, ui, state, &mut cfg, &mut cfg_changed, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::Playback)
                            || (searching && matches_query(&query, &["playback", "video", "auto", "next", "resume", "history", "volume", "seek", "step", "arrow", "aspect", "ratio", "picture", "brightness", "contrast", "gamma", "saturation", "deband", "shader", "quality", "preset", "repeat", "mpv", "lanczos"]))
                        {
                            any_match = true;
                            render_playback_section(ui, &mut cfg, &mut cfg_changed, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::Haptics)
                            || (searching && matches_query(&query, &["intiface", "websocket", "url", "server", "haptic", "toy", "offset", "latency", "sync", "linear", "handy", "osr2", "stroke", "floor", "ceiling", "device"]))
                        {
                            any_match = true;
                            render_haptics_section(ui, state, &mut cfg, &mut cfg_changed, intiface_stat, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::AiEngine)
                            || (searching && matches_query(&query, &["ai", "funscript", "infer", "preset", "auto", "generate", "script", "engine", "storage", "directory", "folder", "kick", "dsp", "bounce", "style", "clench", "cock"]))
                        {
                            any_match = true;
                            render_ai_section(ui, &mut cfg, &mut cfg_changed, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::Controls)
                            || (searching && matches_query(&query, &["keymap", "shortcut", "hotkey", "keyboard", "mouse", "control", "mpv", "vlc", "binding", "rebind", "key"]))
                        {
                            any_match = true;
                            render_controls_section(ctx, ui, state, &mut cfg, &mut cfg_changed, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::Library)
                            || (searching && matches_query(&query, &["library", "hidden", "folder", "startup", "recent", "thumbnail", "cache", "pinned", "storage"]))
                        {
                            any_match = true;
                            render_library_section(ui, &mut cfg, &mut cfg_changed, thumbnails, &tokens, &mut events);
                        }

                        if (!searching && state.category == SettingsCategory::Diagnostics)
                            || (searching && matches_query(&query, &["debug", "console", "log", "diagnostic", "config", "reset", "default", "f12"]))
                        {
                            any_match = true;
                            render_diagnostics_section(ui, state, &tokens, &mut events);
                        }

                        if searching && !any_match {
                            setting_card(ui, &tokens, "No matching settings", None, |ui| {
                                ui.label(
                                    RichText::new("Try searching for terms like \"scale\", \"theme\", \"volume\", \"offset\", \"intiface\", \"ai\", or \"cache\".")
                                        .size(12.0)
                                        .color(tokens.text_muted),
                                );
                            });
                        }

                        ui.add_space(24.0);
                    });
            });

        if cfg_changed {
            *config.write() = cfg.clone();
            let _ = cfg.save();
        }

        events
    }
}

fn matches_query(query: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| kw.contains(query) || query.contains(kw))
}

fn setting_card(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut Ui),
) {
    Frame::none()
        .fill(tokens.card)
        .stroke(Stroke::new(tokens.border_width, tokens.border))
        .rounding(Rounding::same(12.0))
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .size(14.5)
                    .strong()
                    .color(tokens.text_primary),
            );
            if let Some(sub) = subtitle {
                ui.add_space(2.0);
                ui.label(RichText::new(sub).size(11.5).color(tokens.text_muted));
            }
            ui.add_space(10.0);
            body(ui);
        });
    ui.add_space(12.0);
}

fn render_appearance_section(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut SettingsViewState,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    // 1. UI Display Scale (4K / High-DPI)
    setting_card(
        ui,
        tokens,
        "🔍 UI Display Scale (4K / High-DPI)",
        Some("Make all buttons, text, icons, and panels larger or smaller without changing video playback quality."),
        |ui| {
            let active_scale = cfg.ui_scale;
            let display_scale = state.pending_ui_scale.unwrap_or(active_scale);
            let logical_size = ctx.screen_rect().size();
            let physical_w = (logical_size.x * active_scale).round() as i32;
            let physical_h = (logical_size.y * active_scale).round() as i32;

            ui.horizontal_wrapped(|ui| {
                badge_pill(
                    ui,
                    &format!("Current: {:.0}% ({:.2}×)", active_scale * 100.0, active_scale),
                    tokens.accent_primary.gamma_multiply(0.22),
                    tokens.accent_primary,
                );
                badge_pill(
                    ui,
                    &format!(
                        "Viewport: {:.0}×{:.0} logical ({}×{} px)",
                        logical_size.x, logical_size.y, physical_w, physical_h
                    ),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                    tokens.text_muted,
                );
                if let Some(pending) = state.pending_ui_scale {
                    badge_pill(
                        ui,
                        &format!("Preview: {:.0}% — release slider to apply", pending * 100.0),
                        COLOR_AMBER.gamma_multiply(0.25),
                        COLOR_AMBER,
                    );
                }
            });

            ui.add_space(10.0);

            // Quick Scale Presets
            ui.label(RichText::new("Quick Presets:").size(11.5).color(tokens.text_muted).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for &preset in &[0.85_f32, 1.00, 1.25, 1.50, 1.75, 2.00, 2.50, 3.00] {
                    let is_active = (active_scale - preset).abs() < 0.025;
                    let label = format!("{:.0}%", preset * 100.0);
                    if pill_button(ui, &label, is_active, tokens.accent_primary).clicked() {
                        state.pending_ui_scale = None;
                        cfg.ui_scale = clamp_ui_scale(preset);
                        *cfg_changed = true;
                        events.push(SettingsEvent::SetUiScale(cfg.ui_scale));
                    }
                }
            });

            ui.add_space(10.0);

            // Fine Slider + Stepper Buttons
            let mut slider_val = display_scale;
            ui.horizontal(|ui| {
                if ui.button("− 10%").on_hover_text("Decrease scale by 10% [Ctrl+-]").clicked() {
                    state.pending_ui_scale = None;
                    cfg.ui_scale = clamp_ui_scale((active_scale - 0.10).round_to_step(0.05));
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetUiScale(cfg.ui_scale));
                }

                let slider = egui::Slider::new(&mut slider_val, MIN_UI_SCALE..=MAX_UI_SCALE)
                    .step_by(0.05)
                    .custom_formatter(|n, _| format!("{:.0}% ({:.2}×)", n * 100.0, n));
                let resp = ui.add_sized([260.0, 22.0], slider);

                if resp.dragged() {
                    state.pending_ui_scale = Some(clamp_ui_scale(slider_val));
                } else if resp.drag_stopped() {
                    let final_scale = clamp_ui_scale(state.pending_ui_scale.take().unwrap_or(slider_val));
                    cfg.ui_scale = final_scale;
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetUiScale(final_scale));
                } else if resp.changed() {
                    state.pending_ui_scale = None;
                    cfg.ui_scale = clamp_ui_scale(slider_val);
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetUiScale(cfg.ui_scale));
                }

                if ui.button("+ 10%").on_hover_text("Increase scale by 10% [Ctrl+=]").clicked() {
                    state.pending_ui_scale = None;
                    cfg.ui_scale = clamp_ui_scale((active_scale + 0.10).round_to_step(0.05));
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetUiScale(cfg.ui_scale));
                }

                if (active_scale - 1.0).abs() > 0.01
                    && ui.button("↺ Reset 100%").on_hover_text("Reset scale [Ctrl+0]").clicked()
                {
                    state.pending_ui_scale = None;
                    cfg.ui_scale = 1.0;
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetUiScale(1.0));
                }
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new("Tip: On a 4K monitor with 100% OS scaling, 150%–200% is usually ideal. You can also zoom anytime with Ctrl++ / Ctrl+- / Ctrl+0.")
                    .size(11.0)
                    .color(tokens.text_muted),
            );
        },
    );

    // 2. Visual Theme Preset
    setting_card(
        ui,
        tokens,
        "🎨 Visual Theme",
        Some("Choose color palette and contrast level across all views."),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for preset in [
                    ThemePreset::MidnightDark,
                    ThemePreset::OledBlack,
                    ThemePreset::HighContrast,
                ] {
                    let selected = cfg.theme_preset == preset;
                    if pill_button(ui, preset.display_name(), selected, tokens.accent_primary).clicked() {
                        cfg.theme_preset = preset;
                        apply_theme(ctx, preset);
                        *cfg_changed = true;
                        events.push(SettingsEvent::SetThemePreset(preset));
                    }
                }
            });
        },
    );

    // 3. OSD Auto-Hide Timing
    setting_card(
        ui,
        tokens,
        "🖥 Player On-Screen Controls (OSD)",
        Some("Control how quickly the player controls and cursor fade out during playback."),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for &secs in &[1.0_f32, 2.0, 3.5, 5.0, 8.0] {
                    let active = (cfg.osd_auto_hide_secs - secs).abs() < 0.1;
                    if pill_button(ui, &format!("{:.1}s", secs), active, tokens.accent_primary).clicked() {
                        cfg.osd_auto_hide_secs = secs;
                        *cfg_changed = true;
                    }
                }
            });
            ui.add_space(6.0);
            if ui
                .add(
                    egui::Slider::new(&mut cfg.osd_auto_hide_secs, 0.5..=10.0)
                        .step_by(0.5)
                        .suffix(" s")
                        .text("Auto-hide delay"),
                )
                .changed()
            {
                *cfg_changed = true;
            }
        },
    );
}

fn render_playback_section(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    // 1. Playback Behavior
    setting_card(
        ui,
        tokens,
        "▶ Playback Behavior & Resume",
        Some("Configure playlist progression, position memory, and arrow-key seek distance."),
        |ui| {
            if ui
                .checkbox(&mut cfg.auto_next_on_eof, "Auto-play next video when current video finishes")
                .changed()
            {
                *cfg_changed = true;
            }

            ui.add_space(6.0);
            ui.label(RichText::new("Playlist Repeat Mode:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for mode in [
                    PlaybackRepeatMode::Off,
                    PlaybackRepeatMode::RepeatAll,
                    PlaybackRepeatMode::RepeatOne,
                ] {
                    if pill_button(ui, mode.display_name(), cfg.repeat_mode == mode, tokens.accent_primary).clicked() {
                        cfg.repeat_mode = mode;
                        *cfg_changed = true;
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .checkbox(
                        &mut cfg.remember_playback_position,
                        "Remember & resume playback position automatically",
                    )
                    .changed()
                {
                    *cfg_changed = true;
                }

                let saved_count = cfg.resume_history.len();
                if saved_count > 0
                    && ui
                        .small_button(format!("🗑 Clear Resume History ({saved_count})"))
                        .clicked()
                {
                    events.push(SettingsEvent::ClearResumeHistory);
                }
            });

            ui.add_space(10.0);
            ui.label(RichText::new("Arrow Key Seek Step:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for &step in &[2.0_f64, 5.0, 10.0, 15.0, 30.0] {
                    let active = (cfg.seek_step_secs - step).abs() < 0.1;
                    if pill_button(ui, &format!("{:.0}s", step), active, tokens.accent_primary).clicked() {
                        cfg.seek_step_secs = step;
                        *cfg_changed = true;
                    }
                }
            });
            ui.add_space(4.0);
            if ui
                .add(
                    egui::Slider::new(&mut cfg.seek_step_secs, 1.0..=60.0)
                        .step_by(1.0)
                        .suffix(" s")
                        .text("Seek step (Left / Right arrows)"),
                )
                .changed()
            {
                *cfg_changed = true;
            }
        },
    );

    // 2. Audio & Aspect Ratio
    setting_card(
        ui,
        tokens,
        "🔊 Audio & Video Frame",
        Some("Set startup/default volume and video framing mode."),
        |ui| {
            let mut vol = cfg.volume;
            if ui
                .add(
                    egui::Slider::new(&mut vol, 0.0..=100.0)
                        .step_by(1.0)
                        .suffix("%")
                        .text("Player Volume"),
                )
                .changed()
            {
                cfg.volume = vol;
                *cfg_changed = true;
                events.push(SettingsEvent::SetVolume(vol));
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Default Aspect Ratio Mode:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for mode in AspectRatioMode::ALL {
                    if pill_button(ui, mode.display_name(), cfg.aspect_ratio == mode, tokens.accent_primary).clicked() {
                        cfg.aspect_ratio = mode;
                        *cfg_changed = true;
                    }
                }
            });

            ui.add_space(10.0);
            ui.label(RichText::new("Video Decoder & Scaling Quality Preset:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for preset in [
                    MpvQualityPreset::Performance,
                    MpvQualityPreset::Balanced,
                    MpvQualityPreset::HighQuality,
                ] {
                    if pill_button(ui, preset.display_name(), cfg.mpv_quality == preset, tokens.accent_primary).clicked() {
                        cfg.mpv_quality = preset;
                        *cfg_changed = true;
                        events.push(SettingsEvent::SetMpvQuality(preset));
                    }
                }
            });
            ui.label(
                RichText::new("Balances GPU shader scaling (bilinear vs ewa_lanczossharp) and deband processing.")
                    .size(11.0)
                    .color(tokens.text_muted),
            );
        },
    );

    // 3. Picture & Video Filters
    setting_card(
        ui,
        tokens,
        "🎨 Video Picture & Anti-Banding",
        Some("GPU color adjustments applied to video playback (also accessible live via Player › Picture)."),
        |ui| {
            let mut pic_changed = false;
            pic_changed |= ui.add(egui::Slider::new(&mut cfg.video_brightness, -50.0..=50.0).text("Brightness")).changed();
            pic_changed |= ui.add(egui::Slider::new(&mut cfg.video_contrast, -50.0..=50.0).text("Contrast")).changed();
            pic_changed |= ui.add(egui::Slider::new(&mut cfg.video_gamma, -50.0..=50.0).text("Gamma (Shadows)")).changed();
            pic_changed |= ui.add(egui::Slider::new(&mut cfg.video_saturation, -50.0..=50.0).text("Saturation")).changed();
            pic_changed |= ui
                .checkbox(&mut cfg.video_deband, "Anti-Banding Filter (Deband)")
                .on_hover_text("Reduces color banding in dark scenes and gradients")
                .changed();

            ui.add_space(6.0);
            if ui.button("↺ Reset Picture Defaults").clicked() {
                cfg.video_brightness = 0.0;
                cfg.video_contrast = 0.0;
                cfg.video_gamma = 0.0;
                cfg.video_saturation = 0.0;
                cfg.video_deband = true;
                pic_changed = true;
            }

            if pic_changed {
                *cfg_changed = true;
                events.push(SettingsEvent::ApplyPictureSettings);
            }
        },
    );
}

fn render_haptics_section(
    ui: &mut Ui,
    state: &mut SettingsViewState,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    intiface_stat: &IntifaceState,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    // 1. Intiface Central Server Connection
    setting_card(
        ui,
        tokens,
        "🔌 Intiface Central Connection",
        Some("Configure the WebSocket address for Intiface Central / Buttplug.io hardware bridge."),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                let (status_txt, status_col) = match intiface_stat.status {
                    ConnectionStatus::Connected => {
                        let ping = intiface_stat.ping_ms.map(|p| format!(" ({p}ms)")).unwrap_or_default();
                        (format!("• Connected{ping}"), COLOR_EMERALD)
                    }
                    ConnectionStatus::Connecting => ("• Connecting...".to_string(), COLOR_AMBER),
                    ConnectionStatus::Reconnecting => ("• Reconnecting...".to_string(), COLOR_AMBER),
                    ConnectionStatus::Disconnected => ("• Offline".to_string(), COLOR_ROSE),
                };
                ui.label(RichText::new(status_txt).color(status_col).strong());
                ui.label(
                    RichText::new(format!("• {} device(s) detected", intiface_stat.devices.len()))
                        .size(11.5)
                        .color(tokens.text_muted),
                );
            });

            if let Some(ref err) = intiface_stat.last_error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(11.0).color(COLOR_ROSE));
            }

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("WebSocket URL:");
                let edit = ui.add_sized(
                    [260.0, 24.0],
                    egui::TextEdit::singleline(&mut state.intiface_url_buf),
                );
                if edit.changed() {
                    state.intiface_url_dirty = true;
                }
                let enter_pressed = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                if ui.button("🔌 Apply & Reconnect").clicked() || enter_pressed {
                    let trimmed = state.intiface_url_buf.trim().to_string();
                    if !trimmed.is_empty() {
                        cfg.intiface_url = trimmed.clone();
                        state.intiface_url_buf = trimmed.clone();
                        state.intiface_url_dirty = false;
                        *cfg_changed = true;
                        events.push(SettingsEvent::ReconnectIntiface(trimmed));
                    }
                }

                if ui.button("↺ Default").clicked() {
                    let def = "ws://127.0.0.1:12345".to_string();
                    state.intiface_url_buf = def.clone();
                    state.intiface_url_dirty = false;
                    cfg.intiface_url = def.clone();
                    *cfg_changed = true;
                    events.push(SettingsEvent::ReconnectIntiface(def));
                }

                if ui
                    .add_enabled(
                        intiface_stat.connected && !intiface_stat.is_scanning,
                        egui::Button::new(if intiface_stat.is_scanning { "🔄 Scanning..." } else { "🔍 Scan Toys" }),
                    )
                    .clicked()
                {
                    events.push(SettingsEvent::ScanIntiface);
                }
            });
        },
    );

    // 2. Global Hardware Sync Offset
    setting_card(
        ui,
        tokens,
        "⏱ Global Hardware Sync Offset",
        Some("Shifts toy dispatch timing relative to video playhead to compensate for Bluetooth or actuator latency."),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("-50ms").clicked() {
                    cfg.global_offset_ms = (cfg.global_offset_ms - 50).clamp(-500, 500);
                    *cfg_changed = true;
                }
                if ui.button("-10ms").clicked() {
                    cfg.global_offset_ms = (cfg.global_offset_ms - 10).clamp(-500, 500);
                    *cfg_changed = true;
                }
                if ui.button("+10ms").clicked() {
                    cfg.global_offset_ms = (cfg.global_offset_ms + 10).clamp(-500, 500);
                    *cfg_changed = true;
                }
                if ui.button("+50ms").clicked() {
                    cfg.global_offset_ms = (cfg.global_offset_ms + 50).clamp(-500, 500);
                    *cfg_changed = true;
                }
                if cfg.global_offset_ms != 0 && ui.button("↺ Reset (0ms)").clicked() {
                    cfg.global_offset_ms = 0;
                    *cfg_changed = true;
                }
            });
            ui.add_space(6.0);
            if ui
                .add(egui::Slider::new(&mut cfg.global_offset_ms, -500..=500).suffix(" ms"))
                .changed()
            {
                *cfg_changed = true;
            }
        },
    );

    // 3. Linear Actuator Stroke Limits
    setting_card(
        ui,
        tokens,
        "📏 Linear Actuator Stroke Limits",
        Some("Safety floor & ceiling bounds for linear strokers (The Handy / OSR2 / SR6) to prevent overextension."),
        |ui| {
            let mut min_val = cfg.linear_min;
            let mut max_val = cfg.linear_max;
            let min_resp = ui.add(
                egui::Slider::new(&mut min_val, 0.0..=0.95)
                    .text("Floor (Min stroke)")
                    .custom_formatter(|n, _| format!("{:.0}%", n * 100.0)),
            );
            let max_resp = ui.add(
                egui::Slider::new(&mut max_val, 0.05..=1.0)
                    .text("Ceiling (Max stroke)")
                    .custom_formatter(|n, _| format!("{:.0}%", n * 100.0)),
            );
            if min_resp.changed() || max_resp.changed() {
                cfg.linear_min = min_val.min(max_val - 0.05).max(0.0);
                cfg.linear_max = max_val.max(min_val + 0.05).min(1.0);
                *cfg_changed = true;
            }
        },
    );

    // 4. Saved Toy Overrides
    if !cfg.disabled_devices.is_empty() || !cfg.device_offsets_ms.is_empty() {
        setting_card(
            ui,
            tokens,
            "🔧 Saved Per-Device Overrides",
            Some("Manage devices you previously disabled or gave custom per-device offsets."),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if !cfg.disabled_devices.is_empty()
                        && ui
                            .button(format!("✅ Re-enable All Disabled Toys ({})", cfg.disabled_devices.len()))
                            .clicked()
                    {
                        events.push(SettingsEvent::ResetDisabledDevices);
                    }
                    if !cfg.device_offsets_ms.is_empty()
                        && ui
                            .button(format!("↺ Clear Per-Toy Offsets ({})", cfg.device_offsets_ms.len()))
                            .clicked()
                    {
                        events.push(SettingsEvent::ClearDeviceOffsets);
                    }
                });
            },
        );
    }
}

fn render_ai_section(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    setting_card(
        ui,
        tokens,
        "✨ Auto AI Funscript Generation",
        Some("Automatically generate an audio beat-synced funscript in the background when opening a video that doesn't have one."),
        |ui| {
            if ui
                .checkbox(
                    &mut cfg.auto_ai_funscript,
                    "Auto-generate AI funscript when playing an unscripted video",
                )
                .changed()
            {
                *cfg_changed = true;
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Default AI Style Preset:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for preset in [AiStylePreset::Balanced, AiStylePreset::Energetic, AiStylePreset::Smooth] {
                    if pill_button(ui, preset.display_name(), cfg.default_ai_preset == preset, tokens.accent_primary)
                        .clicked()
                    {
                        cfg.default_ai_preset = preset;
                        *cfg_changed = true;
                    }
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(cfg.default_ai_preset.description())
                    .size(11.0)
                    .color(tokens.text_muted),
            );

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(RichText::new("Inference Style Mode:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for style in [AiInferStyle::Music, AiInferStyle::Clench, AiInferStyle::CockHero] {
                    if pill_button(ui, style.display_name(), cfg.ai_infer_style == style, tokens.accent_primary).clicked() {
                        cfg.ai_infer_style = style;
                        *cfg_changed = true;
                    }
                }
            });

            ui.add_space(8.0);
            *cfg_changed |= ui
                .add(
                    egui::Slider::new(&mut cfg.ai_kick_sensitivity, 0.2..=2.5)
                        .step_by(0.05)
                        .text("Kick Sensitivity"),
                )
                .changed();
            *cfg_changed |= ui
                .add(
                    egui::Slider::new(&mut cfg.ai_kick_boost, 0.5..=2.5)
                        .step_by(0.05)
                        .text("Kick Accent Boost"),
                )
                .changed();
            *cfg_changed |= ui
                .add(
                    egui::Slider::new(&mut cfg.ai_window_sec, 5.0..=60.0)
                        .step_by(1.0)
                        .suffix(" s")
                        .text("Analysis Window Length"),
                )
                .changed();
            *cfg_changed |= ui
                .add(
                    egui::Slider::new(&mut cfg.ai_latency_ms, -250.0..=250.0)
                        .step_by(5.0)
                        .suffix(" ms")
                        .text("AI Beat Alignment Offset"),
                )
                .changed();

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut cfg.ai_dsp_only, "DSP-Only Mode (Skip Neural Model)")
                    .on_hover_text("Fast acoustic beat detection without GPU/PyTorch neural inference.")
                    .changed()
                {
                    *cfg_changed = true;
                }
                if ui
                    .checkbox(&mut cfg.ai_no_bounce, "No-Bounce Mode")
                    .on_hover_text("Hold peaks cleanly without synthetic intermediate bounce strokes.")
                    .changed()
                {
                    *cfg_changed = true;
                }
            });

            ui.add_space(6.0);
            if ui.small_button("↺ Reset AI Tuning Defaults").clicked() {
                let d = AppConfig::default();
                cfg.ai_infer_style = d.ai_infer_style;
                cfg.ai_kick_sensitivity = d.ai_kick_sensitivity;
                cfg.ai_kick_boost = d.ai_kick_boost;
                cfg.ai_dsp_only = d.ai_dsp_only;
                cfg.ai_no_bounce = d.ai_no_bounce;
                cfg.ai_window_sec = d.ai_window_sec;
                cfg.ai_latency_ms = d.ai_latency_ms;
                *cfg_changed = true;
            }
        },
    );

    setting_card(
        ui,
        tokens,
        "✨ AI Engine & Script Storage Paths",
        Some("Locate the Python inference engine (infer.py) and choose where generated scripts are stored."),
        |ui| {
            let infer_ok = cfg.ai_generator_dir.join("infer.py").exists();
            ui.label(RichText::new("AI Generator Directory (infer.py):").size(12.0).strong());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(cfg.ai_generator_dir.to_string_lossy())
                        .size(11.5)
                        .color(tokens.accent_primary),
                );
                if infer_ok {
                    badge_pill(ui, "✅ infer.py found", COLOR_EMERALD.gamma_multiply(0.2), COLOR_EMERALD);
                } else {
                    badge_pill(ui, "⚠ infer.py missing", COLOR_AMBER.gamma_multiply(0.2), COLOR_AMBER);
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("📁 Choose Engine Folder...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_directory(&cfg.ai_generator_dir)
                        .pick_folder()
                    {
                        cfg.ai_generator_dir = folder;
                        *cfg_changed = true;
                    }
                }
                if ui.button("↺ Reset Default").clicked() {
                    cfg.ai_generator_dir = AppConfig::default().ai_generator_dir;
                    *cfg_changed = true;
                }
            });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(10.0);

            ui.label(RichText::new("Central AI Funscripts Storage Folder:").size(12.0).strong());
            ui.label(
                RichText::new("Keeps your video folders clean by saving generated .ai.funscript files in one central folder.")
                    .size(11.0)
                    .color(tokens.text_muted),
            );
            ui.label(
                RichText::new(cfg.ai_scripts_dir.to_string_lossy())
                    .size(11.5)
                    .color(tokens.accent_primary),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("📁 Choose Scripts Folder...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_directory(&cfg.ai_scripts_dir)
                        .pick_folder()
                    {
                        cfg.ai_scripts_dir = folder.clone();
                        *cfg_changed = true;
                        events.push(SettingsEvent::SetCentralScriptsDir(folder));
                    }
                }
                if ui.button("↺ Reset Default").clicked() {
                    let def = default_ai_scripts_dir();
                    cfg.ai_scripts_dir = def.clone();
                    *cfg_changed = true;
                    events.push(SettingsEvent::SetCentralScriptsDir(def));
                }
            });
        },
    );
}

fn format_captured_shortcut(key: egui::Key, mods: egui::Modifiers) -> Option<String> {
    let key_name: &str = match key {
        egui::Key::Space => "Space",
        egui::Key::Enter => "Enter",
        egui::Key::Tab => "Tab",
        egui::Key::Backspace => "Backspace",
        egui::Key::Escape => "Escape",
        egui::Key::ArrowLeft => "Left",
        egui::Key::ArrowRight => "Right",
        egui::Key::ArrowUp => "Up",
        egui::Key::ArrowDown => "Down",
        egui::Key::OpenBracket => "[",
        egui::Key::CloseBracket => "]",
        egui::Key::Backslash => "\\",
        egui::Key::Comma => ",",
        egui::Key::Period => ".",
        egui::Key::Minus => "-",
        egui::Key::Plus => "+",
        egui::Key::Equals => "=",
        egui::Key::Slash => "/",
        egui::Key::F1 => "F1",
        egui::Key::F2 => "F2",
        egui::Key::F3 => "F3",
        egui::Key::F4 => "F4",
        egui::Key::F5 => "F5",
        egui::Key::F6 => "F6",
        egui::Key::F7 => "F7",
        egui::Key::F8 => "F8",
        egui::Key::F9 => "F9",
        egui::Key::F10 => "F10",
        egui::Key::F11 => "F11",
        egui::Key::F12 => "F12",
        egui::Key::A => "A",
        egui::Key::B => "B",
        egui::Key::C => "C",
        egui::Key::D => "D",
        egui::Key::E => "E",
        egui::Key::F => "F",
        egui::Key::G => "G",
        egui::Key::H => "H",
        egui::Key::I => "I",
        egui::Key::J => "J",
        egui::Key::K => "K",
        egui::Key::L => "L",
        egui::Key::M => "M",
        egui::Key::N => "N",
        egui::Key::O => "O",
        egui::Key::P => "P",
        egui::Key::Q => "Q",
        egui::Key::R => "R",
        egui::Key::S => "S",
        egui::Key::T => "T",
        egui::Key::U => "U",
        egui::Key::V => "V",
        egui::Key::W => "W",
        egui::Key::X => "X",
        egui::Key::Y => "Y",
        egui::Key::Z => "Z",
        egui::Key::Num0 => "0",
        egui::Key::Num1 => "1",
        egui::Key::Num2 => "2",
        egui::Key::Num3 => "3",
        egui::Key::Num4 => "4",
        egui::Key::Num5 => "5",
        egui::Key::Num6 => "6",
        egui::Key::Num7 => "7",
        egui::Key::Num8 => "8",
        egui::Key::Num9 => "9",
        _ => return None,
    };

    let mut parts = Vec::new();
    if mods.ctrl || mods.command {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

fn render_controls_section(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut SettingsViewState,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    // Capture keypress when waiting for interactive rebind
    if let Some(action_id) = state.rebinding_action.clone() {
        let captured = ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = ev
                {
                    return Some((*key, *modifiers));
                }
            }
            None
        });
        if let Some((key, mods)) = captured {
            if key == egui::Key::Escape && !mods.ctrl && !mods.alt && !mods.shift && !mods.command {
                state.rebinding_action = None;
            } else if let Some(formatted) = format_captured_shortcut(key, mods) {
                cfg.keybindings.insert(action_id.clone(), formatted.clone());
                *cfg_changed = true;
                events.push(SettingsEvent::SetKeybinding(action_id, formatted));
                state.rebinding_action = None;
            }
        }
    }

    setting_card(
        ui,
        tokens,
        "⌨ Keymap Preset",
        Some("Choose keyboard shortcut layout for seeking, volume, and playback speed."),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for preset in [KeymapPreset::Default, KeymapPreset::Mpv, KeymapPreset::Vlc] {
                    if pill_button(ui, preset.display_name(), cfg.keymap_preset == preset, tokens.accent_primary).clicked() {
                        cfg.keymap_preset = preset;
                        cfg.keybindings = preset.get_keybindings();
                        state.rebinding_action = None;
                        *cfg_changed = true;
                        events.push(SettingsEvent::ResetKeybindings);
                    }
                }
            });
        },
    );

    setting_card(
        ui,
        tokens,
        "⌨ Custom Keybinding Editor",
        Some("Click any action's binding button and press the desired key combination (Esc cancels)."),
        |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("↺ Reset Preset Defaults").clicked() {
                    cfg.keybindings = cfg.keymap_preset.get_keybindings();
                    state.rebinding_action = None;
                    *cfg_changed = true;
                    events.push(SettingsEvent::ResetKeybindings);
                }
                if state.rebinding_action.is_some() {
                    ui.label(
                        RichText::new("Listening for keypress... press Esc to cancel.")
                            .size(11.5)
                            .color(COLOR_AMBER)
                            .strong(),
                    );
                }
            });
            ui.add_space(6.0);

            let effective = cfg.effective_keybindings();
            let preset_defaults = cfg.keymap_preset.get_keybindings();
            egui::Grid::new("settings_custom_keybindings_grid")
                .num_columns(3)
                .spacing([18.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for &(action_id, action_label) in KEYBINDING_ACTIONS {
                        ui.label(RichText::new(action_label).size(11.5).color(tokens.text_primary));

                        let is_listening = state.rebinding_action.as_deref() == Some(action_id);
                        let current_binding = effective
                            .get(action_id)
                            .map(|s| s.as_str())
                            .unwrap_or("Unbound");
                        let btn_text = if is_listening {
                            "Press key... [Esc]"
                        } else {
                            current_binding
                        };
                        if pill_button(ui, btn_text, is_listening, tokens.accent_primary).clicked() {
                            state.rebinding_action = if is_listening {
                                None
                            } else {
                                Some(action_id.to_string())
                            };
                        }

                        let default_val = preset_defaults
                            .get(action_id)
                            .map(|s| s.as_str())
                            .unwrap_or("");
                        if current_binding != default_val {
                            if ui.small_button("↺").on_hover_text("Restore preset default").clicked() {
                                cfg.keybindings.insert(action_id.to_string(), default_val.to_string());
                                *cfg_changed = true;
                                events.push(SettingsEvent::SetKeybinding(
                                    action_id.to_string(),
                                    default_val.to_string(),
                                ));
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        },
    );

    setting_card(
        ui,
        tokens,
        "📋 Additional Mouse & System Shortcuts",
        Some("Global keyboard and mouse controls available in Library and Cinema Player."),
        |ui| {
            let seek_txt = format!("±{:.0}s", cfg.seek_step_secs);
            let shortcuts: Vec<(&str, String)> = vec![
                ("Left-Click Video / Middle-Click", "Play / Pause (respects click-pause setting)".to_string()),
                ("F11 / Double-Click Video", "Toggle Fullscreen".to_string()),
                ("Ctrl + + / Ctrl + - / Ctrl + 0", "Zoom UI Scale In / Out / Reset".to_string()),
                ("Left / Right Arrows", match cfg.keymap_preset {
                    KeymapPreset::Default | KeymapPreset::Mpv => format!("Seek {seek_txt}"),
                    KeymapPreset::Vlc => "Seek ±3s (Alt: ±10s, Ctrl: ±60s)".to_string(),
                }),
                ("Up / Down Arrows", match cfg.keymap_preset {
                    KeymapPreset::Default => "Volume ±5%".to_string(),
                    KeymapPreset::Mpv => "Seek ±60s (9 / 0 for Volume)".to_string(),
                    KeymapPreset::Vlc => "Volume ±5%".to_string(),
                }),
                ("Mouse Wheel on Video", "Adjust Volume".to_string()),
                ("Alt + Left / Right / Up", "Library Folder History Back / Forward / Parent".to_string()),
                ("Ctrl + H / Ctrl + F / Ctrl + L", "Toggle Hidden / Search / Edit Path Bar (Library)".to_string()),
                ("F5", "Refresh Current Library Folder".to_string()),
                ("F12", "Toggle Diagnostics Log Console".to_string()),
            ];

            egui::Grid::new("settings_shortcuts_grid")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for (key, desc) in shortcuts {
                        ui.label(RichText::new(key).strong().size(11.5).color(tokens.accent_primary));
                        ui.label(RichText::new(desc).size(11.5).color(tokens.text_primary));
                        ui.end_row();
                    }
                });
        },
    );
}

fn render_library_section(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    cfg_changed: &mut bool,
    thumbnails: &Arc<ThumbnailManager>,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    setting_card(
        ui,
        tokens,
        "📂 File Explorer & Startup Folder",
        Some("Control hidden file visibility and which folder opens when FunSync Player starts."),
        |ui| {
            let mut show_hidden = cfg.show_hidden_files;
            if ui
                .checkbox(&mut show_hidden, "Show hidden files & folders (starting with '.') [Ctrl+H]")
                .changed()
            {
                cfg.show_hidden_files = show_hidden;
                *cfg_changed = true;
                events.push(SettingsEvent::SetShowHidden(show_hidden));
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Startup Folder Behavior:").size(12.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for mode in [StartupDirMode::LastVisited, StartupDirMode::CustomFolder] {
                    if pill_button(ui, mode.display_name(), cfg.startup_dir_mode == mode, tokens.accent_primary).clicked() {
                        cfg.startup_dir_mode = mode;
                        *cfg_changed = true;
                    }
                }
            });

            if cfg.startup_dir_mode == StartupDirMode::CustomFolder {
                ui.add_space(6.0);
                let cur_custom = cfg
                    .startup_custom_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Not selected (falls back to Videos / Home)".to_string());
                ui.label(RichText::new(cur_custom).size(11.5).color(tokens.accent_primary));
                ui.horizontal(|ui| {
                    if ui.button("📁 Choose Startup Folder...").clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            cfg.startup_custom_dir = Some(folder);
                            *cfg_changed = true;
                        }
                    }
                    if cfg.startup_custom_dir.is_some() && ui.button("Clear").clicked() {
                        cfg.startup_custom_dir = None;
                        *cfg_changed = true;
                    }
                });
            }
        },
    );

    setting_card(
        ui,
        tokens,
        "🗑 History & Thumbnail Cache",
        Some("Inspect or clear cached video posters, hover previews, and recent files history."),
        |ui| {
            let (thumb_count, thumb_bytes) = thumbnails.cache_stats();
            let mb = thumb_bytes as f64 / (1024.0 * 1024.0);
            ui.label(
                RichText::new(format!("Thumbnail Cache Directory: {}", thumbnails.cache_dir().display()))
                    .size(11.0)
                    .color(tokens.text_muted),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                badge_pill(
                    ui,
                    &format!("{thumb_count} cached images ({mb:.1} MB)"),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                    tokens.text_primary,
                );
                if ui
                    .add_enabled(thumb_count > 0, egui::Button::new("🗑 Clear Thumbnail Cache"))
                    .clicked()
                {
                    events.push(SettingsEvent::ClearThumbnailCache);
                }
            });

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                badge_pill(
                    ui,
                    &format!("{} recent videos recorded", cfg.recent_files.len()),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                    tokens.text_primary,
                );
                if ui
                    .add_enabled(!cfg.recent_files.is_empty(), egui::Button::new("🗑 Clear Recent Videos"))
                    .clicked()
                {
                    events.push(SettingsEvent::ClearRecentFiles);
                }
            });
        },
    );
}

fn render_diagnostics_section(
    ui: &mut Ui,
    state: &mut SettingsViewState,
    tokens: &ThemeTokens,
    events: &mut Vec<SettingsEvent>,
) {
    setting_card(
        ui,
        tokens,
        "🛠 Diagnostics & Configuration File",
        Some("Inspect live telemetry logs or open the persistent configuration directory."),
        |ui| {
            let cfg_path = AppConfig::config_path();
            ui.label(
                RichText::new(format!("Config File: {}", cfg_path.display()))
                    .size(11.5)
                    .color(tokens.accent_primary),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("🛠 Open Diagnostics Console (F12)").clicked() {
                    events.push(SettingsEvent::OpenDebugConsole);
                }
                if ui.button("📂 Reveal Config Folder").clicked() {
                    events.push(SettingsEvent::RevealConfigFolder);
                }
            });
        },
    );

    setting_card(
        ui,
        tokens,
        "⚠ Reset Settings",
        Some("Restore default settings (preserves your playlists and favorites unless manually cleared)."),
        |ui| {
            if !state.confirm_reset_all {
                if ui
                    .button(RichText::new("↺ Reset Settings to Defaults...").color(COLOR_AMBER).strong())
                    .clicked()
                {
                    state.confirm_reset_all = true;
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Reset scale, theme, playback, haptics, and AI settings to defaults?").color(COLOR_ROSE).strong());
                    if ui
                        .add(
                            egui::Button::new(RichText::new("✔ Confirm Reset").color(Color32::WHITE).strong())
                                .fill(Color32::from_rgb(185, 28, 28)),
                        )
                        .clicked()
                    {
                        state.confirm_reset_all = false;
                        state.pending_ui_scale = None;
                        state.intiface_url_dirty = false;
                        events.push(SettingsEvent::ResetAllDefaults);
                    }
                    if ui.button("Cancel").clicked() {
                        state.confirm_reset_all = false;
                    }
                });
            }
        },
    );
}

trait RoundStep {
    fn round_to_step(self, step: f32) -> f32;
}

impl RoundStep for f32 {
    fn round_to_step(self, step: f32) -> f32 {
        (self / step).round() * step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_view_renders_all_categories_without_panic() {
        let ctx = egui::Context::default();
        let config = Arc::new(RwLock::new(AppConfig::default()));
        let intiface_stat = IntifaceState::default();
        let thumbs = ThumbnailManager::new();
        let metrics = LivePlaybackMetrics::default();
        let mpv_stat = MpvStatus::default();
        let mut state = SettingsViewState::default();

        for cat in SettingsCategory::ALL {
            state.category = cat;
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let events = SettingsView::render(
                        ctx,
                        ui,
                        &mut state,
                        &config,
                        &intiface_stat,
                        &thumbs,
                        &metrics,
                        &mpv_stat,
                        "◀ Back to Library",
                    );
                    assert!(events.is_empty());
                });
            });
        }
    }

    #[test]
    fn test_settings_view_search_filter_renders_without_panic() {
        let ctx = egui::Context::default();
        let config = Arc::new(RwLock::new(AppConfig::default()));
        let intiface_stat = IntifaceState::default();
        let thumbs = ThumbnailManager::new();
        let metrics = LivePlaybackMetrics::default();
        let mpv_stat = MpvStatus::default();
        let mut state = SettingsViewState {
            search_query: "scale".to_string(),
            ..Default::default()
        };

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let events = SettingsView::render(
                    ctx,
                    ui,
                    &mut state,
                    &config,
                    &intiface_stat,
                    &thumbs,
                    &metrics,
                    &mpv_stat,
                    "◀ Back to Library",
                );
                assert!(events.is_empty());
            });
        });
    }
}
