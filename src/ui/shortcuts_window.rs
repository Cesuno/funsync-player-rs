use crate::config::{AppConfig, KEYBINDING_ACTIONS};
use gtk4::prelude::*;

/// Converts a portable FunSync keybinding string (e.g. `Shift+Escape / X`, `[`, `Ctrl+O`)
/// into a GTK4 accelerator string accepted by `GtkShortcutsShortcut::accelerator`.
pub fn config_spec_to_gtk_accel(spec: &str) -> String {
    let mut parts_out = Vec::new();
    for chord in spec.split(" / ") {
        let c = chord.trim();
        if c.is_empty() {
            continue;
        }
        let (mods_raw, key_raw) = if c == "+" {
            ("", "+")
        } else if let Some(prefix) = c.strip_suffix("++") {
            (prefix, "+")
        } else if let Some((m, k)) = c.rsplit_once('+') {
            (m, k)
        } else {
            ("", c)
        };

        let mut mod_prefix = String::new();
        for m in mods_raw.split('+') {
            match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "primary" => mod_prefix.push_str("<Control>"),
                "shift" => mod_prefix.push_str("<Shift>"),
                "alt" | "meta" => mod_prefix.push_str("<Alt>"),
                "super" | "win" => mod_prefix.push_str("<Super>"),
                _ => {}
            }
        }

        let gtk_key = match key_raw.trim() {
            "Space" | "space" | " " => "space",
            "[" => "bracketleft",
            "]" => "bracketright",
            "\\" => "backslash",
            "," => "comma",
            "." => "period",
            "/" => "slash",
            "+" => "plus",
            "-" => "minus",
            "=" => "equal",
            "?" => "question",
            ";" => "semicolon",
            ":" => "colon",
            "'" => "apostrophe",
            "\"" => "quotedbl",
            "*" => "asterisk",
            "!" => "exclam",
            "@" => "at",
            "#" => "numbersign",
            "$" => "dollar",
            "%" => "percent",
            "^" => "asciicircum",
            "&" => "ampersand",
            "(" => "parenleft",
            ")" => "parenright",
            "_" => "underscore",
            "<" => "less",
            ">" => "greater",
            "~" => "asciitilde",
            "`" => "grave",
            "Esc" | "esc" => "Escape",
            "Enter" | "enter" => "Return",
            "Backspace" | "backspace" => "BackSpace",
            "PageUp" | "pageup" | "Page_Up" => "Page_Up",
            "PageDown" | "pagedown" | "Page_Down" => "Page_Down",
            "Up" | "up" => "Up",
            "Down" | "down" => "Down",
            "Left" | "left" => "Left",
            "Right" | "right" => "Right",
            "Home" | "home" => "Home",
            "End" | "end" => "End",
            "Tab" | "tab" => "Tab",
            "Delete" | "delete" | "Del" | "del" => "Delete",
            other if other.len() == 1 => {
                // Keep ASCII letters lowercase for clean GTK keycap rendering
                let ch = other.chars().next().unwrap_or('a');
                if ch.is_ascii_alphabetic() {
                    let s: String = ch.to_ascii_lowercase().to_string();
                    parts_out.push(format!("{mod_prefix}{s}"));
                    continue;
                }
                other
            }
            other => other,
        };
        parts_out.push(format!("{mod_prefix}{gtk_key}"));
    }
    parts_out.join(" ")
}

/// Presents a native `GtkShortcutsWindow` (`Ctrl+?`) reflecting all active user keybindings.
pub fn present_shortcuts_window(parent: &gtk4::Window, cfg: &AppConfig) {
    let eff = cfg.effective_keybindings();

    let win = gtk4::ShortcutsWindow::builder()
        .transient_for(parent)
        .modal(true)
        .build();

    let section = gtk4::ShortcutsSection::builder()
        .section_name("shortcuts")
        .title("FunSync Shortcuts")
        .visible(true)
        .build();

    let playback_grp = gtk4::ShortcutsGroup::builder()
        .title("Playback & Navigation")
        .visible(true)
        .build();
    let haptic_grp = gtk4::ShortcutsGroup::builder()
        .title("Haptics & Sync")
        .visible(true)
        .build();
    let app_grp = gtk4::ShortcutsGroup::builder()
        .title("Application")
        .visible(true)
        .build();

    let add_entry = |grp: &gtk4::ShortcutsGroup, title: &str, spec: &str| {
        let accel = config_spec_to_gtk_accel(spec);
        let sc = gtk4::ShortcutsShortcut::builder()
            .title(title)
            .accelerator(&accel)
            .visible(true)
            .build();
        grp.add_shortcut(&sc);
    };

    for &(action_id, label) in KEYBINDING_ACTIONS {
        let Some(spec) = eff.get(action_id).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        match action_id {
            "PanicStop" | "MuteHaptics" | "ToggleOrgasm" | "SyncOffsetMinus" | "SyncOffsetPlus" => {
                add_entry(&haptic_grp, label, spec)
            }
            "OpenFile" | "EditPath" | "ToggleQueue" => add_entry(&app_grp, label, spec),
            _ => add_entry(&playback_grp, label, spec),
        }
    }

    // Built-in application shortcuts
    add_entry(&app_grp, "Open Command Palette", "Ctrl+K");
    add_entry(&app_grp, "Search Library", "Ctrl+F");
    add_entry(&app_grp, "Navigate Back", "Alt+Left");
    add_entry(&app_grp, "Navigate Forward", "Alt+Right");
    add_entry(&app_grp, "Parent Folder", "Alt+Up");
    add_entry(&app_grp, "Open Preferences", "Ctrl+comma");
    add_entry(&app_grp, "Show Keyboard Shortcuts", "Ctrl+question");
    add_entry(&app_grp, "Toggle Diagnostics Console", "F12");
    add_entry(&app_grp, "Return to Library / Exit Fullscreen", "Escape");

    section.add_group(&playback_grp);
    section.add_group(&haptic_grp);
    section.add_group(&app_grp);
    win.add_section(&section);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_spec_to_gtk_accel() {
        assert_eq!(config_spec_to_gtk_accel("Ctrl+O"), "<Control>o");
        assert_eq!(config_spec_to_gtk_accel("Shift+Escape / X"), "<Shift>Escape x");
        assert_eq!(config_spec_to_gtk_accel("["), "bracketleft");
        assert_eq!(config_spec_to_gtk_accel("\\"), "backslash");
        assert_eq!(config_spec_to_gtk_accel("Space"), "space");
        assert_eq!(config_spec_to_gtk_accel("Backspace"), "BackSpace");
        assert_eq!(config_spec_to_gtk_accel("Alt+Left"), "<Alt>Left");
        assert_eq!(config_spec_to_gtk_accel("Super+PageUp"), "<Super>Page_Up");
        assert_eq!(config_spec_to_gtk_accel("Shift+^"), "<Shift>asciicircum");
        assert_eq!(config_spec_to_gtk_accel("Delete / ;"), "Delete semicolon");
    }
}
