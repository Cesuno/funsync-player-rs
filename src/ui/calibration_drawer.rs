use crate::config::AppConfig;
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::{ConnectionStatus, IntifaceClient};
use crate::sync_worker::{LivePlaybackMetrics, SyncWorker};
use crate::vibration_mapper::{MotorConfig, VibrationMode};
use egui::{Color32, Context, Frame, Id, RichText, Rounding, Stroke, Ui, Vec2};
use parking_lot::RwLock;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightDrawerTab {
    #[default]
    Toys,
    Shaders,
}

pub struct CalibrationDrawer;

impl CalibrationDrawer {
    /// Renders the live in-player calibration drawer. Returns `true` if the user requested opening the full Settings page.
    pub fn render(
        ctx: &Context,
        open: &mut bool,
        active_tab: &mut RightDrawerTab,
        intiface: &Arc<IntifaceClient>,
        config: &Arc<RwLock<AppConfig>>,
        worker: &Arc<SyncWorker>,
        metrics: &LivePlaybackMetrics,
        embedded_player: &mut Option<EmbeddedPlayer>,
    ) -> bool {
        if !*open {
            return false;
        }

        let mut is_open = *open;
        let mut close_drawer = false;
        let mut open_settings_page = false;
        let stat = intiface.get_state();

        egui::Window::new("⚡ Live Tuning")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(true)
            .default_width(450.0)
            .min_width(380.0)
            .max_width(550.0)
            .anchor(egui::Align2::RIGHT_TOP, [-8.0, 48.0])
            .frame(
                Frame::window(&ctx.style())
                    .fill(Color32::from_rgba_unmultiplied(12, 16, 26, 248))
                    .stroke(Stroke::new(1.2_f32, Color32::from_rgb(30, 45, 68)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(14.0),
            )
            .show(ctx, |ui| {
                // Tab Header Navigation + Link to Full Settings Page
                ui.horizontal(|ui| {
                    let toys_sel = *active_tab == RightDrawerTab::Toys;
                    if ui.selectable_label(toys_sel, RichText::new("⚡ Toys").strong().size(12.0)).clicked() {
                        *active_tab = RightDrawerTab::Toys;
                    }
                    let shaders_sel = *active_tab == RightDrawerTab::Shaders;
                    if ui.selectable_label(shaders_sel, RichText::new("🎨 Shaders").strong().size(12.0)).clicked() {
                        *active_tab = RightDrawerTab::Shaders;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("⚙ Settings ↗")
                            .on_hover_text("Open dedicated Application Settings page")
                            .clicked()
                        {
                            open_settings_page = true;
                            close_drawer = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height(ui.available_height().min(760.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match *active_tab {
                            RightDrawerTab::Shaders => {
                                Self::render_shaders_tab(ui, config, embedded_player);
                            }
                            RightDrawerTab::Toys => {
                                // 1. Header: Intiface Connection & Scan
                        ui.horizontal_wrapped(|ui| {
                            let (status_text, status_col) = match stat.status {
                                ConnectionStatus::Connected => {
                                    let ping_info = match (stat.ping_ms, stat.jitter_ms) {
                                        (Some(p), Some(j)) => format!(" (RTT: {}ms, ±{}ms)", p, j),
                                        (Some(p), None) => format!(" (RTT: {}ms)", p),
                                        _ => String::new(),
                                    };
                                    (format!("● Connected{}", ping_info), Color32::from_rgb(74, 222, 128))
                                }
                                ConnectionStatus::Connecting => ("● Connecting...".to_string(), Color32::from_rgb(250, 204, 21)),
                                ConnectionStatus::Reconnecting => ("● Reconnecting...".to_string(), Color32::from_rgb(251, 146, 60)),
                                ConnectionStatus::Disconnected => ("● Offline".to_string(), Color32::from_rgb(248, 113, 113)),
                            };
                            ui.label(RichText::new(status_text).color(status_col).strong());

                            ui.separator();
                            let scan_label = if stat.is_scanning { "🔄 Scanning..." } else { "🔍 Scan" };
                            if ui.add_enabled(stat.connected && !stat.is_scanning, egui::Button::new(scan_label)).clicked() {
                                intiface.start_scanning();
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 2. Visual Rhythm Sync Guide
                        Frame::none()
                            .fill(Color32::from_rgb(18, 24, 38))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 45, 68)))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("🎯 Rhythm Sync Guide:").strong().size(12.0));

                                    let (circle_rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
                                    let painter = ui.painter();

                                    let is_extrema = metrics.extrema_locked;
                                    let pulse_val = ctx.animate_bool_with_time(Id::new("calib_sync_guide_pulse"), is_extrema, 0.12);

                                    let base_col = Color32::from_rgb(30, 45, 68);
                                    let flash_col = Color32::from_rgb(0, 240, 255);
                                    let pulse_r = 5.0 + 4.0 * pulse_val;

                                    painter.circle_filled(circle_rect.center(), 8.0, base_col);
                                    painter.circle_filled(circle_rect.center(), pulse_r, flash_col.gamma_multiply(0.4 + 0.6 * pulse_val));
                                    painter.circle_stroke(circle_rect.center(), pulse_r, Stroke::new(1.5_f32, flash_col));

                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("Flashes on stroke turnarounds.")
                                            .size(10.5)
                                            .color(Color32::from_rgb(148, 163, 184)),
                                    );
                                });
                            });

                        ui.add_space(6.0);

                        // 3. Global Latency Offset
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Global Sync Offset:").strong());

                            let mut global_offset = config.read().global_offset_ms;
                            if ui.add(egui::Slider::new(&mut global_offset, -250..=250).suffix(" ms")).changed() {
                                config.write().global_offset_ms = global_offset;
                                let _ = config.write().save();
                            }

                            if ui.small_button("-10ms").clicked() {
                                config.write().global_offset_ms = (global_offset - 10).clamp(-500, 500);
                                let _ = config.write().save();
                            }
                            if ui.small_button("+10ms").clicked() {
                                config.write().global_offset_ms = (global_offset + 10).clamp(-500, 500);
                                let _ = config.write().save();
                            }
                            if global_offset != 0 && ui.small_button("↺ 0ms").clicked() {
                                config.write().global_offset_ms = 0;
                                let _ = config.write().save();
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 4. Hardware Toy Assignment
                        ui.collapsing("🔌 Hardware Toy Assignment", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Edge 2:");
                                let edge_text = match stat.edge_device_index {
                                    Some(idx) => {
                                        let name = stat.devices.iter().find(|d| d.index == idx)
                                            .map(|d| d.name.as_str()).unwrap_or("Unknown");
                                        format!("#{} ({})", idx, name)
                                    }
                                    None => "None Detected".to_string(),
                                };

                                egui::ComboBox::from_id_salt("drawer_edge_dev_combo")
                                    .selected_text(edge_text)
                                    .show_ui(ui, |ui| {
                                        if ui.selectable_label(stat.user_assigned_edge.is_none(), "Auto-Detect").clicked() {
                                            intiface.set_user_assigned_edge(None);
                                        }
                                        for dev in &stat.devices {
                                            let label = format!("#{} {}", dev.index, dev.name);
                                            if ui.selectable_label(stat.user_assigned_edge == Some(dev.index), label).clicked() {
                                                intiface.set_user_assigned_edge(Some(dev.index));
                                            }
                                        }
                                    });
                            });

                            ui.horizontal(|ui| {
                                ui.label("Gush 2:");
                                let gush_text = match stat.gush_device_index {
                                    Some(idx) => {
                                        let name = stat.devices.iter().find(|d| d.index == idx)
                                            .map(|d| d.name.as_str()).unwrap_or("Unknown");
                                        format!("#{} ({})", idx, name)
                                    }
                                    None => "None Detected".to_string(),
                                };

                                egui::ComboBox::from_id_salt("drawer_gush_dev_combo")
                                    .selected_text(gush_text)
                                    .show_ui(ui, |ui| {
                                        if ui.selectable_label(stat.user_assigned_gush.is_none(), "Auto-Detect").clicked() {
                                            intiface.set_user_assigned_gush(None);
                                        }
                                        for dev in &stat.devices {
                                            let label = format!("#{} {}", dev.index, dev.name);
                                            if ui.selectable_label(stat.user_assigned_gush == Some(dev.index), label).clicked() {
                                                intiface.set_user_assigned_gush(Some(dev.index));
                                            }
                                        }
                                    });
                            });

                            if !stat.devices.is_empty() {
                                ui.add_space(6.0);
                                ui.label(RichText::new("Connected Devices & Per-Toy Offsets:").strong().size(11.5));
                                for dev in &stat.devices {
                                    Frame::none()
                                        .fill(Color32::from_rgb(20, 27, 42))
                                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(35, 48, 70)))
                                        .rounding(Rounding::same(6.0))
                                        .inner_margin(8.0)
                                        .show(ui, |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                let mut enabled = dev.enabled;
                                                if ui.checkbox(&mut enabled, "").changed() {
                                                    intiface.set_device_enabled(dev.index, enabled);
                                                    let mut cfg = config.write();
                                                    if enabled {
                                                        cfg.disabled_devices.remove(&dev.name);
                                                    } else {
                                                        cfg.disabled_devices.insert(dev.name.clone());
                                                    }
                                                    let _ = cfg.save();
                                                }

                                                let title_col = if enabled { Color32::WHITE } else { Color32::GRAY };
                                                ui.label(RichText::new(format!("#{} {}", dev.index, dev.display_name)).strong().color(title_col).size(11.5));

                                                if dev.supports_linear {
                                                    ui.label(RichText::new("[LINEAR]").size(9.5).color(Color32::from_rgb(0, 240, 255)));
                                                }
                                                if dev.supports_vibrate || dev.supports_scalar {
                                                    ui.label(RichText::new("[VIBRATE]").size(9.5).color(Color32::from_rgb(168, 85, 247)));
                                                }
                                                if dev.supports_battery {
                                                    let batt_text = match dev.battery_level {
                                                        Some(b) => format!("🔋 {:.0}%", b * 100.0),
                                                        None => "🔋 --%".to_string(),
                                                    };
                                                    ui.label(RichText::new(batt_text).size(9.5).color(Color32::from_rgb(52, 211, 153)).strong());
                                                }

                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.small_button("⚡ Buzz").clicked() {
                                                        if dev.supports_linear {
                                                            intiface.send_linear(dev.index, 300, 1.0);
                                                        } else if dev.supports_scalar || dev.supports_vibrate {
                                                            intiface.send_vibrate_single(dev.index, 0, 0.6);
                                                        }
                                                    }
                                                });
                                            });

                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Offset:").size(10.5).color(Color32::from_rgb(148, 163, 184)));
                                                let mut dev_offset = dev.latency_offset_ms;
                                                if ui.add(egui::Slider::new(&mut dev_offset, -250..=250).suffix(" ms")).changed() {
                                                    intiface.set_device_latency_offset(dev.index, dev_offset);
                                                    config.write().device_offsets_ms.insert(dev.name.clone(), dev_offset);
                                                    let _ = config.write().save();
                                                }
                                                if dev_offset != 0 && ui.small_button("↺").clicked() {
                                                    intiface.set_device_latency_offset(dev.index, 0);
                                                    config.write().device_offsets_ms.remove(&dev.name);
                                                    let _ = config.write().save();
                                                }
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                            } else {
                                ui.label(
                                    RichText::new("No toys detected via ws://127.0.0.1:12345. Turn toys on and click Scan.")
                                        .size(10.5)
                                        .color(Color32::from_rgb(245, 158, 11)),
                                );
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 5. Motor Configurations
                        let mut cfg = config.read().clone();
                        let mut changed = false;

                        // Edge 2 Motor 1 (Tip / Prostate)
                        ui.collapsing("⚡ Edge 2: Motor 1 (Prostate Tip)", |ui| {
                            ui.horizontal(|ui| {
                                ui.label(format!("Live Power: {:.0}%", metrics.edge_m1_power * 100.0));
                                if cfg.edge_m1.inverted {
                                    ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                                }
                            });
                            ui.add(egui::ProgressBar::new(metrics.edge_m1_power).animate(true).fill(Color32::from_rgb(0, 240, 255)));
                            ui.add_space(4.0);
                            changed |= Self::render_motor_controls(ui, &mut cfg.edge_m1, 0, 0, worker);
                        });

                        ui.add_space(4.0);

                        // Edge 2 Motor 2 (Base / Body)
                        ui.collapsing("⚡ Edge 2: Motor 2 (Perineum Base)", |ui| {
                            ui.horizontal(|ui| {
                                ui.label(format!("Live Power: {:.0}%", metrics.edge_m2_power * 100.0));
                                if cfg.edge_m2.inverted {
                                    ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                                }
                            });
                            ui.add(egui::ProgressBar::new(metrics.edge_m2_power).animate(true).fill(Color32::from_rgb(41, 121, 255)));
                            ui.add_space(4.0);
                            changed |= Self::render_motor_controls(ui, &mut cfg.edge_m2, 0, 1, worker);
                        });

                        ui.add_space(4.0);

                        // Gush 2 Motor 1
                        ui.collapsing("🌸 Gush 2: Motor 1 (Stroker Vibration)", |ui| {
                            ui.horizontal(|ui| {
                                ui.label(format!("Live Power: {:.0}%", metrics.gush_m1_power * 100.0));
                                if cfg.gush_m1.inverted {
                                    ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                                }
                            });
                            ui.add(egui::ProgressBar::new(metrics.gush_m1_power).animate(true).fill(Color32::from_rgb(244, 63, 94)));
                            ui.add_space(4.0);
                            changed |= Self::render_motor_controls(ui, &mut cfg.gush_m1, 1, 0, worker);
                        });

                        if changed {
                            *config.write() = cfg.clone();
                            let _ = cfg.save();
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 6. Footer: Emergency Stop & Close
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("🛑 STOP ALL TOYS")
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(Color32::from_rgb(220, 38, 38)),
                                )
                                .clicked()
                            {
                                intiface.emergency_stop_all();
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Close ×").clicked() {
                                    close_drawer = true;
                                }
                            });
                        });
                    }
                }
            });
        });

        if close_drawer {
            is_open = false;
        }
        *open = is_open;
        open_settings_page
    }

    fn render_shaders_tab(
        ui: &mut Ui,
        config: &Arc<RwLock<AppConfig>>,
        embedded_player: &mut Option<EmbeddedPlayer>,
    ) {
        ui.heading(RichText::new("Video Picture & Shaders").size(14.0).strong());
        ui.label(
            RichText::new("Real-time GPU color correction & anti-banding filters.")
                .size(11.0)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        let mut changed = false;
        let (mut bright, mut contrast, mut gamma, mut sat, mut deband) = {
            let cfg = config.read();
            (
                cfg.video_brightness,
                cfg.video_contrast,
                cfg.video_gamma,
                cfg.video_saturation,
                cfg.video_deband,
            )
        };

        // Brightness
        ui.horizontal(|ui| {
            ui.label(RichText::new("Brightness:").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{:+.0}", bright)).color(Color32::from_rgb(0, 240, 255)));
            });
        });
        changed |= ui.add(egui::Slider::new(&mut bright, -50.0..=50.0).show_value(false)).changed();
        ui.add_space(4.0);

        // Contrast
        ui.horizontal(|ui| {
            ui.label(RichText::new("Contrast:").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{:+.0}", contrast)).color(Color32::from_rgb(0, 240, 255)));
            });
        });
        changed |= ui.add(egui::Slider::new(&mut contrast, -50.0..=50.0).show_value(false)).changed();
        ui.add_space(4.0);

        // Gamma
        ui.horizontal(|ui| {
            ui.label(RichText::new("Gamma (Shadows):").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{:+.0}", gamma)).color(Color32::from_rgb(0, 240, 255)));
            });
        });
        changed |= ui.add(egui::Slider::new(&mut gamma, -50.0..=50.0).show_value(false)).changed();
        ui.add_space(4.0);

        // Saturation
        ui.horizontal(|ui| {
            ui.label(RichText::new("Saturation:").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{:+.0}", sat)).color(Color32::from_rgb(0, 240, 255)));
            });
        });
        changed |= ui.add(egui::Slider::new(&mut sat, -50.0..=50.0).show_value(false)).changed();
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        // Deband filter
        changed |= ui
            .checkbox(&mut deband, RichText::new("✨ Anti-Banding Filter (Deband)").strong())
            .on_hover_text("Removes color banding and compression artifacts in gradients and dark scenes")
            .changed();

        ui.add_space(10.0);

        // Reset to Defaults
        if ui
            .button(RichText::new("↺ Reset Defaults").size(11.5))
            .on_hover_text("Reset all picture tuning values to default 0 and deband on")
            .clicked()
        {
            bright = 0.0;
            contrast = 0.0;
            gamma = 0.0;
            sat = 0.0;
            deband = true;
            changed = true;
        }

        if changed {
            {
                let mut cfg = config.write();
                cfg.video_brightness = bright;
                cfg.video_contrast = contrast;
                cfg.video_gamma = gamma;
                cfg.video_saturation = sat;
                cfg.video_deband = deband;
                let _ = cfg.save();
            }
            if let Some(player) = embedded_player {
                player.set_brightness(bright);
                player.set_contrast(contrast);
                player.set_gamma(gamma);
                player.set_saturation(sat);
                player.set_deband(deband);
            }
        }
    }

    fn render_motor_controls(
        ui: &mut Ui,
        motor: &mut MotorConfig,
        dev_type: u8,
        actuator_idx: u32,
        worker: &Arc<SyncWorker>,
    ) -> bool {
        let mut changed = false;

        ui.horizontal_wrapped(|ui| {
            changed |= ui.checkbox(&mut motor.enabled, "Enabled").changed();
            changed |= ui.checkbox(&mut motor.mute, "Mute").changed();
            changed |= ui.checkbox(&mut motor.solo, "Solo").changed();
            changed |= ui
                .checkbox(&mut motor.inverted, "Invert")
                .on_hover_text("Invert funscript position (0% ↔ 100%) and stroke direction (Up ↔ Down) for this motor")
                .changed();
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Vibration Mode:").strong().size(12.0));
            if motor.inverted {
                ui.label(RichText::new("(Inverted)").size(10.5).color(Color32::from_rgb(255, 170, 0)));
            }
        });
        egui::ComboBox::from_id_salt(format!("drawer_mode_{}_{}", dev_type, actuator_idx))
            .selected_text(motor.mode.display_name())
            .show_ui(ui, |ui| {
                for m in &VibrationMode::ALL {
                    if ui.selectable_value(&mut motor.mode, *m, m.display_name()).clicked() {
                        changed = true;
                    }
                }
            });

        ui.label(RichText::new(motor.mode.description()).size(10.0).color(Color32::from_rgb(148, 163, 184)));

        ui.add_space(4.0);
        ui.label(RichText::new(format!("Latency Offset: {} ms", motor.offset_ms)).strong().size(12.0));
        ui.horizontal(|ui| {
            if ui.small_button("-50ms").clicked() { motor.offset_ms -= 50; changed = true; }
            if ui.small_button("-10ms").clicked() { motor.offset_ms -= 10; changed = true; }
            if ui.small_button("+10ms").clicked() { motor.offset_ms += 10; changed = true; }
            if ui.small_button("+50ms").clicked() { motor.offset_ms += 50; changed = true; }
            if ui.small_button("Reset").clicked() { motor.offset_ms = 0; changed = true; }
        });
        changed |= ui.add(egui::Slider::new(&mut motor.offset_ms, -500..=500).text("ms")).changed();

        ui.add_space(4.0);
        ui.label(RichText::new("Intensity Limits:").strong().size(12.0));
        changed |= ui.add(egui::Slider::new(&mut motor.floor, 0.0..=0.40).text("Floor (Min)")).changed();
        changed |= ui.add(egui::Slider::new(&mut motor.ceiling, 0.40..=1.0).text("Ceiling (Max)")).changed();

        ui.add_space(4.0);
        ui.label(RichText::new("Response Curve (Gamma):").strong().size(12.0));
        changed |= ui.add(egui::Slider::new(&mut motor.gamma, 0.5..=2.5).text("Curve")).changed();

        ui.add_space(4.0);
        ui.label(RichText::new("Smooth Transitions & Easing:").strong().size(12.0));
        changed |= ui.checkbox(&mut motor.smooth_curves, "Smooth Stroke S-Curves").changed();
        changed |= ui.add(egui::Slider::new(&mut motor.smoothing_ms, 0..=300).text("Glide (ms)")).changed();

        ui.add_space(4.0);
        ui.label(RichText::new("Rotor Inertia & Extrema Sync:").strong().size(12.0));
        changed |= ui.add(egui::Slider::new(&mut motor.pre_spin_ms, 0..=100).text("Pre-Spin (ms)")).changed();
        changed |= ui.checkbox(&mut motor.extrema_sync, "Extrema-Synchronized BLE Pacing").changed();

        ui.add_space(6.0);
        if ui.button(RichText::new("⚡ Test Buzz (0.4s)").strong().color(Color32::from_rgb(0, 240, 255))).clicked() {
            worker.test_pulse_motor(dev_type, actuator_idx);
        }

        changed
    }
}
