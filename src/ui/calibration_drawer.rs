use crate::config::{AppConfig, KeymapPreset, ThemePreset};
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::{ConnectionStatus, IntifaceClient};
use crate::sync_worker::{LivePlaybackMetrics, SyncWorker};
use crate::ui::theme::{apply_theme, COLOR_TEXT_MUTED};
use crate::vibration_mapper::{MotorConfig, VibrationMode};
use egui::{Color32, Context, Frame, Id, Pos2, Rect, RichText, Rounding, Stroke, Ui, Vec2};
use parking_lot::RwLock;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightDrawerTab {
    #[default]
    Toys,
    Shaders,
    Settings,
}

pub struct CalibrationDrawer;

impl CalibrationDrawer {
    pub fn render(
        ctx: &Context,
        open: &mut bool,
        active_tab: &mut RightDrawerTab,
        intiface: &Arc<IntifaceClient>,
        config: &Arc<RwLock<AppConfig>>,
        worker: &Arc<SyncWorker>,
        metrics: &LivePlaybackMetrics,
        embedded_player: &mut Option<EmbeddedPlayer>,
    ) {
        if !*open {
            return;
        }

        let mut is_open = *open;
        let mut close_drawer = false;
        let stat = intiface.get_state();

        egui::Window::new("⚡ Settings & Tuning")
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
                // Tab Header Navigation
                ui.horizontal(|ui| {
                    let toys_sel = *active_tab == RightDrawerTab::Toys;
                    if ui.selectable_label(toys_sel, RichText::new("⚡ Toys").strong().size(12.0)).clicked() {
                        *active_tab = RightDrawerTab::Toys;
                    }
                    let shaders_sel = *active_tab == RightDrawerTab::Shaders;
                    if ui.selectable_label(shaders_sel, RichText::new("🎨 Shaders").strong().size(12.0)).clicked() {
                        *active_tab = RightDrawerTab::Shaders;
                    }
                    let settings_sel = *active_tab == RightDrawerTab::Settings;
                    if ui.selectable_label(settings_sel, RichText::new("⚙️ Settings").strong().size(12.0)).clicked() {
                        *active_tab = RightDrawerTab::Settings;
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height(ui.available_height().min(760.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match *active_tab {
                            RightDrawerTab::Settings => {
                                Self::render_settings_tab(ui, ctx, config);
                            }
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

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Server URL:").size(11.5).color(Color32::from_rgb(148, 163, 184)));
                            let mut cfg = config.write();
                            let resp = ui.add_sized([220.0, 18.0], egui::TextEdit::singleline(&mut cfg.intiface_url));
                            if resp.lost_focus() {
                                let _ = cfg.save();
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

                        // 5. Linear Actuator Stroke Limits
                        ui.collapsing("📏 Linear Actuator Stroke Limits", |ui| {
                            ui.label(
                                RichText::new("Calibrate stroke floor and ceiling to prevent overextension on Handy / OSR2.")
                                    .size(10.5)
                                    .color(Color32::from_rgb(148, 163, 184)),
                            );
                            ui.add_space(4.0);

                            let (mut l_min, mut l_max) = {
                                let c = config.read();
                                (c.linear_min * 100.0, c.linear_max * 100.0)
                            };

                            let mut changed = false;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Stroke Floor (Min):").size(11.0));
                                if ui.add(egui::Slider::new(&mut l_min, 0.0..=90.0).suffix("%")).changed() {
                                    if l_min >= l_max {
                                        l_max = (l_min + 5.0).min(100.0);
                                    }
                                    changed = true;
                                }
                            });

                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Stroke Ceiling (Max):").size(11.0));
                                if ui.add(egui::Slider::new(&mut l_max, 10.0..=100.0).suffix("%")).changed() {
                                    if l_max <= l_min {
                                        l_min = (l_max - 5.0).max(0.0);
                                    }
                                    changed = true;
                                }
                            });

                            if changed {
                                let mut c = config.write();
                                c.linear_min = (l_min / 100.0).clamp(0.0, 1.0);
                                c.linear_max = (l_max / 100.0).clamp(0.0, 1.0);
                                let _ = c.save();
                            }

                            // Live Stroke Position Gauge
                            ui.add_space(4.0);
                            let live_pos = metrics.edge_m1_power.clamp(0.0, 1.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Live Stroke: {:.0}%", live_pos * 100.0)).size(10.5).color(Color32::from_rgb(0, 240, 255)));
                                let bar_w = 140.0;
                                let (gauge_rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 10.0), egui::Sense::hover());
                                ui.painter().rect_filled(gauge_rect, 3.0, Color32::from_rgb(20, 28, 42));
                                let fill_w = bar_w * live_pos;
                                let fill_rect = Rect::from_min_max(gauge_rect.min, Pos2::new(gauge_rect.min.x + fill_w, gauge_rect.max.y));
                                ui.painter().rect_filled(fill_rect, 3.0, Color32::from_rgb(0, 240, 255));
                            });
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 6. Motor Configurations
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

                        // 6. External Engine Settings
                        ui.collapsing("⚙️ AI Funscript Engine & Storage Settings", |ui| {
                            let cur_dir = config.read().ai_generator_dir.clone();
                            let infer_exists = cur_dir.join("infer.py").exists();

                            ui.label(RichText::new("Engine Location:").strong().size(11.0));
                            ui.label(RichText::new(format!("{}", cur_dir.to_string_lossy())).size(10.5).color(Color32::GRAY));
                            ui.horizontal(|ui| {
                                if infer_exists {
                                    ui.label(RichText::new("✅ infer.py found").size(11.0).color(Color32::from_rgb(52, 211, 153)));
                                } else {
                                    ui.label(RichText::new("⚠️ infer.py not found").size(11.0).color(Color32::from_rgb(245, 158, 11)));
                                }

                                if ui.button("📁 Choose...").clicked() {
                                    if let Some(folder) = rfd::FileDialog::new().set_directory(&cur_dir).pick_folder() {
                                        let mut c = config.write();
                                        c.ai_generator_dir = folder;
                                        let _ = c.save();
                                    }
                                }
                                if ui.button("↺ Reset").clicked() {
                                    let mut c = config.write();
                                    c.ai_generator_dir = AppConfig::default().ai_generator_dir;
                                    let _ = c.save();
                                }
                            });

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(6.0);

                            let cur_scripts_dir = config.read().ai_scripts_dir.clone();
                            ui.label(RichText::new("Central AI Scripts Storage:").strong().size(11.0));
                            ui.label(RichText::new("Keeps video folders clean by storing AI funscripts centrally.").size(10.0).color(COLOR_TEXT_MUTED));
                            ui.label(RichText::new(format!("{}", cur_scripts_dir.to_string_lossy())).size(10.5).color(Color32::from_rgb(0, 229, 255)));

                            ui.horizontal(|ui| {
                                if ui.button("📁 Choose Folder...").clicked() {
                                    if let Some(folder) = rfd::FileDialog::new().set_directory(&cur_scripts_dir).pick_folder() {
                                        let mut c = config.write();
                                        c.ai_scripts_dir = folder;
                                        let _ = c.save();
                                    }
                                }
                                if ui.button("↺ Reset Default").clicked() {
                                    let mut c = config.write();
                                    c.ai_scripts_dir = crate::config::default_ai_scripts_dir();
                                    let _ = c.save();
                                }
                            });
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // 7. Footer: Emergency Stop & Close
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

    fn render_settings_tab(
        ui: &mut Ui,
        ctx: &Context,
        config: &Arc<RwLock<AppConfig>>,
    ) {
        ui.heading(RichText::new("Application & Engine Settings").size(14.0).strong());
        ui.label(
            RichText::new("Customize themes, key bindings, linear hardware limits, and AI storage.")
                .size(11.0)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        let mut changed = false;
        let mut cfg = config.read().clone();

        // 1. Theme Preset Selector (F-28)
        ui.label(RichText::new("🎨 Visual Theme Preset:").strong().size(12.0));
        egui::ComboBox::from_id_salt("settings_theme_preset")
            .selected_text(cfg.theme_preset.display_name())
            .width(260.0)
            .show_ui(ui, |ui| {
                for preset in [
                    ThemePreset::MidnightDark,
                    ThemePreset::OledBlack,
                    ThemePreset::HighContrast,
                ] {
                    if ui.selectable_value(&mut cfg.theme_preset, preset, preset.display_name()).clicked() {
                        apply_theme(ctx, preset);
                        changed = true;
                    }
                }
            });
        ui.add_space(8.0);

        // 2. Keymap Preset Selector
        ui.label(RichText::new("⌨️ Keymap Preset:").strong().size(12.0));
        egui::ComboBox::from_id_salt("settings_keymap_preset")
            .selected_text(cfg.keymap_preset.display_name())
            .width(260.0)
            .show_ui(ui, |ui| {
                for preset in [
                    KeymapPreset::Default,
                    KeymapPreset::Mpv,
                    KeymapPreset::Vlc,
                ] {
                    if ui.selectable_value(&mut cfg.keymap_preset, preset, preset.display_name()).clicked() {
                        cfg.keybindings = preset.get_keybindings();
                        changed = true;
                    }
                }
            });
        ui.add_space(8.0);

        // 3. UI Scale Slider
        ui.label(RichText::new("🔍 UI Display Scale:").strong().size(12.0));
        let scale_resp = ui.add(egui::Slider::new(&mut cfg.ui_scale, 0.80..=2.00).step_by(0.05).custom_formatter(|n, _| format!("{:.2}x", n)));
        if scale_resp.changed() {
            ctx.set_pixels_per_point(cfg.ui_scale);
            changed = true;
        }
        ui.add_space(8.0);

        // 4. Global Hardware Offset
        ui.label(RichText::new("⏱️ Global Hardware Offset:").strong().size(12.0));
        ui.label(RichText::new("Shifts toy dispatch timing relative to video playhead (in milliseconds).").size(10.5).color(COLOR_TEXT_MUTED));
        ui.horizontal(|ui| {
            if ui.small_button("-50ms").clicked() { cfg.global_offset_ms -= 50; changed = true; }
            if ui.small_button("-10ms").clicked() { cfg.global_offset_ms -= 10; changed = true; }
            if ui.small_button("+10ms").clicked() { cfg.global_offset_ms += 10; changed = true; }
            if ui.small_button("+50ms").clicked() { cfg.global_offset_ms += 50; changed = true; }
            if ui.small_button("Reset").clicked() { cfg.global_offset_ms = 0; changed = true; }
        });
        changed |= ui.add(egui::Slider::new(&mut cfg.global_offset_ms, -500..=500).text("ms")).changed();
        ui.add_space(8.0);

        // 5. Linear Actuator Physical Limits
        ui.label(RichText::new("📏 Linear Actuator Bounds (The Handy / OSR2 / SR6):").strong().size(12.0));
        ui.label(RichText::new("Constrains stroke range to prevent physical overextension or device slamming.").size(10.5).color(COLOR_TEXT_MUTED));
        let mut min_val = cfg.linear_min;
        let mut max_val = cfg.linear_max;
        let min_resp = ui.add(egui::Slider::new(&mut min_val, 0.0..=0.95).text("Floor (Min stroke)").custom_formatter(|n, _| format!("{:.0}%", n * 100.0)));
        let max_resp = ui.add(egui::Slider::new(&mut max_val, 0.05..=1.0).text("Ceiling (Max stroke)").custom_formatter(|n, _| format!("{:.0}%", n * 100.0)));
        if min_resp.changed() || max_resp.changed() {
            cfg.linear_min = min_val.min(max_val - 0.05);
            cfg.linear_max = max_val.max(min_val + 0.05);
            changed = true;
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        // 6. Auto AI Funscript Generation
        ui.label(RichText::new("✨ Auto AI Funscript Generation:").strong().size(12.0));
        ui.label(RichText::new("When clicking on a video without a funscript, generate one in the background and hot-load it automatically once ready.").size(10.5).color(COLOR_TEXT_MUTED));
        if ui.checkbox(&mut cfg.auto_ai_funscript, "Auto AI script generation on video click").changed() {
            changed = true;
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        // 7. External Engine Directories
        ui.label(RichText::new("📁 Storage & Directories:").strong().size(12.0));
        let cur_scripts_dir = cfg.ai_scripts_dir.clone();
        ui.label(RichText::new("Central AI Funscript Directory:").size(11.0));
        ui.label(RichText::new(format!("{}", cur_scripts_dir.to_string_lossy())).size(10.5).color(Color32::from_rgb(0, 229, 255)));
        ui.horizontal(|ui| {
            if ui.button("📁 Choose Folder...").clicked() {
                if let Some(folder) = rfd::FileDialog::new().set_directory(&cur_scripts_dir).pick_folder() {
                    cfg.ai_scripts_dir = folder;
                    changed = true;
                }
            }
            if ui.button("↺ Reset Default").clicked() {
                cfg.ai_scripts_dir = crate::config::default_ai_scripts_dir();
                changed = true;
            }
        });

        if changed {
            *config.write() = cfg.clone();
            let _ = cfg.save();
        }
    }
}
