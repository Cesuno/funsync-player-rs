use crate::ai_generator::AiStylePreset;
use crate::vibration_mapper::{MotorConfig, VibrationMode};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub const MIN_UI_SCALE: f32 = 0.80;
pub const MAX_UI_SCALE: f32 = 3.00;
pub const RESUME_MIN_POSITION_SECS: f64 = 2.0;
pub const MAX_RESUME_HISTORY_ENTRIES: usize = 500;
pub const MAX_SELECTED_SCRIPTS_ENTRIES: usize = 500;
pub const MAX_RECENT_FILES: usize = 20;

static CONFIG_SAVE_LOCK: Mutex<()> = Mutex::new(());

pub fn clamp_ui_scale(scale: f32) -> f32 {
    scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Grid,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortOption {
    #[default]
    NameAsc,
    NameDesc,
    DateNewest,
    DateOldest,
    DurationLongest,
    DurationShortest,
    SizeLargest,
}

impl SortOption {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::NameAsc => "Name (A - Z)",
            Self::NameDesc => "Name (Z - A)",
            Self::DateNewest => "Date Added (Newest)",
            Self::DateOldest => "Date Added (Oldest)",
            Self::DurationLongest => "Duration (Longest)",
            Self::DurationShortest => "Duration (Shortest)",
            Self::SizeLargest => "Size (Largest)",
        }
    }

    pub const ALL: [SortOption; 7] = [
        Self::NameAsc,
        Self::NameDesc,
        Self::DateNewest,
        Self::DateOldest,
        Self::DurationLongest,
        Self::DurationShortest,
        Self::SizeLargest,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AspectRatioMode {
    #[default]
    Auto,
    Ratio16x9,
    Ratio4x3,
    Ratio21x9,
    FillCrop,
}

impl AspectRatioMode {
    #[allow(dead_code)]
    pub const ALL: [AspectRatioMode; 5] = [
        Self::Auto,
        Self::Ratio16x9,
        Self::Ratio4x3,
        Self::Ratio21x9,
        Self::FillCrop,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Auto => "Auto Aspect",
            Self::Ratio16x9 => "16:9 Wide",
            Self::Ratio4x3 => "4:3 Standard",
            Self::Ratio21x9 => "21:9 Ultrawide",
            Self::FillCrop => "Fill / Crop",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::Auto => Self::Ratio16x9,
            Self::Ratio16x9 => Self::Ratio4x3,
            Self::Ratio4x3 => Self::Ratio21x9,
            Self::Ratio21x9 => Self::FillCrop,
            Self::FillCrop => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaybackResumeEntry {
    pub path: PathBuf,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub last_played_timestamp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum KeymapPreset {
    #[default]
    Default,
    Mpv,
    Vlc,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StartupDirMode {
    #[default]
    LastVisited,
    CustomFolder,
}

impl StartupDirMode {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::LastVisited => "Remember last visited folder",
            Self::CustomFolder => "Always open custom startup folder",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MonitoredCollection {
    pub name: String,
    #[serde(default)]
    pub folders: Vec<PathBuf>,
    #[serde(default = "default_true")]
    pub include_subfolders: bool,
}

impl MonitoredCollection {
    pub fn new(name: String) -> Self {
        Self {
            name,
            folders: Vec::new(),
            include_subfolders: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MpvQualityPreset {
    Performance,
    #[default]
    Balanced,
    HighQuality,
}

impl MpvQualityPreset {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Performance => "Performance (Low GPU / Fast)",
            Self::Balanced => "Balanced (Default)",
            Self::HighQuality => "High Quality (EWA Lanczos + Deband)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PlaybackRepeatMode {
    Off,
    #[default]
    RepeatAll,
    RepeatOne,
}

impl PlaybackRepeatMode {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Off => "Repeat: Off",
            Self::RepeatAll => "Repeat: Playlist",
            Self::RepeatOne => "Repeat: One",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Off => "Once",
            Self::RepeatAll => "All",
            Self::RepeatOne => "1",
        }
    }

    pub fn cycle(&self) -> Self {
        match self {
            Self::Off => Self::RepeatAll,
            Self::RepeatAll => Self::RepeatOne,
            Self::RepeatOne => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AiInferStyle {
    #[default]
    Music,
    Clench,
    CockHero,
}

impl AiInferStyle {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Music => "Music (Full Beat Sync)",
            Self::Clench => "Clench (Hold & Pulse)",
            Self::CockHero => "Cock Hero (Transient Ticks)",
        }
    }

    pub fn cli_arg(&self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Clench => "clench",
            Self::CockHero => "cock_hero",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub intiface_url: String,
    #[serde(default)]
    pub current_dir: Option<PathBuf>,
    #[serde(default = "default_pinned_folders")]
    pub pinned_folders: Vec<PathBuf>,
    #[serde(default)]
    pub watched_folders: Vec<PathBuf>,
    #[serde(default)]
    pub monitored_collections: Vec<MonitoredCollection>,
    pub edge_m1: MotorConfig, // Edge 2 Tip / Head
    pub edge_m2: MotorConfig, // Edge 2 Base / Arm
    pub gush_m1: MotorConfig, // Gush 2 Motor
    pub global_offset_ms: i64,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub sort_by: SortOption,
    #[serde(default)]
    pub favorites: HashSet<PathBuf>,
    #[serde(default)]
    pub playlists: HashMap<String, Vec<PathBuf>>,
    #[serde(default)]
    pub shuffle_mode: bool,
    #[serde(default = "default_true")]
    pub auto_next_on_eof: bool,
    #[serde(default = "default_ai_generator_dir")]
    pub ai_generator_dir: PathBuf,
    #[serde(default = "default_ai_scripts_dir")]
    pub ai_scripts_dir: PathBuf,
    #[serde(default)]
    pub selected_scripts: HashMap<PathBuf, PathBuf>,
    #[serde(default)]
    pub video_brightness: f64,
    #[serde(default)]
    pub video_contrast: f64,
    #[serde(default)]
    pub video_gamma: f64,
    #[serde(default)]
    pub video_saturation: f64,
    #[serde(default = "default_true")]
    pub video_deband: bool,
    #[serde(default)]
    pub device_offsets_ms: HashMap<String, i64>,
    #[serde(default)]
    pub disabled_devices: HashSet<String>,
    #[serde(default)]
    pub recent_files: Vec<PathBuf>,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default = "default_keybindings")]
    pub keybindings: HashMap<String, String>,
    #[serde(default)]
    pub show_hidden_files: bool,
    #[serde(default)]
    pub aspect_ratio: AspectRatioMode,
    #[serde(default)]
    pub resume_history: HashMap<PathBuf, PlaybackResumeEntry>,
    #[serde(default)]
    pub keymap_preset: KeymapPreset,
    #[serde(default = "default_linear_min")]
    pub linear_min: f64,
    #[serde(default = "default_linear_max")]
    pub linear_max: f64,
    #[serde(default)]
    pub theme_preset: ThemePreset,
    #[serde(default)]
    pub auto_ai_funscript: bool,
    #[serde(default = "default_osd_auto_hide_secs")]
    pub osd_auto_hide_secs: f32,
    #[serde(default = "default_seek_step_secs")]
    pub seek_step_secs: f64,
    #[serde(default)]
    pub fast_seek: bool,
    #[serde(default = "default_true")]
    pub remember_playback_position: bool,
    #[serde(default)]
    pub default_ai_preset: AiStylePreset,
    #[serde(default)]
    pub startup_dir_mode: StartupDirMode,
    #[serde(default)]
    pub startup_custom_dir: Option<PathBuf>,
    #[serde(default)]
    pub mpv_quality: MpvQualityPreset,
    #[serde(default)]
    pub repeat_mode: PlaybackRepeatMode,
    #[serde(default = "default_volume")]
    pub previous_volume: f64,
    #[serde(default)]
    pub ai_infer_style: AiInferStyle,
    #[serde(default = "default_ai_kick_sensitivity")]
    pub ai_kick_sensitivity: f32,
    #[serde(default = "default_ai_kick_boost")]
    pub ai_kick_boost: f32,
    #[serde(default)]
    pub ai_dsp_only: bool,
    #[serde(default)]
    pub ai_no_bounce: bool,
    #[serde(default = "default_ai_window_sec")]
    pub ai_window_sec: f32,
    #[serde(default)]
    pub ai_latency_ms: f32,
    #[serde(skip)]
    pub load_warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePreset {
    #[default]
    MidnightDark,
    OledBlack,
    HighContrast,
}

impl ThemePreset {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::MidnightDark => "Midnight Dark (Default)",
            Self::OledBlack => "OLED Pure Black (#000000)",
            Self::HighContrast => "High Contrast (WCAG AAA)",
        }
    }
}

fn default_linear_min() -> f64 {
    0.0
}

fn default_linear_max() -> f64 {
    1.0
}

fn default_ui_scale() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_volume() -> f64 {
    100.0
}

fn default_osd_auto_hide_secs() -> f32 {
    2.0
}

fn default_seek_step_secs() -> f64 {
    5.0
}

fn default_ai_kick_sensitivity() -> f32 {
    1.0
}

fn default_ai_kick_boost() -> f32 {
    1.35
}

fn default_ai_window_sec() -> f32 {
    15.0
}

pub fn resolve_ai_generator_dir_from(
    env_override: Option<PathBuf>,
    exe_path: Option<&std::path::Path>,
    cwd: Option<&std::path::Path>,
) -> PathBuf {
    if let Some(dir) = env_override.filter(|p| !p.as_os_str().is_empty()) {
        return dir;
    }

    let mut probe_bases = Vec::new();
    if let Some(cwd_path) = cwd {
        probe_bases.push(cwd_path.to_path_buf());
        if let Some(parent) = cwd_path.parent() {
            probe_bases.push(parent.to_path_buf());
        }
    }
    if let Some(exe) = exe_path {
        for anc in exe.ancestors().skip(1).take(4) {
            probe_bases.push(anc.to_path_buf());
        }
    }
    for base in probe_bases {
        let candidate = base.join("audio-funscript-ai");
        if candidate.join("infer.py").exists() {
            return candidate;
        }
    }

    if let Some(proj_dirs) = ProjectDirs::from("com", "funsync", "funsync-player-rs") {
        let data_candidate = proj_dirs.data_dir().join("audio-funscript-ai");
        if data_candidate.join("infer.py").exists() {
            return data_candidate;
        }
    }
    if let Some(user_dirs) = directories::UserDirs::new() {
        let home_candidate = user_dirs
            .home_dir()
            .join(".local/share/funsync-player/audio-funscript-ai");
        if home_candidate.join("infer.py").exists() {
            return home_candidate;
        }
        return home_candidate;
    }
    PathBuf::from("audio-funscript-ai")
}

pub fn default_ai_generator_dir() -> PathBuf {
    let env_dir = std::env::var_os("FUNSYNC_AI_DIR").map(PathBuf::from);
    let exe_dir = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    resolve_ai_generator_dir_from(env_dir, exe_dir.as_deref(), cwd.as_deref())
}

pub fn default_ai_scripts_dir() -> PathBuf {
    if let Some(proj_dirs) = ProjectDirs::from("com", "funsync", "funsync-player-rs") {
        return proj_dirs.data_dir().join("scripts");
    }
    if let Some(user_dirs) = directories::UserDirs::new() {
        return user_dirs.home_dir().join(".local/share/funsync-player/scripts");
    }
    PathBuf::from("scripts")
}

/// Canonical list of user-rebindable shortcut action IDs and human-readable labels.
pub const KEYBINDING_ACTIONS: &[(&str, &str)] = &[
    ("PlayPause", "Play / Pause"),
    ("Fullscreen", "Toggle Fullscreen"),
    ("PanicStop", "Panic Stop All Devices"),
    ("MuteHaptics", "Mute Haptics (Hold)"),
    ("ToggleOrgasm", "Toggle Orgasm Mode (Max Haptics)"),
    ("Mute", "Toggle Mute"),
    ("OpenFile", "Open Media File"),
    ("CycleAspectRatio", "Cycle Aspect Ratio"),
    ("ToggleQueue", "Toggle Playback Queue"),
    ("SeekForward", "Seek Forward"),
    ("SeekBackward", "Seek Backward"),
    ("VolumeUp", "Volume Up"),
    ("VolumeDown", "Volume Down"),
    ("SpeedDown", "Decrease Playback Speed"),
    ("SpeedUp", "Increase Playback Speed"),
    ("SyncOffsetMinus", "Sync Offset -10ms"),
    ("SyncOffsetPlus", "Sync Offset +10ms"),
    ("FrameStepBack", "Previous Frame"),
    ("FrameStepForward", "Next Frame"),
    ("ToggleRepeat", "Cycle Repeat Mode"),
    ("Screenshot", "Capture Screenshot"),
    ("NextTrack", "Next Playlist Item"),
    ("PrevTrack", "Previous Playlist Item"),
    ("EditPath", "Focus Library Path Bar"),
];

impl KeymapPreset {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Default => "Default (Arrows, Space, F)",
            Self::Mpv => "MPV Standard (0/9, [, ])",
            Self::Vlc => "VLC Media Player",
            Self::Custom => "Custom (User Modified)",
        }
    }

    pub fn get_keybindings(&self) -> HashMap<String, String> {
        let mut map = default_keybindings();
        match self {
            Self::Default | Self::Custom => map,
            Self::Mpv => {
                map.insert("VolumeUp".to_string(), "0".to_string());
                map.insert("VolumeDown".to_string(), "9".to_string());
                map.insert("SpeedDown".to_string(), "[".to_string());
                map.insert("SpeedUp".to_string(), "]".to_string());
                map.insert("CycleAspectRatio".to_string(), "A".to_string());
                map.insert("ToggleQueue".to_string(), "Q".to_string());
                map
            }
            Self::Vlc => {
                map.insert("VolumeUp".to_string(), "Ctrl+Up".to_string());
                map.insert("VolumeDown".to_string(), "Ctrl+Down".to_string());
                map.insert("CycleAspectRatio".to_string(), "A".to_string());
                map.insert("ToggleQueue".to_string(), "Q".to_string());
                map
            }
        }
    }
}

pub fn default_keybindings() -> HashMap<String, String> {
    let mut map = HashMap::new();
    map.insert("PlayPause".to_string(), "Space".to_string());
    map.insert("Fullscreen".to_string(), "F".to_string());
    map.insert("PanicStop".to_string(), "Shift+Escape / X".to_string());
    map.insert("MuteHaptics".to_string(), "Z".to_string());
    map.insert("Mute".to_string(), "M".to_string());
    map.insert("OpenFile".to_string(), "Ctrl+O".to_string());
    map.insert("CycleAspectRatio".to_string(), "A".to_string());
    map.insert("ToggleQueue".to_string(), "Q".to_string());
    map.insert("SeekForward".to_string(), "Right".to_string());
    map.insert("SeekBackward".to_string(), "Left".to_string());
    map.insert("VolumeUp".to_string(), "Up".to_string());
    map.insert("VolumeDown".to_string(), "Down".to_string());
    map.insert("SpeedDown".to_string(), "[".to_string());
    map.insert("SpeedUp".to_string(), "]".to_string());
    map.insert("SyncOffsetMinus".to_string(), "-".to_string());
    map.insert("SyncOffsetPlus".to_string(), "=".to_string());
    map.insert("FrameStepBack".to_string(), ",".to_string());
    map.insert("FrameStepForward".to_string(), ".".to_string());
    map.insert("ToggleRepeat".to_string(), "R".to_string());
    map.insert("Screenshot".to_string(), "S".to_string());
    map.insert("NextTrack".to_string(), "N".to_string());
    map.insert("PrevTrack".to_string(), "P".to_string());
    map.insert("EditPath".to_string(), "Ctrl+L".to_string());
    map
}

pub fn default_pinned_folders() -> Vec<PathBuf> {
    let mut pinned = Vec::new();
    if let Some(user_dirs) = directories::UserDirs::new() {
        if let Some(videos) = user_dirs.video_dir() {
            if videos.exists() {
                pinned.push(videos.to_path_buf());
            }
        }
        if let Some(downloads) = user_dirs.download_dir() {
            if downloads.exists() {
                pinned.push(downloads.to_path_buf());
            }
        }
        let home = user_dirs.home_dir().to_path_buf();
        if !pinned.contains(&home) {
            pinned.push(home);
        }
    }
    pinned
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            intiface_url: "ws://127.0.0.1:12345".to_string(),
            current_dir: None,
            pinned_folders: default_pinned_folders(),
            watched_folders: Vec::new(),
            monitored_collections: Vec::new(),
            edge_m1: MotorConfig::new("Edge 2 — Head (Tip)", VibrationMode::Speed),
            edge_m2: MotorConfig::new("Edge 2 — Base (Body)", VibrationMode::Hybrid),
            gush_m1: MotorConfig::new("Gush 2 — Stroker Vibe", VibrationMode::Speed),
            global_offset_ms: 0,
            ui_scale: 1.0,
            view_mode: ViewMode::Grid,
            sort_by: SortOption::NameAsc,
            favorites: HashSet::new(),
            playlists: HashMap::new(),
            shuffle_mode: false,
            auto_next_on_eof: true,
            ai_generator_dir: default_ai_generator_dir(),
            ai_scripts_dir: default_ai_scripts_dir(),
            selected_scripts: HashMap::new(),
            video_brightness: 0.0,
            video_contrast: 0.0,
            video_gamma: 0.0,
            video_saturation: 0.0,
            video_deband: true,
            device_offsets_ms: HashMap::new(),
            disabled_devices: HashSet::new(),
            recent_files: Vec::new(),
            volume: 100.0,
            keybindings: default_keybindings(),
            show_hidden_files: false,
            aspect_ratio: AspectRatioMode::default(),
            resume_history: HashMap::new(),
            keymap_preset: KeymapPreset::default(),
            linear_min: 0.0,
            linear_max: 1.0,
            theme_preset: ThemePreset::default(),
            auto_ai_funscript: false,
            osd_auto_hide_secs: default_osd_auto_hide_secs(),
            seek_step_secs: default_seek_step_secs(),
            fast_seek: false,
            remember_playback_position: true,
            default_ai_preset: AiStylePreset::Balanced,
            startup_dir_mode: StartupDirMode::LastVisited,
            startup_custom_dir: None,
            mpv_quality: MpvQualityPreset::default(),
            repeat_mode: PlaybackRepeatMode::default(),
            previous_volume: default_volume(),
            ai_infer_style: AiInferStyle::default(),
            ai_kick_sensitivity: default_ai_kick_sensitivity(),
            ai_kick_boost: default_ai_kick_boost(),
            ai_dsp_only: false,
            ai_no_bounce: false,
            ai_window_sec: default_ai_window_sec(),
            ai_latency_ms: 0.0,
            load_warning: None,
        }
    }
}

impl AppConfig {
    /// Returns the merged keybinding map combining missing defaults from the active preset
    /// with user customizations. Explicit empty strings remain unbound.
    pub fn effective_keybindings(&self) -> HashMap<String, String> {
        let mut merged = self.keymap_preset.get_keybindings();
        for (action, key) in &self.keybindings {
            merged.insert(action.clone(), key.trim().to_string());
        }
        merged
    }

    pub fn config_path() -> PathBuf {
        if let Some(override_path) = std::env::var_os("FUNSYNC_CONFIG_PATH").filter(|v| !v.is_empty())
        {
            return PathBuf::from(override_path);
        }
        #[cfg(test)]
        {
            return std::env::temp_dir().join("funsync_test_config.json");
        }
        #[allow(unreachable_code)]
        if let Some(proj_dirs) = ProjectDirs::from("com", "funsync", "funsync-player-rs") {
            let dir = proj_dirs.config_dir();
            let _ = fs::create_dir_all(dir);
            dir.join("config.json")
        } else {
            PathBuf::from("config.json")
        }
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::config_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        if path.exists() {
            match fs::read_to_string(path) {
                Ok(content) => match serde_json::from_str::<Self>(&content) {
                    Ok(mut cfg) => {
                        cfg.migrate_legacy_keybindings();
                        cfg.prune_history();
                        return cfg;
                    }
                    Err(err) => {
                        let backup_path = path.with_extension("json.bak");
                        let _ = fs::copy(path, &backup_path);
                        return Self {
                            load_warning: Some(format!(
                                "Config file could not be parsed ({err}). Backed up to {} and loaded defaults.",
                                backup_path.display()
                            )),
                            ..Self::default()
                        };
                    }
                },
                Err(err) => {
                    return Self {
                        load_warning: Some(format!(
                            "Could not read config file ({err}). Loaded default settings."
                        )),
                        ..Self::default()
                    };
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to_path(&Self::config_path())
    }

    pub fn save_to_path(&self, path: &Path) -> anyhow::Result<()> {
        let _guard = CONFIG_SAVE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp_path = path.with_extension("json.tmp");
        if let Err(err) = fs::write(&tmp_path, json.as_bytes()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        Ok(())
    }

    /// Migrates legacy default `Z` (`SyncOffsetMinus`) off `Z` when introducing `MuteHaptics` (`Z`).
    fn migrate_legacy_keybindings(&mut self) {
        if !self.keybindings.contains_key("MuteHaptics") {
            if self.keybindings.get("SyncOffsetMinus").map(String::as_str) == Some("Z") {
                self.keybindings
                    .insert("SyncOffsetMinus".to_string(), "-".to_string());
                if self.keybindings.get("SyncOffsetPlus").map(String::as_str) == Some("C") {
                    self.keybindings
                        .insert("SyncOffsetPlus".to_string(), "=".to_string());
                }
            }
            self.keybindings
                .insert("MuteHaptics".to_string(), "Z".to_string());
        }
    }

    /// Bounds `resume_history` and `selected_scripts` so long-running libraries never bloat `config.json`.
    pub fn prune_history(&mut self) {
        if self.recent_files.len() > MAX_RECENT_FILES {
            self.recent_files.truncate(MAX_RECENT_FILES);
        }
        if self.resume_history.len() > MAX_RESUME_HISTORY_ENTRIES {
            let mut by_recency: Vec<(PathBuf, i64)> = self
                .resume_history
                .iter()
                .map(|(k, v)| (k.clone(), v.last_played_timestamp))
                .collect();
            by_recency.sort_by_key(|(_, ts)| std::cmp::Reverse(*ts));
            let keep: HashSet<PathBuf> = by_recency
                .into_iter()
                .take(MAX_RESUME_HISTORY_ENTRIES)
                .map(|(k, _)| k)
                .collect();
            self.resume_history.retain(|k, _| keep.contains(k));
        }
        if self.selected_scripts.len() > MAX_SELECTED_SCRIPTS_ENTRIES {
            let recent: HashSet<&PathBuf> = self.recent_files.iter().collect();
            let mut prioritized: Vec<(PathBuf, i64)> = self
                .selected_scripts
                .keys()
                .map(|path| {
                    let score = if let Some(r) = self.resume_history.get(path) {
                        r.last_played_timestamp.max(1)
                    } else if recent.contains(path) {
                        1
                    } else {
                        0
                    };
                    (path.clone(), score)
                })
                .collect();
            prioritized.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let keep: HashSet<PathBuf> = prioritized
                .into_iter()
                .take(MAX_SELECTED_SCRIPTS_ENTRIES)
                .map(|(p, _)| p)
                .collect();
            self.selected_scripts.retain(|k, _| keep.contains(k));
        }
    }

    pub fn add_recent_file(&mut self, file: PathBuf) {
        self.recent_files.retain(|p| p != &file);
        self.recent_files.insert(0, file);
        if self.recent_files.len() > MAX_RECENT_FILES {
            self.recent_files.truncate(MAX_RECENT_FILES);
        }
    }

    pub fn record_selected_script(&mut self, video: PathBuf, script: PathBuf) {
        self.selected_scripts.insert(video, script);
        self.prune_history();
    }

    pub fn get_default_dir() -> PathBuf {
        if let Some(user_dirs) = directories::UserDirs::new() {
            if let Some(videos) = user_dirs.video_dir() {
                if videos.exists() {
                    return videos.to_path_buf();
                }
            }
            return user_dirs.home_dir().to_path_buf();
        }
        PathBuf::from("/")
    }

    pub fn get_initial_dir(&self) -> PathBuf {
        if self.startup_dir_mode == StartupDirMode::CustomFolder {
            if let Some(ref custom) = self.startup_custom_dir {
                if custom.exists() && custom.is_dir() {
                    return custom.clone();
                }
            }
        }
        if let Some(ref dir) = self.current_dir {
            if dir.exists() && dir.is_dir() {
                return dir.clone();
            }
        }
        Self::get_default_dir()
    }

    pub fn is_folder_pinned(&self, path: &std::path::Path) -> bool {
        self.pinned_folders.iter().any(|p| p == path)
    }

    #[allow(dead_code)]
    pub fn toggle_pin_folder(&mut self, path: PathBuf) -> bool {
        if self.is_folder_pinned(&path) {
            self.pinned_folders.retain(|p| p != &path);
            false
        } else {
            self.pinned_folders.push(path);
            true
        }
    }

    pub fn get_monitored_collection(&self, name: &str) -> Option<&MonitoredCollection> {
        self.monitored_collections.iter().find(|c| c.name == name)
    }

    pub fn get_monitored_collection_mut(&mut self, name: &str) -> Option<&mut MonitoredCollection> {
        self.monitored_collections.iter_mut().find(|c| c.name == name)
    }

    pub fn create_monitored_collection(&mut self, name: String) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() || self.monitored_collections.iter().any(|c| c.name == trimmed) {
            return false;
        }
        self.monitored_collections.push(MonitoredCollection::new(trimmed.to_string()));
        true
    }

    pub fn delete_monitored_collection(&mut self, name: &str) -> bool {
        let initial = self.monitored_collections.len();
        self.monitored_collections.retain(|c| c.name != name);
        self.monitored_collections.len() < initial
    }

    pub fn add_folder_to_collection(&mut self, collection_name: &str, folder: PathBuf) -> bool {
        if let Some(col) = self.get_monitored_collection_mut(collection_name) {
            if !col.folders.contains(&folder) {
                col.folders.push(folder);
                return true;
            }
        }
        false
    }

    #[allow(dead_code)]
    pub fn remove_folder_from_collection(
        &mut self,
        collection_name: &str,
        folder: &std::path::Path,
    ) -> bool {
        if let Some(col) = self.get_monitored_collection_mut(collection_name) {
            let initial = col.folders.len();
            col.folders.retain(|f| f != folder);
            return col.folders.len() < initial;
        }
        false
    }

    pub fn set_collection_include_subfolders(
        &mut self,
        collection_name: &str,
        include_subfolders: bool,
    ) -> bool {
        if let Some(col) = self.get_monitored_collection_mut(collection_name) {
            if col.include_subfolders != include_subfolders {
                col.include_subfolders = include_subfolders;
                return true;
            }
        }
        false
    }
}

enum ConfigSaverMsg {
    Save(Box<AppConfig>),
    Flush(mpsc::Sender<()>),
    Shutdown(mpsc::Sender<()>),
}

/// Debounced background persistence coordinator so rapid slider/spin UI edits never stall GTK frames
/// and atomic temp+rename writes prevent partial `config.json` corruption.
pub struct ConfigSaver {
    tx: mpsc::Sender<ConfigSaverMsg>,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ConfigSaver {
    pub fn new() -> Self {
        Self::for_path(AppConfig::config_path(), Duration::from_millis(450))
    }

    pub fn for_path(target_path: PathBuf, debounce: Duration) -> Self {
        let (tx, rx) = mpsc::channel::<ConfigSaverMsg>();
        let handle = std::thread::Builder::new()
            .name("config-saver".to_string())
            .spawn(move || {
                let mut pending: Option<AppConfig> = None;
                let mut deadline: Option<Instant> = None;
                loop {
                    let msg = if let Some(dl) = deadline {
                        let now = Instant::now();
                        if now >= dl {
                            if let Some(cfg) = pending.take() {
                                let _ = cfg.save_to_path(&target_path);
                            }
                            deadline = None;
                            continue;
                        }
                        match rx.recv_timeout(dl.saturating_duration_since(now)) {
                            Ok(m) => m,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if let Some(cfg) = pending.take() {
                                    let _ = cfg.save_to_path(&target_path);
                                }
                                deadline = None;
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(m) => m,
                            Err(_) => break,
                        }
                    };

                    match msg {
                        ConfigSaverMsg::Save(cfg) => {
                            pending = Some(*cfg);
                            deadline = Some(Instant::now() + debounce);
                        }
                        ConfigSaverMsg::Flush(ack) => {
                            if let Some(cfg) = pending.take() {
                                let _ = cfg.save_to_path(&target_path);
                            }
                            deadline = None;
                            let _ = ack.send(());
                        }
                        ConfigSaverMsg::Shutdown(ack) => {
                            if let Some(cfg) = pending.take() {
                                let _ = cfg.save_to_path(&target_path);
                            }
                            let _ = ack.send(());
                            break;
                        }
                    }
                }
            })
            .ok();

        Self {
            tx,
            handle: Mutex::new(handle),
        }
    }

    pub fn request_save(&self, cfg: AppConfig) {
        let _ = self.tx.send(ConfigSaverMsg::Save(Box::new(cfg)));
    }

    pub fn flush_blocking(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(ConfigSaverMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

impl Default for ConfigSaver {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ConfigSaver {
    fn drop(&mut self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(ConfigSaverMsg::Shutdown(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        }
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aspect_ratio_modes_and_cycling() {
        let mut ar = AspectRatioMode::Auto;
        assert_eq!(ar.display_name(), "Auto Aspect");

        ar = ar.next();
        assert_eq!(ar, AspectRatioMode::Ratio16x9);
        assert_eq!(ar.display_name(), "16:9 Wide");

        ar = ar.next();
        assert_eq!(ar, AspectRatioMode::Ratio4x3);
        assert_eq!(ar.display_name(), "4:3 Standard");

        ar = ar.next();
        assert_eq!(ar, AspectRatioMode::Ratio21x9);
        assert_eq!(ar.display_name(), "21:9 Ultrawide");

        ar = ar.next();
        assert_eq!(ar, AspectRatioMode::FillCrop);
        assert_eq!(ar.display_name(), "Fill / Crop");

        ar = ar.next();
        assert_eq!(ar, AspectRatioMode::Auto);
    }

    #[test]
    fn test_keymap_preset_bindings() {
        let default_keys = KeymapPreset::Default.get_keybindings();
        assert_eq!(default_keys.get("PlayPause"), Some(&"Space".to_string()));

        let mpv_keys = KeymapPreset::Mpv.get_keybindings();
        assert_eq!(mpv_keys.get("VolumeUp"), Some(&"0".to_string()));
        assert_eq!(mpv_keys.get("CycleAspectRatio"), Some(&"A".to_string()));

        let vlc_keys = KeymapPreset::Vlc.get_keybindings();
        assert_eq!(vlc_keys.get("CycleAspectRatio"), Some(&"A".to_string()));
    }

    #[test]
    fn test_playback_resume_entry_serialization() {
        let entry = PlaybackResumeEntry {
            path: PathBuf::from("/videos/clip.mp4"),
            position_secs: 124.5,
            duration_secs: 600.0,
            last_played_timestamp: 1700000000,
        };
        let json = serde_json::to_string(&entry).expect("serialize");
        let deserialized: PlaybackResumeEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(entry, deserialized);
    }

    #[test]
    fn test_auto_ai_funscript_config_default_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.auto_ai_funscript);

        cfg.auto_ai_funscript = true;
        let json = serde_json::to_string(&cfg).expect("serialize");
        let deserialized: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(deserialized.auto_ai_funscript);
    }

    #[test]
    fn test_new_settings_defaults_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.osd_auto_hide_secs, 2.0);
        assert_eq!(cfg.seek_step_secs, 5.0);
        assert!(cfg.remember_playback_position);
        assert_eq!(cfg.default_ai_preset, AiStylePreset::Balanced);
        assert_eq!(cfg.startup_dir_mode, StartupDirMode::LastVisited);
        assert!(cfg.startup_custom_dir.is_none());
        assert_eq!(clamp_ui_scale(4.5), MAX_UI_SCALE);
        assert_eq!(clamp_ui_scale(0.2), MIN_UI_SCALE);

        cfg.ui_scale = 1.75;
        cfg.osd_auto_hide_secs = 4.5;
        cfg.seek_step_secs = 15.0;
        cfg.remember_playback_position = false;
        cfg.default_ai_preset = AiStylePreset::Energetic;
        cfg.startup_dir_mode = StartupDirMode::CustomFolder;
        cfg.startup_custom_dir = Some(std::env::temp_dir());

        let json = serde_json::to_string(&cfg).expect("serialize");
        let deserialized: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(deserialized.ui_scale, 1.75);
        assert_eq!(deserialized.osd_auto_hide_secs, 4.5);
        assert_eq!(deserialized.seek_step_secs, 15.0);
        assert!(!deserialized.remember_playback_position);
        assert_eq!(deserialized.default_ai_preset, AiStylePreset::Energetic);
        assert_eq!(deserialized.startup_dir_mode, StartupDirMode::CustomFolder);
        assert_eq!(deserialized.get_initial_dir(), std::env::temp_dir());
    }

    #[test]
    fn test_monitored_collections_crud_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert!(cfg.monitored_collections.is_empty());

        assert!(cfg.create_monitored_collection("VR Clips".to_string()));
        assert!(!cfg.create_monitored_collection("VR Clips".to_string()));
        assert!(!cfg.create_monitored_collection("   ".to_string()));

        assert!(cfg.add_folder_to_collection("VR Clips", PathBuf::from("/media/vr1")));
        assert!(cfg.add_folder_to_collection("VR Clips", PathBuf::from("/media/vr2")));
        assert!(!cfg.add_folder_to_collection("VR Clips", PathBuf::from("/media/vr1")));

        assert!(cfg.set_collection_include_subfolders("VR Clips", false));
        assert!(!cfg.set_collection_include_subfolders("VR Clips", false));

        let json = serde_json::to_string(&cfg).expect("serialize");
        let mut deserialized: AppConfig = serde_json::from_str(&json).expect("deserialize");
        let col = deserialized
            .get_monitored_collection("VR Clips")
            .expect("collection should roundtrip");
        assert_eq!(col.folders.len(), 2);
        assert!(!col.include_subfolders);

        assert!(deserialized.remove_folder_from_collection("VR Clips", std::path::Path::new("/media/vr1")));
        assert_eq!(
            deserialized.get_monitored_collection("VR Clips").unwrap().folders,
            vec![PathBuf::from("/media/vr2")]
        );
        assert!(deserialized.delete_monitored_collection("VR Clips"));
        assert!(deserialized.monitored_collections.is_empty());
    }

    #[test]
    fn test_new_presets_and_ai_config_roundtrip() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.mpv_quality, MpvQualityPreset::Balanced);
        assert_eq!(cfg.repeat_mode, PlaybackRepeatMode::RepeatAll);
        assert_eq!(cfg.ai_infer_style, AiInferStyle::Music);
        assert!(!cfg.ai_dsp_only);
        assert!(!cfg.ai_no_bounce);

        cfg.mpv_quality = MpvQualityPreset::HighQuality;
        cfg.repeat_mode = cfg.repeat_mode.cycle();
        assert_eq!(cfg.repeat_mode, PlaybackRepeatMode::RepeatOne);
        cfg.ai_infer_style = AiInferStyle::CockHero;
        cfg.ai_dsp_only = true;
        cfg.ai_kick_sensitivity = 1.6;
        cfg.ai_kick_boost = 2.0;

        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed.mpv_quality, MpvQualityPreset::HighQuality);
        assert_eq!(parsed.repeat_mode, PlaybackRepeatMode::RepeatOne);
        assert_eq!(parsed.ai_infer_style, AiInferStyle::CockHero);
        assert!(parsed.ai_dsp_only);
        assert!((parsed.ai_kick_sensitivity - 1.6).abs() < f32::EPSILON);
    }

    #[test]
    fn test_fast_seek_default_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.fast_seek);

        cfg.fast_seek = true;
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(parsed.fast_seek);
    }

    #[test]
    fn test_default_keybindings_have_no_collisions() {
        let bindings = default_keybindings();
        let mut seen_keys = HashSet::new();
        for (action, key) in &bindings {
            assert!(
                seen_keys.insert(key.clone()),
                "Duplicate default keybinding '{}' for action '{}'",
                key,
                action
            );
        }
        assert_eq!(bindings.get("EditPath"), Some(&"Ctrl+L".to_string()));
    }

    #[test]
    fn test_resolve_ai_generator_dir_portable() {
        let tmp = std::env::temp_dir().join(format!("funsync_cfg_probe_{}", std::process::id()));
        let ai_dir = tmp.join("audio-funscript-ai");
        let _ = std::fs::create_dir_all(&ai_dir);
        std::fs::write(ai_dir.join("infer.py"), b"# stub").expect("write infer.py");

        let resolved = resolve_ai_generator_dir_from(None, None, Some(&tmp));
        assert_eq!(resolved, ai_dir);

        let override_dir = PathBuf::from("/custom/ai/dir");
        assert_eq!(
            resolve_ai_generator_dir_from(Some(override_dir.clone()), None, Some(&tmp)),
            override_dir
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_malformed_config_creates_backup_and_warning() {
        let tmp_dir = std::env::temp_dir().join(format!("funsync_cfg_bak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cfg_path = tmp_dir.join("config.json");
        std::fs::write(&cfg_path, "{ not valid json !!!").unwrap();

        let loaded = AppConfig::load_from_path(&cfg_path);
        assert!(loaded.load_warning.is_some());
        assert!(cfg_path.with_extension("json.bak").exists());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_atomic_save_and_debounced_config_saver() {
        let tmp_dir = std::env::temp_dir().join(format!("funsync_cfg_saver_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cfg_path = tmp_dir.join("config.json");

        let saver = ConfigSaver::for_path(cfg_path.clone(), Duration::from_millis(60));
        let cfg1 = AppConfig {
            volume: 42.0,
            ..Default::default()
        };
        saver.request_save(cfg1);

        let cfg2 = AppConfig {
            volume: 77.0,
            ..Default::default()
        };
        saver.request_save(cfg2);
        saver.flush_blocking();

        let reloaded = AppConfig::load_from_path(&cfg_path);
        assert!(reloaded.load_warning.is_none());
        assert_eq!(reloaded.volume, 77.0);
        assert!(!cfg_path.with_extension("json.tmp").exists());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_effective_keybindings_preserves_explicit_unbind() {
        let mut cfg = AppConfig::default();
        cfg.keybindings.insert("Fullscreen".to_string(), "".to_string());
        let effective = cfg.effective_keybindings();
        assert_eq!(effective.get("Fullscreen").map(String::as_str), Some(""));
        assert_eq!(effective.get("SpeedDown").map(String::as_str), Some("["));
    }

    #[test]
    fn test_migrate_legacy_keybindings_moves_sync_offset_off_z() {
        let tmp_dir = std::env::temp_dir().join(format!("funsync_cfg_mig_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cfg_path = tmp_dir.join("config.json");

        std::fs::write(
            &cfg_path,
            r#"{"keybindings":{"SyncOffsetMinus":"Z","SyncOffsetPlus":"C"}}"#,
        )
        .unwrap();

        let loaded = AppConfig::load_from_path(&cfg_path);
        assert_eq!(loaded.keybindings.get("MuteHaptics").map(String::as_str), Some("Z"));
        assert_eq!(loaded.keybindings.get("SyncOffsetMinus").map(String::as_str), Some("-"));
        assert_eq!(loaded.keybindings.get("SyncOffsetPlus").map(String::as_str), Some("="));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
