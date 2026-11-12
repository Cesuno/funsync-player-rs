use crate::config::AppConfig;
use crate::embedded_player::EmbeddedPlayer;
use egui::{Color32, Context, Frame, RichText, Rounding, Stroke};
use parking_lot::RwLock;
use std::sync::Arc;

#[allow(dead_code)]
pub struct PicturePopover;

#[allow(dead_code)]
impl PicturePopover {
    pub fn render(
        ctx: &Context,
        open: &mut bool,
        config: &Arc<RwLock<AppConfig>>,
        embedded_player: &mut Option<EmbeddedPlayer>,
    ) {
        if !*open {
            return;
        }

        let mut is_open = *open;
        let mut close_dialog = false;

        egui::Window::new("🎨 Picture Tuning")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(false)
            .default_width(320.0)
            .anchor(egui::Align2::RIGHT_TOP, [-24.0, 56.0])
            .frame(
                Frame::window(&ctx.style())
                    .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 245))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 45, 68)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                ui.heading(RichText::new("Video Picture & Shaders").size(15.0).strong());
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

                // Actions: Reset & Close
                ui.horizontal(|ui| {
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

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_dialog = true;
                        }
                    });
                });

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
            });

        if close_dialog {
            is_open = false;
        }
        *open = is_open;
    }
}
