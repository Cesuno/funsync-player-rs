use gtk4::gdk::{self, ModifierType};
use std::collections::HashMap;

/// Toolkit-agnostic key identity used for user-configurable shortcut matching and unit tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Space,
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Normalized lowercase ASCII character (letters `'a'..='z'`, digits, punctuation).
    Char(char),
}

/// Active hotkey modifiers (CapsLock/NumLock are ignored when matching).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl Modifiers {
    pub fn from_gdk(state: ModifierType) -> Self {
        let alt = state.contains(ModifierType::ALT_MASK);
        let super_key = state.contains(ModifierType::SUPER_MASK)
            || state.contains(ModifierType::HYPER_MASK)
            || (state.contains(ModifierType::META_MASK) && !alt);
        Self {
            ctrl: state.contains(ModifierType::CONTROL_MASK),
            shift: state.contains(ModifierType::SHIFT_MASK),
            alt,
            super_key,
        }
    }
}

/// Parsed single shortcut chord (e.g. `Ctrl+Shift+L` or `Space`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub key: KeyCode,
    pub modifiers: Modifiers,
}

impl KeyCombo {
    /// Returns true if a GDK key press event (`keyval`, `state`) matches this configured binding.
    pub fn matches_gdk(&self, keyval: gdk::Key, state: ModifierType) -> bool {
        let Some(pressed) = gdk_key_to_keycode(keyval) else {
            return false;
        };
        if pressed != self.key {
            return false;
        }
        let mods = Modifiers::from_gdk(state);
        if mods.ctrl != self.modifiers.ctrl
            || mods.alt != self.modifiers.alt
            || mods.super_key != self.modifiers.super_key
        {
            return false;
        }
        if self.modifiers.shift {
            mods.shift
        } else {
            // Shifted punctuation symbols (e.g. `?`, `+`, `_`) already encode Shift in their glyph.
            !mods.shift || is_implicitly_shifted_symbol(self.key)
        }
    }

    /// Returns true if releasing `keyval` should end an active hold of `self`
    /// (either the primary key was released regardless of modifier state, or a required modifier was released).
    pub fn is_released_by(&self, keyval: gdk::Key) -> bool {
        if let Some(kc) = gdk_key_to_keycode(keyval) {
            if kc == self.key {
                return true;
            }
        }
        (self.modifiers.ctrl
            && matches!(keyval, gdk::Key::Control_L | gdk::Key::Control_R))
            || (self.modifiers.shift
                && matches!(keyval, gdk::Key::Shift_L | gdk::Key::Shift_R))
            || (self.modifiers.alt
                && matches!(
                    keyval,
                    gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Meta_L | gdk::Key::Meta_R
                ))
            || (self.modifiers.super_key
                && matches!(keyval, gdk::Key::Super_L | gdk::Key::Super_R))
    }

    /// Formats this combo into the canonical human-readable / config string (e.g. `Ctrl+Shift+L`).
    pub fn to_config_string(self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.super_key {
            parts.push("Super".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        let key_str = match self.key {
            KeyCode::Space => "Space".to_string(),
            KeyCode::Escape => "Escape".to_string(),
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Tab => "Tab".to_string(),
            KeyCode::Backspace => "Backspace".to_string(),
            KeyCode::Delete => "Delete".to_string(),
            KeyCode::ArrowLeft => "Left".to_string(),
            KeyCode::ArrowRight => "Right".to_string(),
            KeyCode::ArrowUp => "Up".to_string(),
            KeyCode::ArrowDown => "Down".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::PageUp => "PageUp".to_string(),
            KeyCode::PageDown => "PageDown".to_string(),
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Char(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
            KeyCode::Char(c) => c.to_string(),
        };
        parts.push(key_str);
        parts.join("+")
    }
}

fn is_implicitly_shifted_symbol(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::Char('?' | '!' | '@' | '#' | '$' | '%' | '^' | '&' | '*' | '(' | ')' | '_' | '+' | '{' | '}' | '|' | ':' | '"' | '<' | '>' | '~')
    )
}

/// Maps a GDK `Key` value to a normalized `KeyCode`.
pub fn gdk_key_to_keycode(keyval: gdk::Key) -> Option<KeyCode> {
    if keyval == gdk::Key::space || keyval == gdk::Key::KP_Space {
        return Some(KeyCode::Space);
    }
    if keyval == gdk::Key::Escape {
        return Some(KeyCode::Escape);
    }
    if keyval == gdk::Key::Return || keyval == gdk::Key::KP_Enter {
        return Some(KeyCode::Enter);
    }
    if keyval == gdk::Key::Tab || keyval == gdk::Key::ISO_Left_Tab || keyval == gdk::Key::KP_Tab {
        return Some(KeyCode::Tab);
    }
    if keyval == gdk::Key::BackSpace {
        return Some(KeyCode::Backspace);
    }
    if keyval == gdk::Key::Delete || keyval == gdk::Key::KP_Delete {
        return Some(KeyCode::Delete);
    }
    if keyval == gdk::Key::Left || keyval == gdk::Key::KP_Left {
        return Some(KeyCode::ArrowLeft);
    }
    if keyval == gdk::Key::Right || keyval == gdk::Key::KP_Right {
        return Some(KeyCode::ArrowRight);
    }
    if keyval == gdk::Key::Up || keyval == gdk::Key::KP_Up {
        return Some(KeyCode::ArrowUp);
    }
    if keyval == gdk::Key::Down || keyval == gdk::Key::KP_Down {
        return Some(KeyCode::ArrowDown);
    }
    if keyval == gdk::Key::Home || keyval == gdk::Key::KP_Home {
        return Some(KeyCode::Home);
    }
    if keyval == gdk::Key::End || keyval == gdk::Key::KP_End {
        return Some(KeyCode::End);
    }
    if keyval == gdk::Key::Page_Up || keyval == gdk::Key::KP_Page_Up {
        return Some(KeyCode::PageUp);
    }
    if keyval == gdk::Key::Page_Down || keyval == gdk::Key::KP_Page_Down {
        return Some(KeyCode::PageDown);
    }

    let fn_keys = [
        (gdk::Key::F1, 1),
        (gdk::Key::F2, 2),
        (gdk::Key::F3, 3),
        (gdk::Key::F4, 4),
        (gdk::Key::F5, 5),
        (gdk::Key::F6, 6),
        (gdk::Key::F7, 7),
        (gdk::Key::F8, 8),
        (gdk::Key::F9, 9),
        (gdk::Key::F10, 10),
        (gdk::Key::F11, 11),
        (gdk::Key::F12, 12),
    ];
    for (fk, num) in fn_keys {
        if keyval == fk {
            return Some(KeyCode::F(num));
        }
    }

    if let Some(ch) = keyval.to_lower().to_unicode() {
        if ch.is_ascii() && !ch.is_control() {
            return Some(KeyCode::Char(ch.to_ascii_lowercase()));
        }
    }

    None
}

/// Returns true if `keyval` is a modifier key itself (should be ignored during shortcut capture).
pub fn is_modifier_keyval(keyval: gdk::Key) -> bool {
    matches!(
        keyval,
        gdk::Key::Shift_L
            | gdk::Key::Shift_R
            | gdk::Key::Control_L
            | gdk::Key::Control_R
            | gdk::Key::Alt_L
            | gdk::Key::Alt_R
            | gdk::Key::Meta_L
            | gdk::Key::Meta_R
            | gdk::Key::Super_L
            | gdk::Key::Super_R
            | gdk::Key::Caps_Lock
            | gdk::Key::Num_Lock
            | gdk::Key::ISO_Level3_Shift
    )
}

/// Formats a captured GDK key press into a portable shortcut string (e.g. `Ctrl+Shift+P`),
/// or `None` if only a modifier was pressed or the key isn't supported.
pub fn format_captured_gdk_shortcut(keyval: gdk::Key, state: ModifierType) -> Option<String> {
    if is_modifier_keyval(keyval) {
        return None;
    }
    let key = gdk_key_to_keycode(keyval)?;
    let mut modifiers = Modifiers::from_gdk(state);
    // Do not force `Shift+` prefix for punctuation symbols like `?` or `+` that require Shift to type.
    if modifiers.shift && is_implicitly_shifted_symbol(key) {
        modifiers.shift = false;
    }
    Some(KeyCombo { key, modifiers }.to_config_string())
}

fn parse_single_key_token(token: &str) -> Option<KeyCode> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "space" => Some(KeyCode::Space),
        "esc" | "escape" => Some(KeyCode::Escape),
        "enter" | "return" => Some(KeyCode::Enter),
        "tab" => Some(KeyCode::Tab),
        "backspace" | "back" => Some(KeyCode::Backspace),
        "delete" | "del" => Some(KeyCode::Delete),
        "left" | "arrowleft" => Some(KeyCode::ArrowLeft),
        "right" | "arrowright" => Some(KeyCode::ArrowRight),
        "up" | "arrowup" => Some(KeyCode::ArrowUp),
        "down" | "arrowdown" => Some(KeyCode::ArrowDown),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pageup" | "page_up" => Some(KeyCode::PageUp),
        "pagedown" | "page_down" => Some(KeyCode::PageDown),
        "comma" => Some(KeyCode::Char(',')),
        "period" => Some(KeyCode::Char('.')),
        "plus" => Some(KeyCode::Char('+')),
        "minus" => Some(KeyCode::Char('-')),
        "equal" | "equals" => Some(KeyCode::Char('=')),
        "slash" => Some(KeyCode::Char('/')),
        "backslash" => Some(KeyCode::Char('\\')),
        "lbracket" | "openbracket" | "bracketleft" => Some(KeyCode::Char('[')),
        "rbracket" | "closebracket" | "bracketright" => Some(KeyCode::Char(']')),
        "question" => Some(KeyCode::Char('?')),
        "f1" => Some(KeyCode::F(1)),
        "f2" => Some(KeyCode::F(2)),
        "f3" => Some(KeyCode::F(3)),
        "f4" => Some(KeyCode::F(4)),
        "f5" => Some(KeyCode::F(5)),
        "f6" => Some(KeyCode::F(6)),
        "f7" => Some(KeyCode::F(7)),
        "f8" => Some(KeyCode::F(8)),
        "f9" => Some(KeyCode::F(9)),
        "f10" => Some(KeyCode::F(10)),
        "f11" => Some(KeyCode::F(11)),
        "f12" => Some(KeyCode::F(12)),
        _ => {
            let mut chars = trimmed.chars();
            let ch = chars.next()?;
            if chars.next().is_none() && ch.is_ascii() && !ch.is_control() {
                Some(KeyCode::Char(ch.to_ascii_lowercase()))
            } else {
                None
            }
        }
    }
}

/// Parses a keybinding specification like `"Shift+Escape / X"` or `"Ctrl+O"` into `KeyCombo` alternatives.
pub fn parse_keybinding_spec(spec: &str) -> Vec<KeyCombo> {
    let mut combos = Vec::new();
    for alt in spec.split(" / ") {
        let chord = alt.trim();
        if chord.is_empty() {
            continue;
        }

        // Preserve trailing `+` when `+` itself is bound (e.g. `"+"` or `"Ctrl++"`).
        let (raw_mods, key_token) = if chord == "+" {
            ("", "+")
        } else if let Some(prefix) = chord.strip_suffix("++") {
            (prefix, "+")
        } else if let Some((mods_part, key_part)) = chord.rsplit_once('+') {
            (mods_part, key_part)
        } else {
            ("", chord)
        };

        let Some(key) = parse_single_key_token(key_token) else {
            continue;
        };

        let mut modifiers = Modifiers::default();
        if !raw_mods.is_empty() {
            for m in raw_mods.split('+') {
                match m.trim().to_ascii_lowercase().as_str() {
                    "ctrl" | "control" | "primary" => modifiers.ctrl = true,
                    "shift" => modifiers.shift = true,
                    "alt" | "meta" => modifiers.alt = true,
                    "super" | "win" | "cmd" | "mod4" => modifiers.super_key = true,
                    _ => {}
                }
            }
        }

        combos.push(KeyCombo { key, modifiers });
    }
    combos
}

/// Pre-parsed shortcut table so key press handlers perform allocation-free lookup.
#[derive(Debug, Clone, Default)]
pub struct CompiledKeybindings {
    bindings: HashMap<String, Vec<KeyCombo>>,
}

impl CompiledKeybindings {
    pub fn compile(raw: &HashMap<String, String>) -> Self {
        let bindings = raw
            .iter()
            .filter_map(|(action, spec)| {
                let combos = parse_keybinding_spec(spec);
                if combos.is_empty() {
                    None
                } else {
                    Some((action.clone(), combos))
                }
            })
            .collect();
        Self { bindings }
    }

    pub fn matches_action(
        &self,
        action: &str,
        keyval: gdk::Key,
        state: ModifierType,
    ) -> bool {
        self.matching_combo(action, keyval, state).is_some()
    }

    /// Returns the matching [`KeyCombo`] if `action` matches the given GDK key press.
    pub fn matching_combo(
        &self,
        action: &str,
        keyval: gdk::Key,
        state: ModifierType,
    ) -> Option<KeyCombo> {
        let combos = self.bindings.get(action)?;
        combos
            .iter()
            .copied()
            .find(|combo| combo.matches_gdk(keyval, state))
    }

    pub fn display_for(&self, action: &str) -> String {
        self.bindings
            .get(action)
            .and_then(|combos| combos.first())
            .map(|c| c.to_config_string())
            .unwrap_or_default()
    }
}

/// Detects duplicate `KeyCombo` assignments across distinct actions (excluding intentionally unbound specs).
pub fn find_duplicate_combos(bindings: &HashMap<String, String>) -> HashMap<KeyCombo, Vec<String>> {
    let mut by_combo: HashMap<KeyCombo, Vec<String>> = HashMap::new();
    for (action, spec) in bindings {
        for combo in parse_keybinding_spec(spec) {
            let entry = by_combo.entry(combo).or_default();
            if !entry.contains(action) {
                entry.push(action.clone());
            }
        }
    }
    by_combo.retain(|_, actions| actions.len() > 1);
    by_combo
}

/// Checks whether a GDK key event matches the configured binding for `action` in `bindings`.
#[allow(dead_code)]
pub fn matches_action(
    bindings: &HashMap<String, String>,
    action: &str,
    keyval: gdk::Key,
    state: ModifierType,
) -> bool {
    let Some(spec) = bindings.get(action) else {
        return false;
    };
    parse_keybinding_spec(spec)
        .into_iter()
        .any(|combo| combo.matches_gdk(keyval, state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_keybindings;

    #[test]
    fn test_parse_all_default_keybindings() {
        let defaults = default_keybindings();
        for (action, spec) in &defaults {
            let parsed = parse_keybinding_spec(spec);
            assert!(
                !parsed.is_empty(),
                "Default keybinding for {action} ({spec:?}) failed to parse"
            );
        }
    }

    #[test]
    fn test_parse_multi_alternative_binding() {
        let parsed = parse_keybinding_spec("Shift+Escape / X");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].key, KeyCode::Escape);
        assert!(parsed[0].modifiers.shift);
        assert!(!parsed[0].modifiers.ctrl);

        assert_eq!(parsed[1].key, KeyCode::Char('x'));
        assert!(!parsed[1].modifiers.shift);
    }

    #[test]
    fn test_parse_plus_and_punctuation_keys() {
        let plus = parse_keybinding_spec("Ctrl++");
        assert_eq!(plus.len(), 1);
        assert!(plus[0].modifiers.ctrl);
        assert_eq!(plus[0].key, KeyCode::Char('+'));

        let bracket = parse_keybinding_spec("[");
        assert_eq!(bracket[0].key, KeyCode::Char('['));

        let backslash = parse_keybinding_spec("\\");
        assert_eq!(backslash[0].key, KeyCode::Char('\\'));
    }

    #[test]
    fn test_matches_gdk_events() {
        let defaults = default_keybindings();
        assert!(matches_action(
            &defaults,
            "PlayPause",
            gdk::Key::space,
            ModifierType::empty()
        ));
        assert!(matches_action(
            &defaults,
            "Fullscreen",
            gdk::Key::f,
            ModifierType::empty()
        ));
        // Shift+F must not match plain "F".
        assert!(!matches_action(
            &defaults,
            "Fullscreen",
            gdk::Key::F,
            ModifierType::SHIFT_MASK
        ));
        assert!(matches_action(
            &defaults,
            "OpenFile",
            gdk::Key::o,
            ModifierType::CONTROL_MASK
        ));
        assert!(matches_action(
            &defaults,
            "PanicStop",
            gdk::Key::Escape,
            ModifierType::SHIFT_MASK
        ));
        assert!(matches_action(
            &defaults,
            "PanicStop",
            gdk::Key::x,
            ModifierType::empty()
        ));
    }

    #[test]
    fn test_format_captured_shortcut() {
        assert_eq!(format_captured_gdk_shortcut(gdk::Key::Shift_L, ModifierType::SHIFT_MASK), None);
        assert_eq!(
            format_captured_gdk_shortcut(gdk::Key::l, ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK),
            Some("Ctrl+Shift+L".to_string())
        );
        assert_eq!(
            format_captured_gdk_shortcut(gdk::Key::question, ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK),
            Some("Ctrl+?".to_string())
        );
    }

    #[test]
    fn test_super_key_isolation_and_compiled_keybindings() {
        let mut raw = HashMap::new();
        raw.insert("Fullscreen".to_string(), "F".to_string());
        raw.insert("SuperAction".to_string(), "Super+F".to_string());
        raw.insert("DupA".to_string(), "Ctrl+K".to_string());
        raw.insert("DupB".to_string(), "Ctrl+K".to_string());

        let compiled = CompiledKeybindings::compile(&raw);
        // Super+F must NOT match plain Fullscreen ("F"), only SuperAction
        assert!(!compiled.matches_action("Fullscreen", gdk::Key::f, ModifierType::SUPER_MASK));
        assert!(compiled.matches_action("SuperAction", gdk::Key::f, ModifierType::SUPER_MASK));
        assert!(compiled.matches_action("Fullscreen", gdk::Key::f, ModifierType::empty()));

        let dups = find_duplicate_combos(&raw);
        assert_eq!(dups.len(), 1);
    }

    #[test]
    fn test_hold_release_matching() {
        let defaults = default_keybindings();
        let compiled = CompiledKeybindings::compile(&defaults);
        let z_combo = compiled
            .matching_combo("MuteHaptics", gdk::Key::z, ModifierType::empty())
            .expect("Z should match MuteHaptics by default");
        // Releasing Z even if Shift was pressed mid-hold must release the hold.
        assert!(z_combo.is_released_by(gdk::Key::Z));
        assert!(z_combo.is_released_by(gdk::Key::z));
        assert!(!z_combo.is_released_by(gdk::Key::Shift_L));

        let mut custom = HashMap::new();
        custom.insert("MuteHaptics".to_string(), "Ctrl+Z".to_string());
        let compiled_ctrl = CompiledKeybindings::compile(&custom);
        let ctrl_z = compiled_ctrl
            .matching_combo("MuteHaptics", gdk::Key::z, ModifierType::CONTROL_MASK)
            .expect("Ctrl+Z should match");
        assert!(ctrl_z.is_released_by(gdk::Key::z));
        assert!(ctrl_z.is_released_by(gdk::Key::Control_L));
        assert!(!ctrl_z.is_released_by(gdk::Key::x));
    }
}
