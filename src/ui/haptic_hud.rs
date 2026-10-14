use crate::config::AppConfig;
use crate::intiface::{ConnectionStatus, IntifaceClient, IntifaceState};
use crate::sync_worker::LivePlaybackMetrics;
use egui::{Color32, Context, Frame, Id, RichText, Rounding, Stroke, Ui, Vec2};
use parking_lot::RwLock;
use std::sync::Arc;

pub struct HapticHud;

impl HapticHud {
    /// Renders the floating Intiface connection pill button with ping/jitter telemetry.
    /// Returns true if the user clicked the pill to toggle the calibration drawer.
    pub fn render_status_pill(
        ui: &mut Ui,
        stat: &IntifaceState,
        is_compact: bool,
    ) -> bool {
        let (pill_text, pill_color, pill_bg) = match stat.status {
            ConnectionStatus::Connected => {
                let dev_count = stat.devices.len();
                let ping_str = match (stat.ping_ms, stat.jitter_ms) {
                    (Some(p), Some(j)) => format!(" • {}ms (±{}ms)", p, j),
                    (Some(p), None) => format!(" • {}ms", p),
                    _ => String::new(),
                };
                let txt = if is_compact {
                    format!("🟢 {}{}", dev_count, ping_str)
                } else {
                    format!("🟢 Synced ({} toys){}", dev_count, ping_str)
                };
                (txt, Color32::from_rgb(52, 211, 153), Color32::from_rgb(6, 78, 59))
            }
            ConnectionStatus::Connecting => (
                if is_compact { "🟡 ...".to_string() } else { "🟡 Connecting...".to_string() },
                Color32::from_rgb(250, 204, 21),
                Color32::from_rgb(113, 63, 18),
            ),
            ConnectionStatus::Reconnecting => (
                if is_compact { "🟠 ...".to_string() } else { "🟠 Reconnecting...".to_string() },
                Color32::from_rgb(251, 146, 60),
                Color32::from_rgb(124, 45, 18),
            ),
            ConnectionStatus::Disconnected => (
                if is_compact { "🔴 Off".to_string() } else { "🔴 Offline".to_string() },
                Color32::from_rgb(248, 113, 113),
                Color32::from_rgb(127, 29, 29),
            ),
        };

        let pill_btn = egui::Button::new(
            RichText::new(pill_text)
                .color(pill_color)
                .strong()
                .size(11.5),
        )
        .fill(pill_bg)
        .stroke(Stroke::new(1.0_f32, pill_color.gamma_multiply(0.4)))
        .rounding(10.0);

        ui.add(pill_btn)
            .on_hover_text("Click to open Intiface Haptic HUD & Latency Calibrator")
            .clicked()
    }

    /// Renders the Ergonomic Latency Calibration Overlay & Drawer.
    pub fn render_calibration_drawer(
        ctx: &Context,
        open: &mut bool,
        intiface: &Arc<IntifaceClient>,
        config: &Arc<RwLock<AppConfig>>,
        metrics: &LivePlaybackMetrics,
    ) {
        if !*open {
            return;
        }

        let mut is_open = *open;
        let mut close_dialog = false;
        let stat = intiface.get_state();

        egui::Window::new("🎮 Intiface Central & Latency Calibrator")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(true)
            .default_width(620.0)
            .min_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // Header status & Scan
                ui.horizontal_wrapped(|ui| {
                    let (status_text, status_col) = match stat.status {
                        ConnectionStatus::Connected => {
                            let ping_info = match (stat.ping_ms, stat.jitter_ms) {
                                (Some(p), Some(j)) => format!(" (RTT: {} ms, Jitter: ±{} ms)", p, j),
                                (Some(p), None) => format!(" (RTT: {} ms)", p),
                                _ => String::new(),
                            };
                            (format!("● Connected to Intiface Engine{}", ping_info), Color32::from_rgb(74, 222, 128))
                        }
                        ConnectionStatus::Connecting => ("● Connecting to Intiface...".to_string(), Color32::from_rgb(250, 204, 21)),
                        ConnectionStatus::Reconnecting => ("● Reconnecting to Intiface...".to_string(), Color32::from_rgb(251, 146, 60)),
                        ConnectionStatus::Disconnected => ("● Disconnected from Intiface".to_string(), Color32::from_rgb(248, 113, 113)),
                    };
                    ui.label(RichText::new(status_text).color(status_col).strong());

                    ui.separator();
                    let scan_label = if stat.is_scanning { "🔄 Scanning..." } else { "🔍 Scan for Toys" };
                    if ui.add_enabled(stat.connected && !stat.is_scanning, egui::Button::new(scan_label)).clicked() {
                        intiface.start_scanning();
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // Visual Sync Guide (Pulse / Flash indicator aligned with stroke turnaround peaks)
                Frame::none()
                    .fill(Color32::from_rgb(18, 24, 38))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 45, 68)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("🎯 Visual Rhythm Sync Guide:").strong().size(13.0));

                            // Sync flash pulse circle
                            let (circle_rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                            let painter = ui.painter();

                            // Pulse flash triggered at stroke turnaround extrema
                            let is_extrema = metrics.extrema_locked;
                            let pulse_val = ctx.animate_bool_with_time(Id::new("sync_guide_pulse"), is_extrema, 0.12);

                            let base_col = Color32::from_rgb(30, 45, 68);
                            let flash_col = Color32::from_rgb(0, 240, 255);
                            let pulse_r = 6.0 + 4.0 * pulse_val;

                            painter.circle_filled(circle_rect.center(), 10.0, base_col);
                            painter.circle_filled(circle_rect.center(), pulse_r, flash_col.gamma_multiply(0.4 + 0.6 * pulse_val));
                            painter.circle_stroke(circle_rect.center(), pulse_r, Stroke::new(1.5_f32, flash_col));

                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Flashes on stroke turnarounds. Match audio beat and toy movement with this flash.")
                                    .size(11.0)
                                    .color(Color32::from_rgb(148, 163, 184)),
                            );
                        });
                    });

                ui.add_space(8.0);

                // Global Latency Offset Controls
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Global Latency Offset:").strong());

                    let mut global_offset = config.read().global_offset_ms;
                    if ui.add(egui::Slider::new(&mut global_offset, -250..=250).suffix(" ms")).changed() {
                        config.write().global_offset_ms = global_offset;
                        let _ = config.write().save();
                    }

                    // Numeric Quick-Step Buttons
                    if ui.small_button("-10ms").on_hover_text("Nudge delay -10ms").clicked() {
                        config.write().global_offset_ms = (global_offset - 10).clamp(-500, 500);
                        let _ = config.write().save();
                    }
                    if ui.small_button("+10ms").on_hover_text("Nudge delay +10ms").clicked() {
                        config.write().global_offset_ms = (global_offset + 10).clamp(-500, 500);
                        let _ = config.write().save();
                    }
                    if global_offset != 0 && ui.small_button("↺ 0ms").clicked() {
                        config.write().global_offset_ms = 0;
                        let _ = config.write().save();
                    }
                });

                ui.add_space(8.0);
                ui.heading(RichText::new("Connected Haptic Hardware").size(15.0).strong());
                ui.add_space(4.0);

                if stat.devices.is_empty() {
                    Frame::none()
                        .fill(Color32::from_rgb(15, 23, 42))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(16.0)
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("No hardware toys connected.").color(Color32::from_rgb(148, 163, 184)));
                                ui.label(RichText::new("Start Intiface Central (ws://127.0.0.1:12345), turn on your toys, and click 'Scan for Toys'.").size(11.0).color(Color32::GRAY));
                            });
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for dev in &stat.devices {
                                Frame::none()
                                    .fill(Color32::from_rgb(24, 34, 52))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(45, 60, 85)))
                                    .rounding(Rounding::same(8.0))
                                    .inner_margin(10.0)
                                    .show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            // Enable / Mute toggle checkbox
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

                                            // Device name
                                            let title_col = if enabled { Color32::WHITE } else { Color32::GRAY };
                                            ui.label(RichText::new(format!("#{} {}", dev.index, dev.display_name)).strong().color(title_col));

                                            // Capability Badges
                                            if dev.supports_linear {
                                                ui.label(RichText::new("[LINEAR]").size(10.0).color(Color32::from_rgb(0, 240, 255)));
                                            }
                                            if dev.supports_vibrate || dev.supports_scalar {
                                                ui.label(RichText::new("[VIBRATE]").size(10.0).color(Color32::from_rgb(168, 85, 247)));
                                            }
                                            if dev.supports_rotate {
                                                ui.label(RichText::new("[ROTATE]").size(10.0).color(Color32::from_rgb(251, 146, 60)));
                                            }

                                            // Quick Test Button
                                            ui.separator();
                                            if ui.small_button("⚡ Quick Test").clicked() {
                                                if dev.supports_linear {
                                                    intiface.send_linear(dev.index, 300, 1.0);
                                                } else if dev.supports_scalar || dev.supports_vibrate {
                                                    intiface.send_vibrate_single(dev.index, 0, 0.6);
                                                }
                                            }
                                        });

                                        ui.add_space(4.0);

                                        // Per-device latency offset
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Device Offset:").size(11.0).color(Color32::from_rgb(148, 163, 184)));
                                            let mut dev_offset = dev.latency_offset_ms;
                                            if ui.add(egui::Slider::new(&mut dev_offset, -250..=250).suffix(" ms")).changed() {
                                                intiface.set_device_latency_offset(dev.index, dev_offset);
                                                config.write().device_offsets_ms.insert(dev.name.clone(), dev_offset);
                                                let _ = config.write().save();
                                            }

                                            if ui.small_button("-10ms").clicked() {
                                                let next = (dev_offset - 10).clamp(-500, 500);
                                                intiface.set_device_latency_offset(dev.index, next);
                                                config.write().device_offsets_ms.insert(dev.name.clone(), next);
                                                let _ = config.write().save();
                                            }
                                            if ui.small_button("+10ms").clicked() {
                                                let next = (dev_offset + 10).clamp(-500, 500);
                                                intiface.set_device_latency_offset(dev.index, next);
                                                config.write().device_offsets_ms.insert(dev.name.clone(), next);
                                                let _ = config.write().save();
                                            }
                                            if dev_offset != 0 && ui.small_button("↺ 0ms").clicked() {
                                                intiface.set_device_latency_offset(dev.index, 0);
                                                config.write().device_offsets_ms.remove(&dev.name);
                                                let _ = config.write().save();
                                            }
                                        });
                                    });
                                ui.add_space(6.0);
                            }
                        });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // Footer row: Emergency stop & Close
                ui.horizontal(|ui| {
                    if ui.add(
                        egui::Button::new(RichText::new("🛑 EMERGENCY STOP ALL").color(Color32::WHITE).strong())
                            .fill(Color32::from_rgb(220, 38, 38)),
                    ).clicked() {
                        intiface.emergency_stop_all();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_dialog = true;
                        }
                    });
                });
            });

        if close_dialog {
            is_open = false;
        }
        *open = is_open;
    }
}
