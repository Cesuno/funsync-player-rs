use crate::ai_generator::AiStylePreset;
use crate::config::{
    clamp_ui_scale, AiInferStyle, AppConfig, AspectRatioMode, KeymapPreset, MpvQualityPreset,
    PlaybackRepeatMode, StartupDirMode, ThemePreset, KEYBINDING_ACTIONS, MAX_UI_SCALE, MIN_UI_SCALE,
};
use crate::keybindings::format_captured_gdk_shortcut;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

/// Actions emitted by the native Adwaita Preferences dialog back to the app controller.
#[derive(Debug, Clone)]
pub enum SettingsEvent {
    ApplyConfig(Box<AppConfig>),
    ReconnectIntiface(String),
    ClearThumbnailCache,
    ResetAllConfig,
    OpenDiagnostics,
}

/// Presents a native searchable `AdwPreferencesDialog` across all 7 FunSync settings categories.
pub fn present_settings_dialog<F>(
    parent: &gtk4::Window,
    initial_cfg: AppConfig,
    cache_stats: (usize, u64),
    on_event: F,
) where
    F: Fn(SettingsEvent) + 'static,
{
    let cfg = Rc::new(RefCell::new(initial_cfg));
    let on_event: Rc<dyn Fn(SettingsEvent)> = Rc::new(on_event);
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .search_enabled(true)
        .content_width(720)
        .content_height(640)
        .build();

    let emit_cfg = {
        let cfg = cfg.clone();
        let cb = on_event.clone();
        Rc::new(move || {
            cb(SettingsEvent::ApplyConfig(Box::new(cfg.borrow().clone())));
        })
    };

    // ===== 1. APPEARANCE =====
    let appear_page = adw::PreferencesPage::builder()
        .title("Appearance")
        .icon_name("preferences-desktop-theme-symbolic")
        .build();
    let appear_group = adw::PreferencesGroup::builder()
        .title("Theme &amp; Density")
        .build();

    let themes = [
        ThemePreset::MidnightDark,
        ThemePreset::OledBlack,
        ThemePreset::HighContrast,
    ];
    let theme_names: Vec<&str> = themes.iter().map(|t| t.display_name()).collect();
    let theme_combo = adw::ComboRow::builder()
        .title("Color Theme")
        .model(&gtk4::StringList::new(&theme_names))
        .selected(
            themes
                .iter()
                .position(|t| *t == cfg.borrow().theme_preset)
                .unwrap_or(0) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        theme_combo.connect_selected_notify(move |c| {
            if let Some(&preset) = themes.get(c.selected() as usize) {
                cfg.borrow_mut().theme_preset = preset;
                emit_cfg();
            }
        });
    }
    appear_group.add(&theme_combo);

    let scale_spin = adw::SpinRow::with_range(MIN_UI_SCALE as f64, MAX_UI_SCALE as f64, 0.05);
    scale_spin.set_digits(2);
    scale_spin.set_title("UI Density Scale");
    scale_spin.set_subtitle("Adjust typography and control density");
    scale_spin.set_value(cfg.borrow().ui_scale as f64);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        scale_spin.connect_value_notify(move |s| {
            cfg.borrow_mut().ui_scale = clamp_ui_scale(s.value() as f32);
            emit_cfg();
        });
    }
    appear_group.add(&scale_spin);

    let hidden_switch = adw::SwitchRow::builder()
        .title("Show Hidden Files")
        .subtitle("Include dot-files and hidden folders in Library browser")
        .active(cfg.borrow().show_hidden_files)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        hidden_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().show_hidden_files = sw.is_active();
            emit_cfg();
        });
    }
    appear_group.add(&hidden_switch);
    appear_page.add(&appear_group);
    dialog.add(&appear_page);

    // ===== 2. PLAYBACK =====
    let play_page = adw::PreferencesPage::builder()
        .title("Playback")
        .icon_name("media-playback-start-symbolic")
        .build();
    let play_group = adw::PreferencesGroup::builder()
        .title("Video &amp; OSD Behavior")
        .build();

    let qualities = [
        MpvQualityPreset::Performance,
        MpvQualityPreset::Balanced,
        MpvQualityPreset::HighQuality,
    ];
    let q_names: Vec<&str> = qualities.iter().map(|q| q.display_name()).collect();
    let quality_combo = adw::ComboRow::builder()
        .title("Default MPV Quality Profile")
        .model(&gtk4::StringList::new(&q_names))
        .selected(
            qualities
                .iter()
                .position(|q| *q == cfg.borrow().mpv_quality)
                .unwrap_or(1) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        quality_combo.connect_selected_notify(move |c| {
            if let Some(&q) = qualities.get(c.selected() as usize) {
                cfg.borrow_mut().mpv_quality = q;
                emit_cfg();
            }
        });
    }
    play_group.add(&quality_combo);

    let aspect_names: Vec<&str> = AspectRatioMode::ALL
        .iter()
        .map(|a| a.display_name())
        .collect();
    let aspect_combo = adw::ComboRow::builder()
        .title("Default Aspect Ratio")
        .model(&gtk4::StringList::new(&aspect_names))
        .selected(
            AspectRatioMode::ALL
                .iter()
                .position(|a| *a == cfg.borrow().aspect_ratio)
                .unwrap_or(0) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        aspect_combo.connect_selected_notify(move |c| {
            if let Some(&ar) = AspectRatioMode::ALL.get(c.selected() as usize) {
                cfg.borrow_mut().aspect_ratio = ar;
                emit_cfg();
            }
        });
    }
    play_group.add(&aspect_combo);

    let repeats = [
        PlaybackRepeatMode::Off,
        PlaybackRepeatMode::RepeatAll,
        PlaybackRepeatMode::RepeatOne,
    ];
    let rep_names: Vec<&str> = repeats.iter().map(|r| r.display_name()).collect();
    let rep_combo = adw::ComboRow::builder()
        .title("Repeat Mode")
        .model(&gtk4::StringList::new(&rep_names))
        .selected(
            repeats
                .iter()
                .position(|r| *r == cfg.borrow().repeat_mode)
                .unwrap_or(1) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        rep_combo.connect_selected_notify(move |c| {
            if let Some(&rm) = repeats.get(c.selected() as usize) {
                cfg.borrow_mut().repeat_mode = rm;
                emit_cfg();
            }
        });
    }
    play_group.add(&rep_combo);

    let resume_switch = adw::SwitchRow::builder()
        .title("Remember Playback Position")
        .subtitle("Save timestamps for Continue Watching shelf")
        .active(cfg.borrow().remember_playback_position)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        resume_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().remember_playback_position = sw.is_active();
            emit_cfg();
        });
    }
    play_group.add(&resume_switch);

    let autonext_switch = adw::SwitchRow::builder()
        .title("Auto-Advance Next Item on EOF")
        .active(cfg.borrow().auto_next_on_eof)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        autonext_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().auto_next_on_eof = sw.is_active();
            emit_cfg();
        });
    }
    play_group.add(&autonext_switch);

    let osd_spin = adw::SpinRow::with_range(0.5, 15.0, 0.5);
    osd_spin.set_digits(1);
    osd_spin.set_title("OSD Auto-Hide Delay (seconds)");
    osd_spin.set_value(cfg.borrow().osd_auto_hide_secs as f64);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        osd_spin.connect_value_notify(move |s| {
            cfg.borrow_mut().osd_auto_hide_secs = s.value() as f32;
            emit_cfg();
        });
    }
    play_group.add(&osd_spin);

    let seek_spin = adw::SpinRow::with_range(1.0, 60.0, 1.0);
    seek_spin.set_title("Arrow Key Seek Step (seconds)");
    seek_spin.set_value(cfg.borrow().seek_step_secs);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        seek_spin.connect_value_notify(move |s| {
            cfg.borrow_mut().seek_step_secs = s.value();
            emit_cfg();
        });
    }
    play_group.add(&seek_spin);

    let fast_seek_switch = adw::SwitchRow::builder()
        .title("Fast Keyframe Seek on Timeline")
        .subtitle("Jump to nearest keyframe on click or scrub release for instant seeking; dragging always uses keyframes")
        .active(cfg.borrow().fast_seek)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        fast_seek_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().fast_seek = sw.is_active();
            emit_cfg();
        });
    }
    play_group.add(&fast_seek_switch);

    play_page.add(&play_group);
    dialog.add(&play_page);

    // ===== 3. KEYBINDINGS =====
    let keys_page = adw::PreferencesPage::builder()
        .title("Shortcuts")
        .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
        .build();
    let preset_group = adw::PreferencesGroup::builder()
        .title("Keymap Preset")
        .build();
    let presets = [KeymapPreset::Default, KeymapPreset::Mpv, KeymapPreset::Vlc];
    let preset_names: Vec<&str> = presets.iter().map(|p| p.display_name()).collect();
    let preset_combo = adw::ComboRow::builder()
        .title("Preset Layout")
        .model(&gtk4::StringList::new(&preset_names))
        .selected(
            presets
                .iter()
                .position(|p| *p == cfg.borrow().keymap_preset)
                .unwrap_or(0) as u32,
        )
        .build();

    let bindings_group = adw::PreferencesGroup::builder()
        .title("Custom Shortcut Bindings")
        .description("Click any binding pill to press a new key combination")
        .build();

    let binding_labels: Rc<RefCell<Vec<(&'static str, gtk4::Button)>>> =
        Rc::new(RefCell::new(Vec::new()));

    let refresh_binding_buttons = {
        let cfg = cfg.clone();
        let labels = binding_labels.clone();
        Rc::new(move || {
            let eff = cfg.borrow().effective_keybindings();
            for (action, btn) in labels.borrow().iter() {
                let text = eff.get(*action).cloned().unwrap_or_default();
                btn.set_label(&text);
            }
        })
    };

    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let refresh = refresh_binding_buttons.clone();
        preset_combo.connect_selected_notify(move |c| {
            if let Some(&preset) = presets.get(c.selected() as usize) {
                {
                    let mut guard = cfg.borrow_mut();
                    guard.keymap_preset = preset;
                    guard.keybindings = preset.get_keybindings();
                }
                refresh();
                emit_cfg();
            }
        });
    }
    preset_group.add(&preset_combo);

    let reset_keys_btn = gtk4::Button::builder()
        .label("Reset Shortcuts")
        .valign(gtk4::Align::Center)
        .build();
    reset_keys_btn.add_css_class("flat");
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let refresh = refresh_binding_buttons.clone();
        reset_keys_btn.connect_clicked(move |_| {
            {
                let mut g = cfg.borrow_mut();
                g.keybindings = g.keymap_preset.get_keybindings();
            }
            refresh();
            emit_cfg();
        });
    }
    bindings_group.set_header_suffix(Some(&reset_keys_btn));

    for &(action_id, action_label) in KEYBINDING_ACTIONS {
        let eff = cfg.borrow().effective_keybindings();
        let current_spec = eff.get(action_id).cloned().unwrap_or_default();
        let row = adw::ActionRow::builder().title(action_label).build();
        let key_btn = gtk4::Button::builder()
            .label(&current_spec)
            .valign(gtk4::Align::Center)
            .build();
        key_btn.add_css_class("shortcut-kbd");

        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            let refresh = refresh_binding_buttons.clone();
            let dlg_weak = dialog.downgrade();
            let title = action_label.to_string();
            key_btn.connect_clicked(move |_| {
                if let Some(dlg) = dlg_weak.upgrade() {
                    prompt_capture_shortcut(
                        &dlg,
                        action_id,
                        &title,
                        cfg.clone(),
                        emit_cfg.clone(),
                        refresh.clone(),
                    );
                }
            });
        }

        row.add_suffix(&key_btn);
        bindings_group.add(&row);
        binding_labels.borrow_mut().push((action_id, key_btn));
    }

    keys_page.add(&preset_group);
    keys_page.add(&bindings_group);
    dialog.add(&keys_page);

    // ===== 4. HAPTICS & INTIFACE =====
    let haptics_page = adw::PreferencesPage::builder()
        .title("Haptics")
        .icon_name("funsync-haptic-symbolic")
        .build();
    let intiface_group = adw::PreferencesGroup::builder()
        .title("Intiface Engine Connection")
        .build();

    let url_row = adw::EntryRow::builder()
        .title("WebSocket Server URL")
        .show_apply_button(true)
        .text(&cfg.borrow().intiface_url)
        .build();
    {
        let cfg = cfg.clone();
        let cb = on_event.clone();
        let emit_cfg = emit_cfg.clone();
        url_row.connect_apply(move |entry| {
            let url = entry.text().trim().to_string();
            if !url.is_empty() {
                cfg.borrow_mut().intiface_url = url.clone();
                emit_cfg();
                cb(SettingsEvent::ReconnectIntiface(url));
            }
        });
    }
    intiface_group.add(&url_row);

    let global_off_spin = adw::SpinRow::with_range(-500.0, 500.0, 10.0);
    global_off_spin.set_title("Global Haptic Sync Offset (ms)");
    global_off_spin.set_value(cfg.borrow().global_offset_ms as f64);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        global_off_spin.connect_value_notify(move |s| {
            cfg.borrow_mut().global_offset_ms = s.value().round() as i64;
            emit_cfg();
        });
    }
    intiface_group.add(&global_off_spin);

    let lin_min_spin = adw::SpinRow::with_range(0.0, 90.0, 2.0);
    lin_min_spin.set_title("Linear Stroker Min Position (%)");
    lin_min_spin.set_value(cfg.borrow().linear_min * 100.0);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        lin_min_spin.connect_value_notify(move |s| {
            let max = cfg.borrow().linear_max;
            cfg.borrow_mut().linear_min = (s.value() / 100.0).clamp(0.0, (max - 0.05).max(0.0));
            emit_cfg();
        });
    }
    intiface_group.add(&lin_min_spin);

    let lin_max_spin = adw::SpinRow::with_range(10.0, 100.0, 2.0);
    lin_max_spin.set_title("Linear Stroker Max Position (%)");
    lin_max_spin.set_value(cfg.borrow().linear_max * 100.0);
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        lin_max_spin.connect_value_notify(move |s| {
            let min = cfg.borrow().linear_min;
            cfg.borrow_mut().linear_max = (s.value() / 100.0).clamp((min + 0.05).min(1.0), 1.0);
            emit_cfg();
        });
    }
    intiface_group.add(&lin_max_spin);

    haptics_page.add(&intiface_group);
    dialog.add(&haptics_page);

    // ===== 5. AI FUNSCRIPT GENERATOR =====
    let ai_page = adw::PreferencesPage::builder()
        .title("AI Generator")
        .icon_name("funsync-ai-symbolic")
        .build();
    let ai_group = adw::PreferencesGroup::builder()
        .title("Audio-to-Funscript Automation")
        .build();

    let auto_ai_switch = adw::SwitchRow::builder()
        .title("Auto-Generate Missing Funscript on Play")
        .subtitle("Queues AI generation when opening a video without a .funscript")
        .active(cfg.borrow().auto_ai_funscript)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        auto_ai_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().auto_ai_funscript = sw.is_active();
            emit_cfg();
        });
    }
    ai_group.add(&auto_ai_switch);

    let ai_presets = AiStylePreset::ALL;
    let ai_preset_names: Vec<&str> = ai_presets.iter().map(|p| p.display_name()).collect();
    let ai_preset_combo = adw::ComboRow::builder()
        .title("Default AI Style Preset")
        .model(&gtk4::StringList::new(&ai_preset_names))
        .selected(
            ai_presets
                .iter()
                .position(|p| *p == cfg.borrow().default_ai_preset)
                .unwrap_or(0) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        ai_preset_combo.connect_selected_notify(move |c| {
            if let Some(&p) = ai_presets.get(c.selected() as usize) {
                cfg.borrow_mut().default_ai_preset = p;
                emit_cfg();
            }
        });
    }
    ai_group.add(&ai_preset_combo);

    let infer_styles = [
        AiInferStyle::Music,
        AiInferStyle::Clench,
        AiInferStyle::CockHero,
    ];
    let infer_names: Vec<&str> = infer_styles.iter().map(|i| i.display_name()).collect();
    let infer_combo = adw::ComboRow::builder()
        .title("Inference Mode")
        .model(&gtk4::StringList::new(&infer_names))
        .selected(
            infer_styles
                .iter()
                .position(|i| *i == cfg.borrow().ai_infer_style)
                .unwrap_or(0) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        infer_combo.connect_selected_notify(move |c| {
            if let Some(&s) = infer_styles.get(c.selected() as usize) {
                cfg.borrow_mut().ai_infer_style = s;
                emit_cfg();
            }
        });
    }
    ai_group.add(&infer_combo);

    let dsp_only_switch = adw::SwitchRow::builder()
        .title("DSP-Only Beat Extraction")
        .active(cfg.borrow().ai_dsp_only)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        dsp_only_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().ai_dsp_only = sw.is_active();
            emit_cfg();
        });
    }
    ai_group.add(&dsp_only_switch);

    let no_bounce_switch = adw::SwitchRow::builder()
        .title("Disable High-Peak Sub-Bounce")
        .active(cfg.borrow().ai_no_bounce)
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        no_bounce_switch.connect_active_notify(move |sw| {
            cfg.borrow_mut().ai_no_bounce = sw.is_active();
            emit_cfg();
        });
    }
    ai_group.add(&no_bounce_switch);

    let ai_paths_group = adw::PreferencesGroup::builder()
        .title("AI Engine &amp; Script Paths")
        .build();

    let engine_row = make_folder_picker_row(
        "AI Engine Directory (infer.py)",
        &cfg.borrow().ai_generator_dir,
        parent,
        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            move |chosen| {
                cfg.borrow_mut().ai_generator_dir = chosen;
                emit_cfg();
            }
        },
    );
    ai_paths_group.add(&engine_row);

    let scripts_row = make_folder_picker_row(
        "Central AI Scripts Output Folder",
        &cfg.borrow().ai_scripts_dir,
        parent,
        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            move |chosen| {
                cfg.borrow_mut().ai_scripts_dir = chosen;
                emit_cfg();
            }
        },
    );
    ai_paths_group.add(&scripts_row);

    ai_page.add(&ai_group);
    ai_page.add(&ai_paths_group);
    dialog.add(&ai_page);

    // ===== 6. LIBRARY & STARTUP PATHS =====
    let lib_page = adw::PreferencesPage::builder()
        .title("Library")
        .icon_name("folder-videos-symbolic")
        .build();
    let startup_group = adw::PreferencesGroup::builder()
        .title("Startup Folder Behavior")
        .build();
    let startup_modes = [StartupDirMode::LastVisited, StartupDirMode::CustomFolder];
    let st_names: Vec<&str> = startup_modes.iter().map(|m| m.display_name()).collect();
    let startup_combo = adw::ComboRow::builder()
        .title("On Startup Open")
        .model(&gtk4::StringList::new(&st_names))
        .selected(
            startup_modes
                .iter()
                .position(|m| *m == cfg.borrow().startup_dir_mode)
                .unwrap_or(0) as u32,
        )
        .build();
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        startup_combo.connect_selected_notify(move |c| {
            if let Some(&m) = startup_modes.get(c.selected() as usize) {
                cfg.borrow_mut().startup_dir_mode = m;
                emit_cfg();
            }
        });
    }
    startup_group.add(&startup_combo);

    let init_custom = cfg
        .borrow()
        .startup_custom_dir
        .clone()
        .unwrap_or_else(AppConfig::get_default_dir);
    let custom_dir_row = make_folder_picker_row(
        "Custom Startup Folder",
        &init_custom,
        parent,
        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            move |chosen| {
                cfg.borrow_mut().startup_custom_dir = Some(chosen);
                cfg.borrow_mut().startup_dir_mode = StartupDirMode::CustomFolder;
                emit_cfg();
            }
        },
    );
    startup_group.add(&custom_dir_row);
    lib_page.add(&startup_group);
    dialog.add(&lib_page);

    // ===== 7. SYSTEM & CACHE =====
    let sys_page = adw::PreferencesPage::builder()
        .title("System")
        .icon_name("preferences-system-symbolic")
        .build();
    let cache_group = adw::PreferencesGroup::builder()
        .title("Thumbnails &amp; Diagnostics")
        .build();

    let (thumb_cnt, thumb_bytes) = cache_stats;
    let mb = thumb_bytes as f64 / (1024.0 * 1024.0);
    let cache_row = adw::ActionRow::builder()
        .title("Thumbnail &amp; Storyboard Disk Cache")
        .subtitle(format!("{thumb_cnt} cached image(s) • {mb:.1} MB"))
        .build();
    let clear_cache_btn = gtk4::Button::builder()
        .label("Clear Cache…")
        .valign(gtk4::Align::Center)
        .build();
    clear_cache_btn.add_css_class("destructive-action");
    {
        let cb = on_event.clone();
        let dlg_weak = dialog.downgrade();
        let row_ref = cache_row.clone();
        clear_cache_btn.connect_clicked(move |_| {
            let alert = adw::AlertDialog::builder()
                .heading("Clear Thumbnail Cache?")
                .body("Thumbnails and hover storyboards will regenerate automatically when browsing.")
                .build();
            alert.add_responses(&[("cancel", "Cancel"), ("clear", "Clear Cache")]);
            alert.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
            let cb_in = cb.clone();
            let r_in = row_ref.clone();
            let parent_w = dlg_weak.upgrade();
            alert.choose(parent_w.as_ref(), gio::Cancellable::NONE, move |resp| {
                if resp == "clear" {
                    cb_in(SettingsEvent::ClearThumbnailCache);
                    r_in.set_subtitle("0 cached image(s) • 0.0 MB");
                }
            });
        });
    }
    cache_row.add_suffix(&clear_cache_btn);
    cache_group.add(&cache_row);

    let diag_row = adw::ActionRow::builder()
        .title("Diagnostics &amp; Log Console")
        .subtitle("Inspect Intiface, MPV, and SyncWorker logs (F12)")
        .activatable(true)
        .build();
    diag_row.add_suffix(&gtk4::Image::from_icon_name("go-next-symbolic"));
    {
        let cb = on_event.clone();
        diag_row.connect_activated(move |_| cb(SettingsEvent::OpenDiagnostics));
    }
    cache_group.add(&diag_row);

    let reset_group = adw::PreferencesGroup::new();
    let reset_row = adw::ActionRow::builder()
        .title("Reset All Preferences to Defaults")
        .subtitle("Restores default settings, keybindings, and UI scale")
        .build();
    let reset_all_btn = gtk4::Button::builder()
        .label("Reset All…")
        .valign(gtk4::Align::Center)
        .build();
    reset_all_btn.add_css_class("destructive-action");
    {
        let cb = on_event.clone();
        let dlg_weak = dialog.downgrade();
        reset_all_btn.connect_clicked(move |_| {
            let alert = adw::AlertDialog::builder()
                .heading("Reset All Settings?")
                .body("This resets all preferences, custom keybindings, and theme settings to factory defaults.")
                .build();
            alert.add_responses(&[("cancel", "Cancel"), ("reset", "Reset Defaults")]);
            alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
            let cb_in = cb.clone();
            let dlg_in = dlg_weak.clone();
            let parent_w = dlg_weak.upgrade();
            alert.choose(parent_w.as_ref(), gio::Cancellable::NONE, move |resp| {
                if resp == "reset" {
                    cb_in(SettingsEvent::ResetAllConfig);
                    if let Some(d) = dlg_in.upgrade() {
                        d.close();
                    }
                }
            });
        });
    }
    reset_row.add_suffix(&reset_all_btn);
    reset_group.add(&reset_row);

    sys_page.add(&cache_group);
    sys_page.add(&reset_group);
    dialog.add(&sys_page);

    dialog.present(Some(parent));
}

fn make_folder_picker_row<F>(
    title: &str,
    initial_path: &std::path::Path,
    window: &gtk4::Window,
    on_pick: F,
) -> adw::ActionRow
where
    F: Fn(PathBuf) + 'static,
{
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title).as_str())
        .subtitle(glib::markup_escape_text(initial_path.to_string_lossy().as_ref()).as_str())
        .build();
    let choose_btn = gtk4::Button::builder()
        .icon_name("folder-open-symbolic")
        .label("Browse…")
        .valign(gtk4::Align::Center)
        .build();
    let win_weak = window.downgrade();
    let row_weak = row.downgrade();
    let on_pick = Rc::new(on_pick);
    choose_btn.connect_clicked(move |_| {
        let fd = gtk4::FileDialog::builder().title("Select Folder").build();
        let parent_win = win_weak.upgrade();
        let rw = row_weak.clone();
        let cb = on_pick.clone();
        fd.select_folder(parent_win.as_ref(), gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res {
                if let Some(path) = file.path() {
                    if let Some(r) = rw.upgrade() {
                        r.set_subtitle(glib::markup_escape_text(path.to_string_lossy().as_ref()).as_str());
                    }
                    cb(path);
                }
            }
        });
    });
    row.add_suffix(&choose_btn);
    row
}

fn prompt_capture_shortcut(
    parent_dialog: &adw::PreferencesDialog,
    action_id: &'static str,
    action_title: &str,
    cfg: Rc<RefCell<AppConfig>>,
    emit_cfg: Rc<dyn Fn()>,
    refresh_buttons: Rc<dyn Fn()>,
) {
    let alert = adw::AlertDialog::builder()
        .heading(format!("Rebind \"{action_title}\""))
        .body("Press any key combination now, or click Cancel.")
        .build();
    alert.add_responses(&[("cancel", "Cancel")]);
    alert.set_close_response("cancel");

    let key_ctrl = gtk4::EventControllerKey::new();
    let alert_weak = alert.downgrade();
    let action_key = action_id.to_string();
    key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
        if let Some(spec) = format_captured_gdk_shortcut(keyval, state) {
            cfg.borrow_mut().keybindings.insert(action_key.clone(), spec);
            refresh_buttons();
            emit_cfg();
            if let Some(d) = alert_weak.upgrade() {
                d.close();
            }
            return gtk4::glib::Propagation::Stop;
        }
        gtk4::glib::Propagation::Proceed
    });
    alert.add_controller(key_ctrl);
    alert.present(Some(parent_dialog));
}
