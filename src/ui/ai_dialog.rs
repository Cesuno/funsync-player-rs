use crate::ai_generator::{AiGenerator, AiJobParams, AiJobState, AiStylePreset};
use crate::config::{AiInferStyle, AppConfig};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Presents a clean Single-Video AdwDialog for generating an AI `.funscript`,
/// with collapsible advanced parameters and live progress that continues safely in background.
pub fn present_ai_dialog<F>(
    parent: &gtk4::Window,
    video_path: PathBuf,
    cfg: &AppConfig,
    ai_generator: Arc<AiGenerator>,
    on_start: F,
) where
    F: Fn(AiJobParams) + 'static,
{
    let filename = video_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Video");

    let mut params = AiJobParams::new_for_video(&video_path, &cfg.ai_scripts_dir, "edge");
    cfg.default_ai_preset.apply_to_params(&mut params);
    params.infer_style = cfg.ai_infer_style;
    params.kick_sensitivity = cfg.ai_kick_sensitivity;
    params.kick_boost = cfg.ai_kick_boost;
    params.dsp_only = cfg.ai_dsp_only;
    params.allow_bounce = !cfg.ai_no_bounce;
    params.window_sec = cfg.ai_window_sec;
    params.latency_ms = cfg.ai_latency_ms;

    let dialog = adw::Dialog::builder()
        .title("Generate AI Funscript")
        .content_width(480)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    toolbar.add_top_bar(&header);

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(600)
        .build();
    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .margin_start(18)
        .margin_end(18)
        .margin_top(12)
        .margin_bottom(18)
        .build();

    // Header info group
    let info_group = adw::PreferencesGroup::builder()
        .title("Target Media")
        .build();
    let file_row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(filename).as_str())
        .subtitle(
            glib::markup_escape_text(params.output_path.to_string_lossy().as_ref()).as_str(),
        )
        .build();
    file_row.add_prefix(&gtk4::Image::from_icon_name("funsync-ai-symbolic"));
    info_group.add(&file_row);
    content.append(&info_group);

    // Preset & Mode Group
    let main_group = adw::PreferencesGroup::builder()
        .title("Generation Profile")
        .build();
    let preset_names: Vec<&str> = AiStylePreset::ALL.iter().map(|p| p.display_name()).collect();
    let preset_combo = adw::ComboRow::builder()
        .title("Style Preset")
        .subtitle(params.preset.description())
        .model(&gtk4::StringList::new(&preset_names))
        .selected(
            AiStylePreset::ALL
                .iter()
                .position(|p| *p == params.preset)
                .unwrap_or(0) as u32,
        )
        .build();
    main_group.add(&preset_combo);

    let infer_styles = [
        AiInferStyle::Music,
        AiInferStyle::Clench,
        AiInferStyle::CockHero,
    ];
    let infer_names: Vec<&str> = infer_styles.iter().map(|s| s.display_name()).collect();
    let infer_combo = adw::ComboRow::builder()
        .title("Inference Mode")
        .model(&gtk4::StringList::new(&infer_names))
        .selected(
            infer_styles
                .iter()
                .position(|s| *s == params.infer_style)
                .unwrap_or(0) as u32,
        )
        .build();
    main_group.add(&infer_combo);

    // Collapsible Advanced Parameters
    let adv_expander = adw::ExpanderRow::builder()
        .title("Advanced DSP &amp; Thresholds")
        .subtitle("Silence gate, stroke limits, cadence, bounce &amp; offset")
        .build();

    let silence_spin = adw::SpinRow::with_range(0.005, 0.25, 0.005);
    silence_spin.set_digits(3);
    silence_spin.set_title("Silence Threshold");
    silence_spin.set_value(params.silence_thresh as f64);
    adv_expander.add_row(&silence_spin);

    let min_stroke_spin = adw::SpinRow::with_range(0.02, 0.40, 0.01);
    min_stroke_spin.set_digits(2);
    min_stroke_spin.set_title("Min Stroke Depth");
    min_stroke_spin.set_value(params.min_stroke as f64);
    adv_expander.add_row(&min_stroke_spin);

    let max_speed_spin = adw::SpinRow::with_range(150.0, 900.0, 25.0);
    max_speed_spin.set_title("Max Motor Speed (u/s)");
    max_speed_spin.set_value(params.max_speed as f64);
    adv_expander.add_row(&max_speed_spin);

    let min_int_spin = adw::SpinRow::with_range(50.0, 400.0, 10.0);
    min_int_spin.set_title("Min Stroke Interval (ms)");
    min_int_spin.set_value(params.min_interval_ms as f64);
    adv_expander.add_row(&min_int_spin);

    let kick_sens_spin = adw::SpinRow::with_range(0.2, 3.0, 0.05);
    kick_sens_spin.set_digits(2);
    kick_sens_spin.set_title("Kick Sensitivity");
    kick_sens_spin.set_value(params.kick_sensitivity as f64);
    adv_expander.add_row(&kick_sens_spin);

    let kick_boost_spin = adw::SpinRow::with_range(0.5, 3.0, 0.05);
    kick_boost_spin.set_digits(2);
    kick_boost_spin.set_title("Kick Boost");
    kick_boost_spin.set_value(params.kick_boost as f64);
    adv_expander.add_row(&kick_boost_spin);

    let window_spin = adw::SpinRow::with_range(2.0, 60.0, 1.0);
    window_spin.set_title("Analysis Window (s)");
    window_spin.set_value(params.window_sec as f64);
    adv_expander.add_row(&window_spin);

    let bpm_hint_spin = adw::SpinRow::with_range(0.0, 240.0, 1.0);
    bpm_hint_spin.set_title("BPM Hint (0 = Auto)");
    bpm_hint_spin.set_value(params.bpm_hint.unwrap_or(0.0) as f64);
    adv_expander.add_row(&bpm_hint_spin);

    let latency_spin = adw::SpinRow::with_range(-300.0, 300.0, 5.0);
    latency_spin.set_title("Script Lead / Latency (ms)");
    latency_spin.set_value(params.latency_ms as f64);
    adv_expander.add_row(&latency_spin);

    let bounce_switch = adw::SwitchRow::builder()
        .title("Allow 16th-Note Sub-Bounce")
        .active(params.allow_bounce)
        .build();
    adv_expander.add_row(&bounce_switch);

    let dsp_switch = adw::SwitchRow::builder()
        .title("DSP-Only Mode (Skip Neural Model)")
        .active(params.dsp_only)
        .build();
    adv_expander.add_row(&dsp_switch);

    main_group.add(&adv_expander);
    content.append(&main_group);

    // Preset sync to advanced rows
    let adv_params = std::rc::Rc::new(std::cell::RefCell::new(params));
    let syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    let custom_preset_idx = AiStylePreset::ALL
        .iter()
        .position(|p| *p == AiStylePreset::Custom)
        .unwrap_or(AiStylePreset::ALL.len().saturating_sub(1)) as u32;

    let mark_custom = {
        let ap = adv_params.clone();
        let sync = syncing.clone();
        let pc = preset_combo.clone();
        std::rc::Rc::new(move || {
            if sync.get() {
                return;
            }
            ap.borrow_mut().preset = AiStylePreset::Custom;
            sync.set(true);
            pc.set_selected(custom_preset_idx);
            pc.set_subtitle(AiStylePreset::Custom.description());
            sync.set(false);
        })
    };

    {
        let ap = adv_params.clone();
        let sync = syncing.clone();
        let s1 = silence_spin.clone();
        let s2 = min_stroke_spin.clone();
        let s3 = max_speed_spin.clone();
        let s4 = min_int_spin.clone();
        let sw = bounce_switch.clone();
        preset_combo.connect_selected_notify(move |c| {
            if sync.get() {
                return;
            }
            if let Some(&p) = AiStylePreset::ALL.get(c.selected() as usize) {
                sync.set(true);
                c.set_subtitle(p.description());
                let mut guard = ap.borrow_mut();
                p.apply_to_params(&mut guard);
                if p != AiStylePreset::Custom {
                    s1.set_value(guard.silence_thresh as f64);
                    s2.set_value(guard.min_stroke as f64);
                    s3.set_value(guard.max_speed as f64);
                    s4.set_value(guard.min_interval_ms as f64);
                    sw.set_active(guard.allow_bounce);
                }
                sync.set(false);
            }
        });
    }
    {
        let ap = adv_params.clone();
        infer_combo.connect_selected_notify(move |c| {
            if let Some(&st) = infer_styles.get(c.selected() as usize) {
                ap.borrow_mut().infer_style = st;
            }
        });
    }
    {
        let ap = adv_params.clone();
        let mc = mark_custom.clone();
        let sync = syncing.clone();
        silence_spin.connect_value_notify(move |s| {
            ap.borrow_mut().silence_thresh = s.value() as f32;
            if !sync.get() {
                mc();
            }
        });
    }
    {
        let ap = adv_params.clone();
        let mc = mark_custom.clone();
        let sync = syncing.clone();
        min_stroke_spin.connect_value_notify(move |s| {
            ap.borrow_mut().min_stroke = s.value() as f32;
            if !sync.get() {
                mc();
            }
        });
    }
    {
        let ap = adv_params.clone();
        let mc = mark_custom.clone();
        let sync = syncing.clone();
        max_speed_spin.connect_value_notify(move |s| {
            ap.borrow_mut().max_speed = s.value() as f32;
            if !sync.get() {
                mc();
            }
        });
    }
    {
        let ap = adv_params.clone();
        let mc = mark_custom.clone();
        let sync = syncing.clone();
        min_int_spin.connect_value_notify(move |s| {
            ap.borrow_mut().min_interval_ms = s.value() as u32;
            if !sync.get() {
                mc();
            }
        });
    }
    {
        let ap = adv_params.clone();
        kick_sens_spin
            .connect_value_notify(move |s| ap.borrow_mut().kick_sensitivity = s.value() as f32);
    }
    {
        let ap = adv_params.clone();
        kick_boost_spin.connect_value_notify(move |s| ap.borrow_mut().kick_boost = s.value() as f32);
    }
    {
        let ap = adv_params.clone();
        window_spin.connect_value_notify(move |s| ap.borrow_mut().window_sec = s.value() as f32);
    }
    {
        let ap = adv_params.clone();
        bpm_hint_spin.connect_value_notify(move |s| {
            let v = s.value() as f32;
            ap.borrow_mut().bpm_hint = if v > 0.5 { Some(v) } else { None };
        });
    }
    {
        let ap = adv_params.clone();
        latency_spin.connect_value_notify(move |s| ap.borrow_mut().latency_ms = s.value() as f32);
    }
    {
        let ap = adv_params.clone();
        let mc = mark_custom.clone();
        let sync = syncing.clone();
        bounce_switch.connect_active_notify(move |sw| {
            ap.borrow_mut().allow_bounce = sw.is_active();
            if !sync.get() {
                mc();
            }
        });
    }
    {
        let ap = adv_params.clone();
        dsp_switch.connect_active_notify(move |sw| ap.borrow_mut().dsp_only = sw.is_active());
    }

    // Inline error banner + Live Progress Card
    let error_banner = adw::Banner::builder()
        .title("AI generation error")
        .revealed(false)
        .build();
    content.append(&error_banner);

    let status_group = adw::PreferencesGroup::new();
    let status_row = adw::ActionRow::builder()
        .title("Ready")
        .subtitle("Audio extraction &amp; stroke synthesis run asynchronously")
        .build();
    let progress_bar = gtk4::ProgressBar::builder()
        .visible(false)
        .margin_top(6)
        .build();
    status_group.add(&status_row);
    content.append(&status_group);
    content.append(&progress_bar);

    // Action Footer Buttons
    let btn_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .halign(gtk4::Align::End)
        .build();
    let cancel_btn = gtk4::Button::builder().label("Close").build();
    let stop_btn = gtk4::Button::builder()
        .label("Cancel Job")
        .visible(false)
        .build();
    stop_btn.add_css_class("destructive-action");
    let start_btn = gtk4::Button::builder().label("Generate Script").build();
    start_btn.add_css_class("suggested-action");
    btn_box.append(&cancel_btn);
    btn_box.append(&stop_btn);
    btn_box.append(&start_btn);
    content.append(&btn_box);

    {
        let d_weak = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = d_weak.upgrade() {
                d.close();
            }
        });
    }
    {
        let ai_gen = ai_generator.clone();
        let vp_cancel = video_path.clone();
        stop_btn.connect_clicked(move |_| {
            ai_gen.cancel_job_for(&vp_cancel);
        });
    }
    {
        let ap = adv_params.clone();
        let on_start = std::rc::Rc::new(on_start);
        start_btn.connect_clicked(move |_| {
            on_start(ap.borrow().clone());
        });
    }

    scroll.set_child(Some(&content));
    toolbar.set_content(Some(&scroll));
    dialog.set_child(Some(&toolbar));

    // Poll AI job state cleanly while dialog is mapped
    let ai_poll = ai_generator;
    let vp_poll = video_path;
    let dlg_weak = dialog.downgrade();
    let eb_weak = error_banner.downgrade();
    let sr_weak = status_row.downgrade();
    let pb_weak = progress_bar.downgrade();
    let sb_weak = start_btn.downgrade();
    let stp_weak = stop_btn.downgrade();
    let cnl_weak = cancel_btn.downgrade();
    glib::timeout_add_local(Duration::from_millis(160), move || {
        let Some(dlg) = dlg_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !dlg.is_visible() {
            return glib::ControlFlow::Break;
        }
        let (Some(banner), Some(row), Some(pb), Some(start_b), Some(stop_b), Some(cancel_b)) = (
            eb_weak.upgrade(),
            sr_weak.upgrade(),
            pb_weak.upgrade(),
            sb_weak.upgrade(),
            stp_weak.upgrade(),
            cnl_weak.upgrade(),
        ) else {
            return glib::ControlFlow::Break;
        };

        update_ai_status_widgets(
            &ai_poll.get_state_for(&vp_poll),
            &banner,
            &row,
            &pb,
            &start_b,
            &stop_b,
            &cancel_b,
        );
        glib::ControlFlow::Continue
    });

    dialog.present(Some(parent));
}

fn update_ai_status_widgets(
    state: &AiJobState,
    error_banner: &adw::Banner,
    row: &adw::ActionRow,
    pb: &gtk4::ProgressBar,
    start_btn: &gtk4::Button,
    stop_btn: &gtk4::Button,
    close_btn: &gtk4::Button,
) {
    match state {
        AiJobState::Idle => {
            error_banner.set_revealed(false);
            row.set_title("Ready");
            row.set_subtitle("Press Generate Script to start analysis");
            pb.set_visible(false);
            start_btn.set_sensitive(true);
            stop_btn.set_visible(false);
            close_btn.set_label("Close");
        }
        AiJobState::Queued { .. } => {
            error_banner.set_revealed(false);
            row.set_title("Queued");
            row.set_subtitle("Waiting for active AI job to finish…");
            pb.set_visible(true);
            pb.pulse();
            start_btn.set_sensitive(false);
            stop_btn.set_visible(true);
            close_btn.set_label("Run in Background");
        }
        AiJobState::Running {
            started_at,
            status_msg,
            ..
        } => {
            error_banner.set_revealed(false);
            row.set_title(&format!("Generating… ({:.0}s)", started_at.elapsed().as_secs_f32()));
            row.set_subtitle(glib::markup_escape_text(status_msg).as_str());
            pb.set_visible(true);
            pb.pulse();
            start_btn.set_sensitive(false);
            stop_btn.set_visible(true);
            close_btn.set_label("Run in Background");
        }
        AiJobState::Success {
            bpm,
            keyframes,
            elapsed_secs,
            output_path,
            ..
        } => {
            error_banner.set_revealed(false);
            row.set_title(&format!(
                "Completed ({:.0} BPM • {keyframes} keyframes in {elapsed_secs:.1}s)",
                bpm
            ));
            let fname = Path::new(output_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("output.funscript");
            row.set_subtitle(glib::markup_escape_text(fname).as_str());
            pb.set_visible(false);
            start_btn.set_sensitive(true);
            stop_btn.set_visible(false);
            close_btn.set_label("Done");
        }
        AiJobState::Error { message, .. } => {
            let escaped = glib::markup_escape_text(message);
            error_banner.set_title(&format!("Generation Failed: {}", message));
            error_banner.set_revealed(true);
            row.set_title("Generation Failed");
            row.set_subtitle(escaped.as_str());
            pb.set_visible(false);
            start_btn.set_sensitive(true);
            stop_btn.set_visible(false);
            close_btn.set_label("Close");
        }
    }
}
