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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub intiface_url: String,
    #[serde(default)]
    pub current_dir: Option<PathBuf>,
    #[serde(default = "default_pinned_folders")]
    pub pinned_folders: Vec<PathBuf>,
    #[serde(default)]
    pub watched_folders: Vec<PathBuf>,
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
    #[serde(default = "default_linear_min")]
    pub linear_min: f64,
    #[serde(default = "default_linear_max")]
    pub linear_max: f64,
    #[serde(default)]
    pub theme_preset: ThemePreset,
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

pub fn default_keybindings() -> HashMap<String, String> {
    let mut map = HashMap::new();
    map.insert("PlayPause".to_string(), "Space".to_string());
    map.insert("Fullscreen".to_string(), "F".to_string());
    map.insert("PanicStop".to_string(), "Escape".to_string());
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
            linear_min: 0.0,
            linear_max: 1.0,
            theme_preset: ThemePreset::default(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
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
}
