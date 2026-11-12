use crate::vibration_mapper::{MotorConfig, VibrationMode};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    Grid,
    List,
}

impl Default for ViewMode {
    fn default() -> Self {
        Self::Grid
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOption {
    NameAsc,
    NameDesc,
    DateNewest,
    DateOldest,
    DurationLongest,
    DurationShortest,
    SizeLargest,
}

impl Default for SortOption {
    fn default() -> Self {
        Self::NameAsc
    }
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
    pub a_b_loop: Option<(f64, f64)>,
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

fn default_ai_generator_dir() -> PathBuf {
    PathBuf::from("/home/user/.gemini/antigravity/scratch/audio-funscript-ai")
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

impl KeymapPreset {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Default => "Default (Arrows, Space, F)",
            Self::Mpv => "MPV Standard (0/9, [, ])",
            Self::Vlc => "VLC Media Player",
        }
    }

    #[allow(dead_code)]
    pub fn get_keybindings(&self) -> HashMap<String, String> {
        let mut map = default_keybindings();
        match self {
            Self::Default => map,
            Self::Mpv => {
                map.insert("VolumeUp".to_string(), "0".to_string());
                map.insert("VolumeDown".to_string(), "9".to_string());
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
    map.insert("Mute".to_string(), "M".to_string());
    map.insert("OpenFile".to_string(), "Ctrl+O".to_string());
    map.insert("CycleAspectRatio".to_string(), "A".to_string());
    map.insert("ToggleQueue".to_string(), "Q".to_string());
    map.insert("SeekForward".to_string(), "Right".to_string());
    map.insert("SeekBackward".to_string(), "Left".to_string());
    map.insert("VolumeUp".to_string(), "Up".to_string());
    map.insert("VolumeDown".to_string(), "Down".to_string());
    map.insert("SetLoopA".to_string(), "[".to_string());
    map.insert("SetLoopB".to_string(), "]".to_string());
    map.insert("ClearLoop".to_string(), "\\".to_string());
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
            a_b_loop: None,
            show_hidden_files: false,
            aspect_ratio: AspectRatioMode::default(),
            resume_history: HashMap::new(),
            keymap_preset: KeymapPreset::default(),
            linear_min: 0.0,
            linear_max: 1.0,
            theme_preset: ThemePreset::default(),
            auto_ai_funscript: false,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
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
        let path = Self::config_path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(cfg) = serde_json::from_str(&content) {
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }

    pub fn add_recent_file(&mut self, file: PathBuf) {
        self.recent_files.retain(|p| p != &file);
        self.recent_files.insert(0, file);
        if self.recent_files.len() > 20 {
            self.recent_files.truncate(20);
        }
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
}
