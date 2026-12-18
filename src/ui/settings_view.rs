use crate::ai_generator::AiStylePreset;
use crate::config::{
    clamp_ui_scale, AiInferStyle, AppConfig, AspectRatioMode, KeymapPreset, MpvQualityPreset,
    PlaybackRepeatMode, StartupDirMode, ThemePreset, KEYBINDING_ACTIONS, MAX_UI_SCALE, MIN_UI_SCALE,
};
use crate::keybindings::{find_duplicate_combos, format_captured_gdk_shortcut};
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

type BindingRow = (&'static str, adw::ActionRow, gtk4::Button);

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
    let presets = [
        KeymapPreset::Default,
        KeymapPreset::Mpv,
        KeymapPreset::Vlc,
        KeymapPreset::Custom,
    ];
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
    let preset_syncing = Rc::new(Cell::new(false));
    let custom_keymap_idx = presets
        .iter()
        .position(|p| *p == KeymapPreset::Custom)
        .unwrap_or(3) as u32;

    let bindings_group = adw::PreferencesGroup::builder()
        .title("Custom Shortcut Bindings")
        .description("Click any binding pill to press a new key combination")
        .build();

    let binding_rows: Rc<RefCell<Vec<BindingRow>>> = Rc::new(RefCell::new(Vec::new()));

    let refresh_binding_buttons = {
        let cfg = cfg.clone();
        let rows = binding_rows.clone();
        Rc::new(move || {
            let eff = cfg.borrow().effective_keybindings();
            let conflicts = build_action_conflict_summaries(&eff);
            for (action, row, btn) in rows.borrow().iter() {
                let text = eff.get(*action).cloned().unwrap_or_default();
                let is_empty = text.trim().is_empty();
                btn.set_label(if is_empty { "Unbound" } else { &text });
                if is_empty {
                    btn.add_css_class("dim-label");
                } else {
                    btn.remove_css_class("dim-label");
                }
                if let Some(conflict_msg) = conflicts.get(action) {
                    btn.add_css_class("warning");
                    row.set_subtitle(glib::markup_escape_text(conflict_msg).as_str());
                } else {
                    btn.remove_css_class("warning");
                    row.set_subtitle("");
                }
            }
        })
    };

    let mark_custom_preset: Rc<dyn Fn()> = {
        let cfg = cfg.clone();
        let pc = preset_combo.clone();
        let ps = preset_syncing.clone();
        Rc::new(move || {
            cfg.borrow_mut().keymap_preset = KeymapPreset::Custom;
            if pc.selected() != custom_keymap_idx {
                ps.set(true);
                pc.set_selected(custom_keymap_idx);
                ps.set(false);
            }
        })
    };

    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let refresh = refresh_binding_buttons.clone();
        let ps = preset_syncing.clone();
        preset_combo.connect_selected_notify(move |c| {
            if ps.get() {
                return;
            }
            if let Some(&preset) = presets.get(c.selected() as usize) {
                {
                    let mut guard = cfg.borrow_mut();
                    guard.keymap_preset = preset;
                    if preset != KeymapPreset::Custom {
                        guard.keybindings = preset.get_keybindings();
                    }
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
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(action_label).as_str())
            .build();
        let is_empty = current_spec.trim().is_empty();
        let key_btn = gtk4::Button::builder()
            .label(if is_empty { "Unbound" } else { &current_spec })
            .valign(gtk4::Align::Center)
            .build();
        key_btn.add_css_class("shortcut-kbd");
        if is_empty {
            key_btn.add_css_class("dim-label");
        }

        let clear_btn = gtk4::Button::builder()
            .icon_name("edit-clear-symbolic")
            .valign(gtk4::Align::Center)
            .tooltip_text("Unbind shortcut")
            .build();
        clear_btn.add_css_class("flat");

        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            let refresh = refresh_binding_buttons.clone();
            let mark_custom = mark_custom_preset.clone();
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
                        mark_custom.clone(),
                    );
                }
            });
        }
        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            let refresh = refresh_binding_buttons.clone();
            let mark_custom = mark_custom_preset.clone();
            clear_btn.connect_clicked(move |_| {
                cfg.borrow_mut()
                    .keybindings
                    .insert(action_id.to_string(), String::new());
                mark_custom();
                refresh();
                emit_cfg();
            });
        }

        row.add_suffix(&key_btn);
        row.add_suffix(&clear_btn);
        bindings_group.add(&row);
        binding_rows.borrow_mut().push((action_id, row, key_btn));
    }
    refresh_binding_buttons();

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
    let url_debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let debounce = url_debounce.clone();
        url_row.connect_changed(move |entry| {
            if let Some(id) = debounce.borrow_mut().take() {
                id.remove();
            }
            let url = entry.text().trim().to_string();
            if url.is_empty() {
                return;
            }
            let cfg_in = cfg.clone();
            let emit_in = emit_cfg.clone();
            let debounce_in = debounce.clone();
            let sid = glib::timeout_add_local_once(Duration::from_millis(600), move || {
                *debounce_in.borrow_mut() = None;
                cfg_in.borrow_mut().intiface_url = url;
                emit_in();
            });
            *debounce.borrow_mut() = Some(sid);
        });
    }
    {
        let cfg = cfg.clone();
        let cb = on_event.clone();
        let emit_cfg = emit_cfg.clone();
        let debounce = url_debounce.clone();
        url_row.connect_apply(move |entry| {
            if let Some(id) = debounce.borrow_mut().take() {
                id.remove();
            }
            let url = entry.text().trim().to_string();
            if !url.is_empty() {
                cfg.borrow_mut().intiface_url = url.clone();
                emit_cfg();
                cb(SettingsEvent::ReconnectIntiface(url));
            }
        });
    }
    {
        let debounce = url_debounce.clone();
        dialog.connect_closed(move |_| {
            if let Some(id) = debounce.borrow_mut().take() {
                id.remove();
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

    let lin_sync = Rc::new(Cell::new(false));
    let lin_min_spin = adw::SpinRow::with_range(0.0, 95.0, 2.0);
    lin_min_spin.set_title("Linear Stroker Min Position (%)");
    lin_min_spin.set_value(cfg.borrow().linear_min * 100.0);

    let lin_max_spin = adw::SpinRow::with_range(5.0, 100.0, 2.0);
    lin_max_spin.set_title("Linear Stroker Max Position (%)");
    lin_max_spin.set_value(cfg.borrow().linear_max * 100.0);

    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let sync = lin_sync.clone();
        lin_min_spin.connect_value_notify(move |s| {
            if sync.get() {
                return;
            }
            let max = cfg.borrow().linear_max;
            let clamped = (s.value() / 100.0).clamp(0.0, (max - 0.05).max(0.0));
            cfg.borrow_mut().linear_min = clamped;
            if (clamped * 100.0 - s.value()).abs() > 0.05 {
                sync.set(true);
                s.set_value((clamped * 100.0).round());
                sync.set(false);
            }
            emit_cfg();
        });
    }
    intiface_group.add(&lin_min_spin);

    {
        let cfg = cfg.clone();
        let emit_cfg = emit_cfg.clone();
        let sync = lin_sync.clone();
        lin_max_spin.connect_value_notify(move |s| {
            if sync.get() {
                return;
            }
            let min = cfg.borrow().linear_min;
            let clamped = (s.value() / 100.0).clamp((min + 0.05).min(1.0), 1.0);
            cfg.borrow_mut().linear_max = clamped;
            if (clamped * 100.0 - s.value()).abs() > 0.05 {
                sync.set(true);
                s.set_value((clamped * 100.0).round());
                sync.set(false);
            }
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
    let custom_dir_idx = startup_modes
        .iter()
        .position(|m| *m == StartupDirMode::CustomFolder)
        .unwrap_or(1) as u32;
    let custom_dir_row = make_folder_picker_row(
        "Custom Startup Folder",
        &init_custom,
        parent,
        {
            let cfg = cfg.clone();
            let emit_cfg = emit_cfg.clone();
            let combo = startup_combo.clone();
            move |chosen| {
                cfg.borrow_mut().startup_custom_dir = Some(chosen);
                cfg.borrow_mut().startup_dir_mode = StartupDirMode::CustomFolder;
                if combo.selected() != custom_dir_idx {
                    combo.set_selected(custom_dir_idx);
                }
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
    let choose_btn = crate::ui::theme::icon_label_button("folder-open-symbolic", "Browse…");
    choose_btn.set_valign(gtk4::Align::Center);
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
    mark_custom_preset: Rc<dyn Fn()>,
) {
    let escaped_title = glib::markup_escape_text(action_title);
    let alert = adw::AlertDialog::builder()
        .heading(format!("Rebind \"{escaped_title}\""))
        .body("Press any key combination now, or click Cancel.")
        .build();
    alert.add_responses(&[("cancel", "Cancel")]);
    alert.set_close_response("cancel");

    let key_ctrl = gtk4::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let alert_weak = alert.downgrade();
    let action_key = action_id.to_string();
    key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
        if let Some(spec) = format_captured_gdk_shortcut(keyval, state) {
            cfg.borrow_mut().keybindings.insert(action_key.clone(), spec);
            mark_custom_preset();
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

/// Applies Preferences-managed fields from `edited` onto `target`, preserving concurrent runtime
/// state such as playback resume positions, volume, window geometry, and per-device calibrations.
pub fn apply_preferences_fields(target: &mut AppConfig, edited: &AppConfig) {
    target.theme_preset = edited.theme_preset;
    target.ui_scale = edited.ui_scale;
    target.show_hidden_files = edited.show_hidden_files;
    target.mpv_quality = edited.mpv_quality;
    target.aspect_ratio = edited.aspect_ratio;
    target.repeat_mode = edited.repeat_mode;
    target.remember_playback_position = edited.remember_playback_position;
    target.auto_next_on_eof = edited.auto_next_on_eof;
    target.osd_auto_hide_secs = edited.osd_auto_hide_secs;
    target.seek_step_secs = edited.seek_step_secs;
    target.fast_seek = edited.fast_seek;
    target.keymap_preset = edited.keymap_preset;
    target.keybindings = edited.keybindings.clone();
    target.intiface_url = edited.intiface_url.clone();
    target.global_offset_ms = edited.global_offset_ms;
    target.linear_min = edited.linear_min;
    target.linear_max = edited.linear_max;
    target.auto_ai_funscript = edited.auto_ai_funscript;
    target.default_ai_preset = edited.default_ai_preset;
    target.ai_infer_style = edited.ai_infer_style;
    target.ai_dsp_only = edited.ai_dsp_only;
    target.ai_no_bounce = edited.ai_no_bounce;
    target.ai_generator_dir = edited.ai_generator_dir.clone();
    target.ai_scripts_dir = edited.ai_scripts_dir.clone();
    target.startup_dir_mode = edited.startup_dir_mode;
    target.startup_custom_dir = edited.startup_custom_dir.clone();
}

fn build_action_conflict_summaries(eff: &HashMap<String, String>) -> HashMap<&'static str, String> {
    let dupes = find_duplicate_combos(eff);
    fn label_for(id: &str) -> &str {
        KEYBINDING_ACTIONS
            .iter()
            .find(|&&(k, _)| k == id)
            .map(|&(_, label)| label)
            .unwrap_or(id)
    }
    let mut per_action: HashMap<&'static str, Vec<String>> = HashMap::new();
    for actions in dupes.values() {
        for &(action_id, _) in KEYBINDING_ACTIONS {
            if actions.iter().any(|a| a == action_id) {
                let others: Vec<&str> = actions
                    .iter()
                    .filter(|a| a.as_str() != action_id)
                    .map(|a| label_for(a))
                    .collect();
                if !others.is_empty() {
                    let list = per_action.entry(action_id).or_default();
                    for other in others {
                        let s = other.to_string();
                        if !list.contains(&s) {
                            list.push(s);
                        }
                    }
                }
            }
        }
    }
    per_action
        .into_iter()
        .map(|(k, v)| (k, format!("Conflicts with: {}", v.join(", "))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_preferences_fields_preserves_runtime_state() {
        let mut live = AppConfig {
            volume: 42.0,
            shuffle_mode: true,
            recent_files: vec![PathBuf::from("/tmp/videos/a.mp4")],
            current_dir: Some(PathBuf::from("/tmp/videos")),
            ..AppConfig::default()
        };

        let edited = AppConfig {
            theme_preset: ThemePreset::OledBlack,
            ui_scale: 1.25,
            keymap_preset: KeymapPreset::Custom,
            volume: 99.0,
            shuffle_mode: false,
            current_dir: Some(PathBuf::from("/other")),
            ..AppConfig::default()
        };

        apply_preferences_fields(&mut live, &edited);

        assert_eq!(live.theme_preset, ThemePreset::OledBlack);
        assert_eq!(live.ui_scale, 1.25);
        assert_eq!(live.keymap_preset, KeymapPreset::Custom);
        // Runtime state must not be clobbered by stale preferences snapshot
        assert_eq!(live.volume, 42.0);
        assert!(live.shuffle_mode);
        assert_eq!(live.recent_files, vec![PathBuf::from("/tmp/videos/a.mp4")]);
        assert_eq!(live.current_dir, Some(PathBuf::from("/tmp/videos")));
    }

    #[test]
    fn test_build_action_conflict_summaries_detects_duplicates() {
        let mut eff = AppConfig::default().effective_keybindings();
        let play_spec = eff.get("PlayPause").cloned().unwrap();
        eff.insert("SeekForward".to_string(), play_spec);
        let conflicts = build_action_conflict_summaries(&eff);
        assert!(conflicts.contains_key("PlayPause"));
        assert!(conflicts.contains_key("SeekForward"));
    }
}
