use crate::config::SortOption;
use crate::funscript::Funscript;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const SUPPORTED_VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "m4v", "flv", "wmv", "ts", "m2ts", "mpg", "mpeg", "vob",
    "ogv", "3gp", "rmvb",
];

pub const SUPPORTED_AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "ogg", "m4a", "opus", "aac",
];

pub const SUPPORTED_MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "m4v", "flv", "wmv", "ts", "m2ts", "mpg", "mpeg", "vob",
    "ogv", "3gp", "rmvb", "mp3", "flac", "wav", "ogg", "m4a", "opus", "aac",
];

pub fn normalize_media_stem(stem: &str) -> String {
    let mut cleaned = String::with_capacity(stem.len());
    let mut in_bracket = 0;
    for c in stem.chars() {
        match c {
            '[' | '(' | '{' => in_bracket += 1,
            ']' | ')' | '}' => {
                if in_bracket > 0 {
                    in_bracket -= 1;
                }
            }
            _ => {
                if in_bracket == 0 {
                    cleaned.push(c);
                }
            }
        }
    }

    let tokens: Vec<&str> = cleaned
        .split(|c: char| c == '.' || c == '_' || c == '-' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .filter(|t| {
            let lower = t.to_lowercase();
            !matches!(
                lower.as_str(),
                "1080p"
                    | "720p"
                    | "480p"
                    | "2160p"
                    | "4k"
                    | "8k"
                    | "x264"
                    | "x265"
                    | "h264"
                    | "h265"
                    | "hevc"
                    | "avc"
                    | "aac"
                    | "web-dl"
                    | "webrip"
                    | "bluray"
                    | "remux"
                    | "hdr"
                    | "sdr"
            )
        })
        .collect();

    tokens.join(" ").to_lowercase()
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| SUPPORTED_AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let ext_lower = ext.to_lowercase();
            SUPPORTED_VIDEO_EXTENSIONS.contains(&ext_lower.as_str())
                || SUPPORTED_AUDIO_EXTENSIONS.contains(&ext_lower.as_str())
        })
        .unwrap_or(false)
}

pub fn is_video_file(path: &Path) -> bool {
    is_media_file(path)
}

static FFPROBE_BIN: OnceLock<Option<PathBuf>> = OnceLock::new();

fn resolve_ffprobe_bin() -> Option<&'static PathBuf> {
    FFPROBE_BIN
        .get_or_init(|| {
            let candidates = [
                PathBuf::from("ffprobe"),
                PathBuf::from("/run/current-system/sw/bin/ffprobe"),
                PathBuf::from("/etc/profiles/per-user/user/bin/ffprobe"),
            ];
            for cmd in candidates {
                if let Ok(out) = std::process::Command::new(&cmd).arg("-version").output() {
                    if out.status.success() {
                        return Some(cmd);
                    }
                }
            }
            None
        })
        .as_ref()
}

type DurationCacheMap = HashMap<(PathBuf, u64, u64), Option<f64>>;

static GLOBAL_DURATION_CACHE: OnceLock<RwLock<DurationCacheMap>> = OnceLock::new();

fn global_duration_cache() -> &'static RwLock<DurationCacheMap> {
    GLOBAL_DURATION_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn duration_cache_key(path: &Path) -> Option<(PathBuf, u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let file_size = meta.len();
    let modified_time_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Some((path.to_path_buf(), file_size, modified_time_ms))
}

pub fn cache_video_duration(path: &Path, duration_secs: f64) {
    if duration_secs > 0.0 {
        if let Some(key) = duration_cache_key(path) {
            global_duration_cache().write().insert(key, Some(duration_secs));
        }
    }
}

pub fn probe_video_duration(path: &Path) -> Option<f64> {
    if !path.exists() {
        return None;
    }
    let cache_key = duration_cache_key(path);
    if let Some(ref key) = cache_key {
        if let Some(&cached) = global_duration_cache().read().get(key) {
            return cached;
        }
    }

    let cmd = resolve_ffprobe_bin()?;
    let output = std::process::Command::new(cmd)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let val = text.trim().parse::<f64>().ok()?;
    let parsed = if val > 0.0 { Some(val) } else { None };
    if let Some(key) = cache_key {
        global_duration_cache().write().insert(key, parsed);
    }
    parsed
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderItem {
    pub name: String,
    pub path: PathBuf,
    pub video_count: Option<usize>,
    #[serde(default)]
    pub is_hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub video_path: PathBuf,
    pub primary_funscript: Option<PathBuf>,
    pub edge_funscript: Option<PathBuf>,
    pub gush_funscript: Option<PathBuf>,
    pub subtitle_path: Option<PathBuf>,
    pub file_size_bytes: u64,
    pub modified_time_ms: u64,
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub available_funscripts: Vec<PathBuf>,
    #[serde(default)]
    pub axis_scripts: HashMap<String, PathBuf>,
    #[serde(default)]
    pub is_hidden: bool,
}

type SystemPlacesCache = OnceLock<parking_lot::Mutex<Option<(Instant, Vec<SystemPlace>)>>>;

impl MediaItem {
    #[allow(dead_code)]
    pub fn from_video_path(path: &Path) -> Option<Self> {
        Self::from_video_path_with_central(path, Some(&crate::config::default_ai_scripts_dir()))
    }

    pub fn from_video_path_with_central(path: &Path, central_dir: Option<&Path>) -> Option<Self> {
        Self::from_video_path_internal(path, central_dir, None, true)
    }

    pub fn from_video_path_nonblocking(
        path: &Path,
        central_dir: Option<&Path>,
        duration_cache: Option<&mut DurationCacheMap>,
    ) -> Option<Self> {
        Self::from_video_path_internal(path, central_dir, duration_cache, false)
    }

    fn from_video_path_internal(
        path: &Path,
        central_dir: Option<&Path>,
        duration_cache: Option<&mut DurationCacheMap>,
        allow_sync_probe: bool,
    ) -> Option<Self> {
        if !path.exists() {
            return None;
        }

        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let parent = path.parent().unwrap_or(Path::new(""));

        // Discover all associated funscripts (both local and central)
        let available = LibraryManager::discover_funscripts_for_video(path, central_dir);

        let primary_standard = parent.join(format!("{}.funscript", stem));
        let primary = if primary_standard.exists() {
            Some(primary_standard)
        } else {
            available
                .iter()
                .find(|p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    !name.ends_with(".edge.funscript") && !name.ends_with(".gush.funscript")
                })
                .cloned()
                .or_else(|| available.first().cloned())
        };

        let edge_funscript = parent.join(format!("{}.edge.funscript", stem));
        let gush_funscript = parent.join(format!("{}.gush.funscript", stem));

        let edge = if edge_funscript.exists() {
            Some(edge_funscript)
        } else {
            available.iter().find(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.ends_with(".edge.funscript")
            }).cloned()
        };

        let gush = if gush_funscript.exists() {
            Some(gush_funscript)
        } else {
            available.iter().find(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.ends_with(".gush.funscript")
            }).cloned()
        };

        // Discover companion multi-axis scripts (F-21)
        let mut axis_scripts = HashMap::new();
        let recognized_axes = ["surge", "sway", "pitch", "roll", "twist", "yaw", "suction", "pump"];
        for axis in &recognized_axes {
            let axis_file = parent.join(format!("{}.{}.funscript", stem, axis));
            if axis_file.exists() {
                axis_scripts.insert(axis.to_string(), axis_file);
            } else if let Some(found) = available.iter().find(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.contains(&format!(".{}.funscript", axis))
            }) {
                axis_scripts.insert(axis.to_string(), found.clone());
            }
        }

        // Check subtitles
        let srt = parent.join(format!("{}.srt", stem));
        let vtt = parent.join(format!("{}.vtt", stem));
        let sub = if srt.exists() {
            Some(srt)
        } else if vtt.exists() {
            Some(vtt)
        } else {
            None
        };

        let metadata = path.metadata().ok();
        let file_size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified_time_ms = metadata
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let probe_with_cache = |cache: Option<&mut DurationCacheMap>| {
            let key = (path.to_path_buf(), file_size, modified_time_ms);
            if let Some(ref c) = cache {
                if let Some(&cached) = c.get(&key) {
                    return cached;
                }
            }
            if let Some(&cached) = global_duration_cache().read().get(&key) {
                return cached;
            }
            if !allow_sync_probe {
                return None;
            }
            let probed = probe_video_duration(path);
            global_duration_cache().write().insert(key.clone(), probed);
            if let Some(c) = cache {
                c.insert(key, probed);
            }
            probed
        };

        let duration_secs = if let Some(ref p_path) = primary {
            Funscript::load_from_file(p_path)
                .ok()
                .map(|s| s.duration_ms() as f64 / 1000.0)
                .or_else(|| probe_with_cache(duration_cache))
        } else {
            probe_with_cache(duration_cache)
        };

        let is_hidden = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.starts_with('.'))
            .unwrap_or(false);

        Some(MediaItem {
            id: path.to_string_lossy().to_string(),
            title: stem.to_string(),
            video_path: path.to_path_buf(),
            primary_funscript: primary,
            edge_funscript: edge,
            gush_funscript: gush,
            subtitle_path: sub,
            file_size_bytes: file_size,
            modified_time_ms,
            duration_secs,
            available_funscripts: available,
            axis_scripts,
            is_hidden,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPlace {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

pub fn get_system_places() -> Vec<SystemPlace> {
    static PLACES_CACHE: SystemPlacesCache = OnceLock::new();
    let cache = PLACES_CACHE.get_or_init(|| parking_lot::Mutex::new(None));
    let mut guard = cache.lock();
    if let Some((ts, ref cached)) = *guard {
        if ts.elapsed() < Duration::from_secs(5) {
            return cached.clone();
        }
    }

    let mut places = Vec::new();
    if let Some(user_dirs) = directories::UserDirs::new() {
        places.push(SystemPlace {
            name: "Home".to_string(),
            icon: "🏠",
            path: user_dirs.home_dir().to_path_buf(),
        });
        if let Some(vids) = user_dirs.video_dir() {
            if vids.exists() {
                places.push(SystemPlace {
                    name: "Videos".to_string(),
                    icon: "🎬",
                    path: vids.to_path_buf(),
                });
            }
        }
        if let Some(downloads) = user_dirs.download_dir() {
            if downloads.exists() {
                places.push(SystemPlace {
                    name: "Downloads".to_string(),
                    icon: "📥",
                    path: downloads.to_path_buf(),
                });
            }
        }
        if let Some(docs) = user_dirs.document_dir() {
            if docs.exists() {
                places.push(SystemPlace {
                    name: "Documents".to_string(),
                    icon: "📄",
                    path: docs.to_path_buf(),
                });
            }
        }
    }

    places.push(SystemPlace {
        name: "Root Filesystem".to_string(),
        icon: "💾",
        path: PathBuf::from("/"),
    });

    *guard = Some((Instant::now(), places.clone()));
    places
}

pub fn get_mounted_drives() -> Vec<SystemPlace> {
    static DRIVES_CACHE: SystemPlacesCache = OnceLock::new();
    let cache = DRIVES_CACHE.get_or_init(|| parking_lot::Mutex::new(None));
    let mut guard = cache.lock();
    if let Some((ts, ref cached)) = *guard {
        if ts.elapsed() < Duration::from_secs(5) {
            return cached.clone();
        }
    }

    let mut drives = Vec::new();
    let mut seen = HashSet::new();

    let candidates = [
        format!("/run/media/{}", std::env::var("USER").unwrap_or_default()),
        "/run/media".to_string(),
        "/media".to_string(),
        "/mnt".to_string(),
    ];

    for candidate in &candidates {
        let p = Path::new(candidate);
        if p.exists() && p.is_dir() {
            if let Ok(entries) = std::fs::read_dir(p) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let ep = entry.path();
                    if ep.is_dir() && !seen.contains(&ep) {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if !name.starts_with('.') {
                            seen.insert(ep.clone());
                            drives.push(SystemPlace {
                                name,
                                icon: "💽",
                                path: ep,
                            });
                        }
                    }
                }
            }
        }
    }

    *guard = Some((Instant::now(), drives.clone()));
    drives
}

#[derive(Debug, Clone)]
pub struct LibraryState {
    pub current_dir: PathBuf,
    pub folders: Vec<FolderItem>,
    pub items: Vec<MediaItem>,
    pub active_collection_name: Option<String>,
    pub collection_items: Vec<MediaItem>,
    pub history_back: Vec<PathBuf>,
    pub history_forward: Vec<PathBuf>,
    pub error_message: Option<String>,
    pub show_hidden: bool,
    pub central_scripts_dir: Option<PathBuf>,
    pub is_scanning: bool,
    pub revision: u64,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self {
            current_dir: PathBuf::from("/"),
            folders: Vec::new(),
            items: Vec::new(),
            active_collection_name: None,
            collection_items: Vec::new(),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            error_message: None,
            show_hidden: false,
            central_scripts_dir: None,
            is_scanning: false,
            revision: 0,
        }
    }
}

pub struct LibraryManager {
    state: Arc<RwLock<LibraryState>>,
    watcher: Arc<parking_lot::Mutex<Option<RecommendedWatcher>>>,
    duration_cache: Arc<parking_lot::Mutex<DurationCacheMap>>,
    on_change: Arc<RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>,
    scan_generation: Arc<AtomicU64>,
    probe_tx: mpsc::Sender<(PathBuf, u64, u64)>,
    queued_probes: Arc<parking_lot::Mutex<HashSet<(PathBuf, u64, u64)>>>,
}

impl LibraryManager {
    pub fn new(
        initial_dir: PathBuf,
        show_hidden: bool,
        central_scripts_dir: Option<PathBuf>,
    ) -> Arc<Self> {
        let resolved_dir = if initial_dir.exists() && initial_dir.is_dir() {
            initial_dir
        } else if let Some(user_dirs) = directories::UserDirs::new() {
            if let Some(vids) = user_dirs.video_dir() {
                if vids.exists() {
                    vids.to_path_buf()
                } else {
                    user_dirs.home_dir().to_path_buf()
                }
            } else {
                user_dirs.home_dir().to_path_buf()
            }
        } else {
            PathBuf::from("/")
        };

        let state = Arc::new(RwLock::new(LibraryState {
            current_dir: resolved_dir.clone(),
            folders: Vec::new(),
            items: Vec::new(),
            active_collection_name: None,
            collection_items: Vec::new(),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            error_message: None,
            show_hidden,
            central_scripts_dir,
            is_scanning: false,
            revision: 0,
        }));

        let watcher = Arc::new(parking_lot::Mutex::new(None));
        let duration_cache = Arc::new(parking_lot::Mutex::new(HashMap::new()));
        let on_change: Arc<RwLock<Option<Arc<dyn Fn() + Send + Sync>>>> = Arc::new(RwLock::new(None));
        let scan_generation = Arc::new(AtomicU64::new(0));
        let (probe_tx, probe_rx) = mpsc::channel::<(PathBuf, u64, u64)>();
        let queued_probes: Arc<parking_lot::Mutex<HashSet<(PathBuf, u64, u64)>>> =
            Arc::new(parking_lot::Mutex::new(HashSet::new()));

        // Background ffprobe worker: probes durations lazily off the UI/scan threads.
        {
            let state_bg = state.clone();
            let cache_bg = duration_cache.clone();
            let cb_bg = on_change.clone();
            let queued_bg = queued_probes.clone();
            std::thread::spawn(move || {
                while let Ok((path, size, mtime)) = probe_rx.recv() {
                    let key = (path.clone(), size, mtime);
                    let already = global_duration_cache().read().get(&key).copied();
                    let dur = match already {
                        Some(d) => d,
                        None => {
                            let probed = probe_video_duration(&path);
                            global_duration_cache().write().insert(key.clone(), probed);
                            cache_bg.lock().insert(key.clone(), probed);
                            probed
                        }
                    };
                    queued_bg.lock().remove(&key);
                    if let Some(d) = dur {
                        let mut changed = false;
                        {
                            let mut s = state_bg.write();
                            for item in &mut s.items {
                                if item.video_path == path && item.duration_secs.is_none() {
                                    item.duration_secs = Some(d);
                                    changed = true;
                                }
                            }
                            for item in &mut s.collection_items {
                                if item.video_path == path && item.duration_secs.is_none() {
                                    item.duration_secs = Some(d);
                                    changed = true;
                                }
                            }
                            if changed {
                                s.revision = s.revision.wrapping_add(1);
                            }
                        }
                        if changed {
                            if let Some(ref cb) = *cb_bg.read() {
                                cb();
                            }
                        }
                    }
                }
            });
        }

        let mgr = Arc::new(Self {
            state: state.clone(),
            watcher: watcher.clone(),
            duration_cache,
            on_change,
            scan_generation,
            probe_tx,
            queued_probes,
        });

        mgr.read_directory_internal(&resolved_dir);

        mgr
    }

    pub fn set_change_callback<F: Fn() + Send + Sync + 'static>(&self, cb: F) {
        *self.on_change.write() = Some(Arc::new(cb));
    }

    fn enqueue_missing_durations(&self, items: &[MediaItem]) {
        let mut queued = self.queued_probes.lock();
        let global_cache = global_duration_cache().read();
        for item in items {
            if item.duration_secs.is_none() {
                let key = (
                    item.video_path.clone(),
                    item.file_size_bytes,
                    item.modified_time_ms,
                );
                if !global_cache.contains_key(&key) && queued.insert(key.clone()) {
                    let _ = self.probe_tx.send(key);
                }
            }
        }
    }

    pub fn resolve_media_item_cached(&self, path: &Path) -> Option<MediaItem> {
        {
            let s = self.state.read();
            if let Some(found) = s.items.iter().find(|i| i.video_path == path) {
                return Some(found.clone());
            }
            if let Some(found) = s.collection_items.iter().find(|i| i.video_path == path) {
                return Some(found.clone());
            }
        }
        let central_dir = self.state.read().central_scripts_dir.clone();
        let mut cache = self.duration_cache.lock();
        let item = MediaItem::from_video_path_nonblocking(
            path,
            central_dir.as_deref(),
            Some(&mut *cache),
        )?;
        if item.duration_secs.is_none() {
            let key = (
                item.video_path.clone(),
                item.file_size_bytes,
                item.modified_time_ms,
            );
            if !global_duration_cache().read().contains_key(&key)
                && self.queued_probes.lock().insert(key.clone())
            {
                let _ = self.probe_tx.send(key);
            }
        }
        Some(item)
    }

    pub fn set_central_scripts_dir(&self, dir: PathBuf) {
        self.state.write().central_scripts_dir = Some(dir);
        self.refresh_async();
    }

    pub fn set_show_hidden(&self, show_hidden: bool) {
        self.state.write().show_hidden = show_hidden;
        self.refresh();
    }

    #[allow(dead_code)]
    pub fn is_showing_hidden(&self) -> bool {
        self.state.read().show_hidden
    }

    pub fn get_state(&self) -> LibraryState {
        self.state.read().clone()
    }

    pub fn can_navigate_back(&self) -> bool {
        !self.state.read().history_back.is_empty()
    }

    pub fn can_navigate_forward(&self) -> bool {
        !self.state.read().history_forward.is_empty()
    }

    pub fn can_navigate_up(&self) -> bool {
        self.state.read().current_dir.parent().is_some()
    }

    #[cfg(test)]
    pub fn navigate_to(&self, target: PathBuf) {
        if !target.exists() || !target.is_dir() {
            return;
        }
        let current = self.state.read().current_dir.clone();
        if current != target {
            {
                let mut s = self.state.write();
                s.history_back.push(current);
                s.history_forward.clear();
            }
            self.read_directory_internal(&target);
        }
    }

    pub fn navigate_to_async(&self, target: PathBuf) {
        if !target.exists() || !target.is_dir() {
            return;
        }
        let current = self.state.read().current_dir.clone();
        if current != target {
            {
                let mut s = self.state.write();
                s.history_back.push(current);
                s.history_forward.clear();
            }
            self.read_directory_async(&target);
        }
    }

    pub fn navigate_up_async(&self) {
        let current = self.state.read().current_dir.clone();
        if let Some(parent) = current.parent() {
            let parent_buf = parent.to_path_buf();
            if parent_buf != current {
                self.navigate_to_async(parent_buf);
            }
        }
    }

    #[cfg(test)]
    pub fn navigate_back(&self) {
        let prev = {
            let mut s = self.state.write();
            if let Some(target) = s.history_back.pop() {
                let current = s.current_dir.clone();
                s.history_forward.push(current);
                Some(target)
            } else {
                None
            }
        };
        if let Some(target) = prev {
            self.read_directory_internal(&target);
        }
    }

    pub fn navigate_back_async(&self) {
        let prev = {
            let mut s = self.state.write();
            if let Some(target) = s.history_back.pop() {
                let current = s.current_dir.clone();
                s.history_forward.push(current);
                Some(target)
            } else {
                None
            }
        };
        if let Some(target) = prev {
            self.read_directory_async(&target);
        }
    }

    #[cfg(test)]
    pub fn navigate_forward(&self) {
        let next = {
            let mut s = self.state.write();
            if let Some(target) = s.history_forward.pop() {
                let current = s.current_dir.clone();
                s.history_back.push(current);
                Some(target)
            } else {
                None
            }
        };
        if let Some(target) = next {
            self.read_directory_internal(&target);
        }
    }

    pub fn navigate_forward_async(&self) {
        let next = {
            let mut s = self.state.write();
            if let Some(target) = s.history_forward.pop() {
                let current = s.current_dir.clone();
                s.history_back.push(current);
                Some(target)
            } else {
                None
            }
        };
        if let Some(target) = next {
            self.read_directory_async(&target);
        }
    }

    pub fn set_show_hidden_async(&self, show_hidden: bool) {
        self.state.write().show_hidden = show_hidden;
        self.refresh_async();
    }

    pub fn refresh(&self) {
        let cur = self.state.read().current_dir.clone();
        self.read_directory_internal(&cur);
    }

    pub fn refresh_async(&self) {
        let cur = self.state.read().current_dir.clone();
        self.read_directory_async(&cur);
    }

    pub fn rescan(&self) {
        self.refresh_async();
    }

    #[cfg(test)]
    pub fn load_monitored_collection(
        &self,
        name: Option<&str>,
        folders: &[PathBuf],
        include_subfolders: bool,
    ) {
        let Some(col_name) = name else {
            let mut s = self.state.write();
            s.active_collection_name = None;
            s.collection_items.clear();
            s.revision = s.revision.wrapping_add(1);
            return;
        };

        let (show_hidden, central_dir) = {
            let s = self.state.read();
            (s.show_hidden, s.central_scripts_dir.clone())
        };

        let items = {
            let mut cache = self.duration_cache.lock();
            Self::scan_monitored_folders(
                folders,
                include_subfolders,
                show_hidden,
                central_dir.as_deref(),
                Some(&mut *cache),
            )
        };

        self.enqueue_missing_durations(&items);
        let mut s = self.state.write();
        s.active_collection_name = Some(col_name.to_string());
        s.collection_items = items;
        s.is_scanning = false;
        s.revision = s.revision.wrapping_add(1);
    }

    pub fn load_monitored_collection_async(
        &self,
        name: Option<&str>,
        folders: &[PathBuf],
        include_subfolders: bool,
    ) {
        let Some(col_name) = name.map(|s| s.to_string()) else {
            self.scan_generation.fetch_add(1, Ordering::SeqCst);
            let mut s = self.state.write();
            s.active_collection_name = None;
            s.collection_items.clear();
            s.is_scanning = false;
            s.revision = s.revision.wrapping_add(1);
            return;
        };
        let folders = folders.to_vec();

        let gen = self.scan_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (show_hidden, central_dir) = {
            let mut s = self.state.write();
            s.active_collection_name = Some(col_name.clone());
            s.is_scanning = true;
            (s.show_hidden, s.central_scripts_dir.clone())
        };

        let state_bg = self.state.clone();
        let gen_bg = self.scan_generation.clone();
        let cache_bg = self.duration_cache.clone();
        let cb_bg = self.on_change.clone();
        let probe_tx = self.probe_tx.clone();
        let queued_bg = self.queued_probes.clone();

        std::thread::spawn(move || {
            let mut cache = cache_bg.lock();
            let items = Self::scan_monitored_folders(
                &folders,
                include_subfolders,
                show_hidden,
                central_dir.as_deref(),
                Some(&mut *cache),
            );
            drop(cache);

            if gen_bg.load(Ordering::SeqCst) != gen {
                return;
            }
            {
                let mut q = queued_bg.lock();
                let gc = global_duration_cache().read();
                for item in &items {
                    if item.duration_secs.is_none() {
                        let key = (
                            item.video_path.clone(),
                            item.file_size_bytes,
                            item.modified_time_ms,
                        );
                        if !gc.contains_key(&key) && q.insert(key.clone()) {
                            let _ = probe_tx.send(key);
                        }
                    }
                }
            }
            {
                let mut s = state_bg.write();
                s.active_collection_name = Some(col_name);
                s.collection_items = items;
                s.is_scanning = false;
                s.revision = s.revision.wrapping_add(1);
            }
            if let Some(ref cb) = *cb_bg.read() {
                cb();
            }
        });
    }

    pub fn scan_monitored_folders(
        folders: &[PathBuf],
        include_subfolders: bool,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
        mut duration_cache: Option<&mut DurationCacheMap>,
    ) -> Vec<MediaItem> {
        let mut items = Vec::new();
        let mut seen_files: HashSet<PathBuf> = HashSet::new();
        let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

        for folder in folders {
            if !folder.exists() || !folder.is_dir() {
                continue;
            }
            Self::scan_monitored_dir_internal(
                folder,
                include_subfolders,
                show_hidden,
                central_scripts_dir,
                &mut duration_cache,
                &mut seen_files,
                &mut visited_dirs,
                &mut items,
            );
        }

        items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        items
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_monitored_dir_internal(
        dir: &Path,
        include_subfolders: bool,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
        duration_cache: &mut Option<&mut DurationCacheMap>,
        seen_files: &mut HashSet<PathBuf>,
        visited_dirs: &mut HashSet<PathBuf>,
        items: &mut Vec<MediaItem>,
    ) {
        let canon_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(canon_dir) {
            return;
        }

        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                let file_name = entry.file_name().to_string_lossy().to_string();
                if file_name.starts_with('.') && !show_hidden {
                    continue;
                }

                if path.is_dir() {
                    if include_subfolders {
                        Self::scan_monitored_dir_internal(
                            &path,
                            include_subfolders,
                            show_hidden,
                            central_scripts_dir,
                            duration_cache,
                            seen_files,
                            visited_dirs,
                            items,
                        );
                    }
                } else if path.is_file() && is_video_file(&path) {
                    let canon_file = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if seen_files.insert(canon_file) {
                        if let Some(item) = MediaItem::from_video_path_nonblocking(
                            &path,
                            central_scripts_dir,
                            duration_cache.as_deref_mut(),
                        ) {
                            items.push(item);
                        }
                    }
                }
            }
        }
    }

    fn read_directory_internal(&self, dir: &Path) {
        self.scan_generation.fetch_add(1, Ordering::SeqCst);
        let (show_hidden, central_dir) = {
            let s = self.state.read();
            (s.show_hidden, s.central_scripts_dir.clone())
        };
        let (folders, items, error_msg) =
            Self::scan_dir_contents(dir, show_hidden, central_dir.as_deref());

        self.enqueue_missing_durations(&items);
        {
            let mut s = self.state.write();
            s.current_dir = dir.to_path_buf();
            s.folders = folders;
            s.items = items;
            s.error_message = error_msg;
            s.is_scanning = false;
            s.revision = s.revision.wrapping_add(1);
        }

        self.update_watcher(dir);
    }

    fn read_directory_async(&self, dir: &Path) {
        let gen = self.scan_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let dir_buf = dir.to_path_buf();
        let (show_hidden, central_dir) = {
            let mut s = self.state.write();
            s.current_dir = dir_buf.clone();
            s.is_scanning = true;
            s.error_message = None;
            (s.show_hidden, s.central_scripts_dir.clone())
        };
        self.update_watcher(&dir_buf);

        let state_bg = self.state.clone();
        let gen_bg = self.scan_generation.clone();
        let cb_bg = self.on_change.clone();
        let probe_tx = self.probe_tx.clone();
        let queued_bg = self.queued_probes.clone();

        std::thread::spawn(move || {
            let (folders, items, error_msg) =
                Self::scan_dir_contents(&dir_buf, show_hidden, central_dir.as_deref());
            if gen_bg.load(Ordering::SeqCst) != gen {
                return;
            }
            {
                let mut q = queued_bg.lock();
                let gc = global_duration_cache().read();
                for item in &items {
                    if item.duration_secs.is_none() {
                        let key = (
                            item.video_path.clone(),
                            item.file_size_bytes,
                            item.modified_time_ms,
                        );
                        if !gc.contains_key(&key) && q.insert(key.clone()) {
                            let _ = probe_tx.send(key);
                        }
                    }
                }
            }
            {
                let mut s = state_bg.write();
                s.current_dir = dir_buf;
                s.folders = folders;
                s.items = items;
                s.error_message = error_msg;
                s.is_scanning = false;
                s.revision = s.revision.wrapping_add(1);
            }
            if let Some(ref cb) = *cb_bg.read() {
                cb();
            }
        });
    }

    fn scan_dir_contents(
        dir: &Path,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
    ) -> (Vec<FolderItem>, Vec<MediaItem>, Option<String>) {
        let mut folders = Vec::new();
        let mut items = Vec::new();
        let mut error_msg = None;

        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    let file_name = entry.file_name().to_string_lossy().to_string();
                    let is_hidden = file_name.starts_with('.');

                    // Skip hidden files/directories unless show_hidden is true
                    if is_hidden && !show_hidden {
                        continue;
                    }

                    if path.is_dir() {
                        let video_count = Self::count_videos_in_dir(&path, show_hidden);
                        folders.push(FolderItem {
                            name: file_name,
                            path,
                            video_count,
                            is_hidden,
                        });
                    } else if path.is_file() && is_video_file(&path) {
                        if let Some(item) =
                            MediaItem::from_video_path_nonblocking(&path, central_scripts_dir, None)
                        {
                            items.push(item);
                        }
                    }
                }

                folders.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
            }
            Err(e) => {
                error_msg = Some(format!("Cannot open folder '{}': {}", dir.display(), e));
            }
        }

        (folders, items, error_msg)
    }

    fn count_videos_in_dir(dir: &Path, show_hidden: bool) -> Option<usize> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut count = 0;
        for entry in entries.filter_map(|e| e.ok()) {
            let p = entry.path();
            if !show_hidden && entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if p.is_file() && is_video_file(&p) {
                count += 1;
            }
        }
        Some(count)
    }

    #[allow(dead_code)]
    pub fn scan_dir_recursive(
        dir: &Path,
        max_depth: usize,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
    ) -> Vec<MediaItem> {
        let mut results = Vec::new();
        Self::scan_dir_recursive_internal(dir, 0, max_depth, show_hidden, central_scripts_dir, &mut results);
        results.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        results
    }

    #[allow(dead_code)]
    fn scan_dir_recursive_internal(
        dir: &Path,
        current_depth: usize,
        max_depth: usize,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
        results: &mut Vec<MediaItem>,
    ) {
        if current_depth > max_depth {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                let file_name = entry.file_name().to_string_lossy().to_string();
                if file_name.starts_with('.') && !show_hidden {
                    continue;
                }
                if path.is_dir() {
                    Self::scan_dir_recursive_internal(
                        &path,
                        current_depth + 1,
                        max_depth,
                        show_hidden,
                        central_scripts_dir,
                        results,
                    );
                } else if path.is_file() && is_video_file(&path) {
                    if let Some(item) = MediaItem::from_video_path_with_central(&path, central_scripts_dir) {
                        results.push(item);
                    }
                }
            }
        }
    }

    fn reload_dir_into_state(state: &Arc<RwLock<LibraryState>>, dir: &Path) {
        let (show_hidden, central_dir) = {
            let s = state.read();
            (s.show_hidden, s.central_scripts_dir.clone())
        };
        let (folders, items, error_msg) =
            Self::scan_dir_contents(dir, show_hidden, central_dir.as_deref());
        let mut s = state.write();
        if s.current_dir == dir {
            s.folders = folders;
            s.items = items;
            s.error_message = error_msg;
            s.revision = s.revision.wrapping_add(1);
        }
    }

    fn update_watcher(&self, dir: &Path) {
        let state_clone = self.state.clone();
        let current_dir = dir.to_path_buf();
        let cb_clone = self.on_change.clone();

        let mut watcher_guard = self.watcher.lock();
        *watcher_guard = None; // Drop old watcher

        if dir.exists() {
            if let Ok(mut w) = RecommendedWatcher::new(
                move |res: Result<Event, notify::Error>| {
                    if let Ok(event) = res {
                        if event.kind.is_create()
                            || event.kind.is_remove()
                            || event.kind.is_modify()
                        {
                            let cur = state_clone.read().current_dir.clone();
                            if cur == current_dir {
                                Self::reload_dir_into_state(&state_clone, &cur);
                                if let Some(ref cb) = *cb_clone.read() {
                                    cb();
                                }
                            }
                        }
                    }
                },
                notify::Config::default(),
            ) {
                let _ = w.watch(dir, RecursiveMode::NonRecursive);
                *watcher_guard = Some(w);
            }
        }
    }

    /// Discovers all .funscript files in the parent directory and central scripts directory matching this video.
    pub fn discover_funscripts_for_video(
        video_path: &Path,
        central_dir: Option<&Path>,
    ) -> Vec<PathBuf> {
        let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let norm_stem = normalize_media_stem(stem);
        let parent = video_path.parent().unwrap_or(Path::new(""));

        let mut local_scripts = Vec::new();
        if let Ok(entries) = std::fs::read_dir(parent) {
            for entry in entries.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_file() {
                    if let Some(file_name) = p.file_name().and_then(|n| n.to_str()) {
                        if file_name.ends_with(".funscript") {
                            let script_stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                            let is_prefix = file_name.starts_with(stem);
                            let is_norm_match = !norm_stem.is_empty() && {
                                let norm_script = normalize_media_stem(script_stem);
                                !norm_script.is_empty()
                                    && (norm_script == norm_stem
                                        || norm_stem.starts_with(&norm_script)
                                        || norm_script.starts_with(&norm_stem))
                            };

                            if is_prefix || is_norm_match {
                                local_scripts.push(p);
                            }
                        }
                    }
                }
            }
        }

        // Sort so primary <stem>.funscript comes first, then .ai.funscript, then prefix matches, then normalized matches, then alphabetical
        let exact_standard = format!("{}.funscript", stem);
        let ai_standard = format!("{}.ai.funscript", stem);

        local_scripts.sort_by(|a, b| {
            let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or("");

            let a_rank = if a_name == exact_standard {
                0
            } else if a_name == ai_standard {
                1
            } else if a_name.starts_with(stem) {
                2
            } else {
                3
            };

            let b_rank = if b_name == exact_standard {
                0
            } else if b_name == ai_standard {
                1
            } else if b_name.starts_with(stem) {
                2
            } else {
                3
            };

            if a_rank != b_rank {
                a_rank.cmp(&b_rank)
            } else {
                a_name.cmp(b_name)
            }
        });

        let mut central_scripts = Vec::new();
        if let Some(c_dir) = central_dir {
            if c_dir.exists() && c_dir.is_dir() {
                let hash = crate::ai_generator::canonical_video_hash(video_path);
                let target_prefix = format!("{}_{}", stem, hash);
                let exact_central = format!("{}_{}.funscript", stem, hash);
                let ai_central = format!("{}_{}.ai.funscript", stem, hash);

                if let Ok(entries) = std::fs::read_dir(c_dir) {
                    for entry in entries.filter_map(|e| e.ok()) {
                        let p = entry.path();
                        if p.is_file() {
                            if let Some(file_name) = p.file_name().and_then(|n| n.to_str()) {
                                if file_name.ends_with(".funscript")
                                    && (file_name.starts_with(&target_prefix)
                                        || file_name.ends_with(&format!("_{}.funscript", hash))
                                        || file_name.ends_with(&format!("_{}.ai.funscript", hash)))
                                {
                                    central_scripts.push(p);
                                }
                            }
                        }
                    }
                }

                central_scripts.sort_by(|a, b| {
                    let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or("");

                    let a_rank = if a_name == exact_central {
                        0
                    } else if a_name == ai_central {
                        1
                    } else {
                        2
                    };

                    let b_rank = if b_name == exact_central {
                        0
                    } else if b_name == ai_central {
                        1
                    } else {
                        2
                    };

                    if a_rank != b_rank {
                        a_rank.cmp(&b_rank)
                    } else {
                        a_name.cmp(b_name)
                    }
                });
            }
        }

        // Local scripts take priority, followed by central scripts
        let mut all_scripts = local_scripts;
        for c_script in central_scripts {
            if !all_scripts.contains(&c_script) {
                all_scripts.push(c_script);
            }
        }

        all_scripts
    }

    pub fn sort_items(items: &mut [MediaItem], sort_by: SortOption) {
        match sort_by {
            SortOption::NameAsc => {
                items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
            }
            SortOption::NameDesc => {
                items.sort_by(|a, b| b.title.to_lowercase().cmp(&a.title.to_lowercase()));
            }
            SortOption::DateNewest => {
                items.sort_by(|a, b| b.modified_time_ms.cmp(&a.modified_time_ms));
            }
            SortOption::DateOldest => {
                items.sort_by(|a, b| a.modified_time_ms.cmp(&b.modified_time_ms));
            }
            SortOption::DurationLongest => {
                items.sort_by(|a, b| {
                    b.duration_secs
                        .unwrap_or(0.0)
                        .partial_cmp(&a.duration_secs.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            SortOption::DurationShortest => {
                items.sort_by(|a, b| {
                    a.duration_secs
                        .unwrap_or(0.0)
                        .partial_cmp(&b.duration_secs.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            SortOption::SizeLargest => {
                items.sort_by(|a, b| b.file_size_bytes.cmp(&a.file_size_bytes));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sorting_and_media_items() {
        let mut items = vec![
            MediaItem {
                id: "1".into(),
                title: "Bravo".into(),
                video_path: PathBuf::from("/videos/b.mp4"),
                primary_funscript: None,
                edge_funscript: None,
                gush_funscript: None,
                subtitle_path: None,
                file_size_bytes: 1000,
                modified_time_ms: 100,
                duration_secs: Some(30.0),
                available_funscripts: Vec::new(),
                axis_scripts: HashMap::new(),
                is_hidden: false,
            },
            MediaItem {
                id: "2".into(),
                title: "Alpha".into(),
                video_path: PathBuf::from("/videos/a.mp4"),
                primary_funscript: None,
                edge_funscript: None,
                gush_funscript: None,
                subtitle_path: None,
                file_size_bytes: 5000,
                modified_time_ms: 500,
                duration_secs: Some(120.0),
                available_funscripts: Vec::new(),
                axis_scripts: HashMap::new(),
                is_hidden: false,
            },
        ];

        LibraryManager::sort_items(&mut items, SortOption::NameAsc);
        assert_eq!(items[0].title, "Alpha");

        LibraryManager::sort_items(&mut items, SortOption::DateNewest);
        assert_eq!(items[0].title, "Alpha");

        LibraryManager::sort_items(&mut items, SortOption::SizeLargest);
        assert_eq!(items[0].title, "Alpha");

        LibraryManager::sort_items(&mut items, SortOption::DurationShortest);
        assert_eq!(items[0].title, "Bravo");
    }

    #[test]
    fn test_discover_funscripts_for_video() {
        let temp_dir = std::env::temp_dir().join("funsync_test_disc");
        let _ = std::fs::create_dir_all(&temp_dir);
        let vid_path = temp_dir.join("clip1.mp4");
        let _ = std::fs::write(&vid_path, b"dummy");
        let _ = std::fs::write(temp_dir.join("clip1.funscript"), b"{}");
        let _ = std::fs::write(temp_dir.join("clip1.ai.funscript"), b"{}");
        let _ = std::fs::write(temp_dir.join("clip1.edge.funscript"), b"{}");
        let _ = std::fs::write(temp_dir.join("other.funscript"), b"{}");

        let found = LibraryManager::discover_funscripts_for_video(&vid_path, None);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].file_name().unwrap(), "clip1.funscript");
        assert_eq!(found[1].file_name().unwrap(), "clip1.ai.funscript");
        assert_eq!(found[2].file_name().unwrap(), "clip1.edge.funscript");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_central_scripts_discovery() {
        let temp_video_dir = std::env::temp_dir().join("funsync_test_vid_dir");
        let temp_central_dir = std::env::temp_dir().join("funsync_test_central_dir");
        let _ = std::fs::create_dir_all(&temp_video_dir);
        let _ = std::fs::create_dir_all(&temp_central_dir);

        let vid_path = temp_video_dir.join("movie.mp4");
        let _ = std::fs::write(&vid_path, b"dummy");

        // Write a local handcrafted script
        let local_script = temp_video_dir.join("movie.funscript");
        let _ = std::fs::write(&local_script, b"{}");

        // Write an AI script in the central directory with matching hash
        let hash = crate::ai_generator::canonical_video_hash(&vid_path);
        let central_ai_script = temp_central_dir.join(format!("movie_{}.ai.funscript", hash));
        let _ = std::fs::write(&central_ai_script, b"{}");

        // Write an unrelated central script (e.g. from another video)
        let unrelated_script = temp_central_dir.join("unrelated_12345678.ai.funscript");
        let _ = std::fs::write(&unrelated_script, b"{}");

        let found = LibraryManager::discover_funscripts_for_video(&vid_path, Some(&temp_central_dir));
        assert_eq!(found.len(), 2);
        // Local script takes precedence first
        assert_eq!(found[0], local_script);
        // Central script is second
        assert_eq!(found[1], central_ai_script);

        let item = MediaItem::from_video_path_with_central(&vid_path, Some(&temp_central_dir)).unwrap();
        assert_eq!(item.primary_funscript, Some(local_script));
        assert_eq!(item.available_funscripts.len(), 2);

        let _ = std::fs::remove_dir_all(&temp_video_dir);
        let _ = std::fs::remove_dir_all(&temp_central_dir);
    }

    #[test]
    fn test_explorer_navigation() {
        let temp_dir = std::env::temp_dir().join("funsync_test_nav");
        let sub_dir = temp_dir.join("subfolder");
        let _ = std::fs::create_dir_all(&sub_dir);
        let vid1 = temp_dir.join("root_vid.mp4");
        let vid2 = sub_dir.join("sub_vid.mkv");
        let _ = std::fs::write(&vid1, b"dummy");
        let _ = std::fs::write(&vid2, b"dummy");

        let mgr = LibraryManager::new(temp_dir.clone(), false, None);
        let st = mgr.get_state();
        assert_eq!(st.current_dir, temp_dir);
        assert_eq!(st.items.len(), 1);
        assert_eq!(st.items[0].title, "root_vid");
        assert_eq!(st.folders.len(), 1);
        assert_eq!(st.folders[0].name, "subfolder");
        assert_eq!(st.folders[0].video_count, Some(1));

        // Navigate into subfolder
        mgr.navigate_to(sub_dir.clone());
        let st2 = mgr.get_state();
        assert_eq!(st2.current_dir, sub_dir);
        assert_eq!(st2.items.len(), 1);
        assert_eq!(st2.items[0].title, "sub_vid");
        assert_eq!(st2.folders.len(), 0);
        assert!(mgr.can_navigate_back());
        assert!(!mgr.can_navigate_forward());

        // Navigate back
        mgr.navigate_back();
        let st3 = mgr.get_state();
        assert_eq!(st3.current_dir, temp_dir);
        assert!(mgr.can_navigate_forward());

        // Navigate forward
        mgr.navigate_forward();
        let st4 = mgr.get_state();
        assert_eq!(st4.current_dir, sub_dir);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_hidden_files_and_folders() {
        let temp_dir = std::env::temp_dir().join("funsync_test_hidden");
        let hidden_sub = temp_dir.join(".hidden_folder");
        let normal_sub = temp_dir.join("normal_folder");
        let _ = std::fs::create_dir_all(&hidden_sub);
        let _ = std::fs::create_dir_all(&normal_sub);

        let hidden_vid = temp_dir.join(".hidden_video.mp4");
        let normal_vid = temp_dir.join("normal_video.mp4");
        let _ = std::fs::write(&hidden_vid, b"dummy");
        let _ = std::fs::write(&normal_vid, b"dummy");

        // When show_hidden is false
        let mgr = LibraryManager::new(temp_dir.clone(), false, None);
        assert!(!mgr.is_showing_hidden());
        let st = mgr.get_state();
        assert_eq!(st.folders.len(), 1);
        assert_eq!(st.folders[0].name, "normal_folder");
        assert!(!st.folders[0].is_hidden);
        assert_eq!(st.items.len(), 1);
        assert_eq!(st.items[0].title, "normal_video");
        assert!(!st.items[0].is_hidden);

        // When show_hidden is true
        mgr.set_show_hidden(true);
        assert!(mgr.is_showing_hidden());
        let st2 = mgr.get_state();
        assert_eq!(st2.folders.len(), 2);
        assert_eq!(st2.items.len(), 2);
        assert!(st2.folders.iter().any(|f| f.is_hidden && f.name == ".hidden_folder"));
        assert!(st2.items.iter().any(|i| i.is_hidden && i.title == ".hidden_video"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_normalize_media_stem() {
        assert_eq!(normalize_media_stem("Movie.Title.[1080p].[x265]"), "movie title");
        assert_eq!(normalize_media_stem("Sample_Video_(2023)_[4k]"), "sample video");
        assert_eq!(normalize_media_stem("Action-Scene-Remux-HEVC"), "action scene");
    }

    #[test]
    fn test_stem_auto_pairing_tags() {
        let temp_dir = std::env::temp_dir().join("funsync_test_pair_tags");
        let _ = std::fs::create_dir_all(&temp_dir);

        let vid = temp_dir.join("Super_Clip_[1080p]_[x265].mp4");
        let script = temp_dir.join("Super_Clip.funscript");
        let _ = std::fs::write(&vid, b"dummy");
        let _ = std::fs::write(&script, b"{}");

        let found = LibraryManager::discover_funscripts_for_video(&vid, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0], script);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_multi_axis_companion_scripts_discovery() {
        let temp_dir = std::env::temp_dir().join("funsync_test_multi_axis");
        let _ = std::fs::create_dir_all(&temp_dir);

        let vid = temp_dir.join("Cosmic_Journey.mp4");
        let primary = temp_dir.join("Cosmic_Journey.funscript");
        let roll = temp_dir.join("Cosmic_Journey.roll.funscript");
        let pitch = temp_dir.join("Cosmic_Journey.pitch.funscript");
        let _ = std::fs::write(&vid, b"dummy video");
        let _ = std::fs::write(&primary, b"{\"version\":\"1.0\",\"actions\":[]}");
        let _ = std::fs::write(&roll, b"{\"version\":\"1.0\",\"actions\":[]}");
        let _ = std::fs::write(&pitch, b"{\"version\":\"1.0\",\"actions\":[]}");

        let item = MediaItem::from_video_path_with_central(&vid, None).expect("Item should be discovered");
        assert_eq!(item.primary_funscript, Some(primary));
        assert!(item.axis_scripts.contains_key("roll"));
        assert!(item.axis_scripts.contains_key("pitch"));
        assert_eq!(item.axis_scripts.get("roll"), Some(&roll));
        assert_eq!(item.axis_scripts.get("pitch"), Some(&pitch));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_monitored_collection_scan_subfolders_and_refresh() {
        let temp_root = std::env::temp_dir().join("funsync_test_monitored_col");
        let _ = std::fs::remove_dir_all(&temp_root);
        let dir_a = temp_root.join("folder_a");
        let dir_a_sub = dir_a.join("nested");
        let dir_a_hidden_sub = dir_a.join(".hidden_sub");
        let dir_b = temp_root.join("folder_b");
        let missing_dir = temp_root.join("does_not_exist");

        std::fs::create_dir_all(&dir_a_sub).unwrap();
        std::fs::create_dir_all(&dir_a_hidden_sub).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        let vid_a1 = dir_a.join("alpha.mp4");
        let vid_a_sub = dir_a_sub.join("beta_nested.mkv");
        let vid_a_hidden = dir_a_hidden_sub.join("secret.mp4");
        let vid_b1 = dir_b.join("gamma.webm");
        let non_vid = dir_a.join("readme.txt");

        std::fs::write(&vid_a1, b"dummy").unwrap();
        std::fs::write(&vid_a_sub, b"dummy").unwrap();
        std::fs::write(&vid_a_hidden, b"dummy").unwrap();
        std::fs::write(&vid_b1, b"dummy").unwrap();
        std::fs::write(&non_vid, b"not a video").unwrap();

        let mgr = LibraryManager::new(dir_a.clone(), false, None);
        let folders = vec![dir_a.clone(), dir_b.clone(), dir_a_sub.clone(), missing_dir];

        // 1. Subfolders = true (also deduplicates overlapping dir_a + dir_a_sub, skips hidden)
        mgr.load_monitored_collection(Some("All"), &folders, true);
        let st1 = mgr.get_state();
        assert_eq!(st1.active_collection_name.as_deref(), Some("All"));
        let titles1: Vec<String> = st1.collection_items.iter().map(|i| i.title.clone()).collect();
        assert_eq!(titles1, vec!["alpha", "beta_nested", "gamma"]);

        // 2. Subfolders = false (only direct children of dir_a, dir_b, dir_a_sub)
        let folders_no_overlap = vec![dir_a.clone(), dir_b.clone()];
        mgr.load_monitored_collection(Some("All"), &folders_no_overlap, false);
        let st2 = mgr.get_state();
        let titles2: Vec<String> = st2.collection_items.iter().map(|i| i.title.clone()).collect();
        assert_eq!(titles2, vec!["alpha", "gamma"]);

        // 3. Add a new video and remove an old one, then reopen/refresh collection
        let vid_new = dir_a_sub.join("delta_new.mp4");
        std::fs::write(&vid_new, b"dummy").unwrap();
        std::fs::remove_file(&vid_b1).unwrap();

        mgr.load_monitored_collection(Some("All"), &folders_no_overlap, true);
        let st3 = mgr.get_state();
        let titles3: Vec<String> = st3.collection_items.iter().map(|i| i.title.clone()).collect();
        assert_eq!(titles3, vec!["alpha", "beta_nested", "delta_new"]);

        // 4. Clearing active collection
        mgr.load_monitored_collection(None, &[], false);
        let st4 = mgr.get_state();
        assert!(st4.active_collection_name.is_none());
        assert!(st4.collection_items.is_empty());

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn test_audio_formats_supported() {
        for ext in ["mp3", "flac", "wav", "ogg", "m4a", "opus", "aac"] {
            let p = PathBuf::from(format!("track.{}", ext));
            assert!(is_audio_file(&p), "{} should be detected as audio", ext);
            assert!(is_media_file(&p), "{} should be detected as playable media", ext);
            assert!(is_video_file(&p), "{} should be accepted by directory scan", ext);
        }
        assert!(!is_audio_file(Path::new("video.mp4")));
        assert!(is_media_file(Path::new("video.mp4")));
        assert!(!is_media_file(Path::new("readme.txt")));
    }

    #[test]
    fn test_async_navigation_and_cached_resolve() {
        let temp_dir = std::env::temp_dir().join(format!("funsync_test_async_lib_{}", std::process::id()));
        let sub_dir = temp_dir.join("audio_set");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&sub_dir);
        let song = sub_dir.join("groove.mp3");
        std::fs::write(&song, b"audio").unwrap();

        let mgr = LibraryManager::new(temp_dir.clone(), false, None);
        let rev0 = mgr.get_state().revision;
        mgr.navigate_to_async(sub_dir.clone());

        for _ in 0..50 {
            let st = mgr.get_state();
            if !st.is_scanning && st.revision > rev0 && !st.items.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let st = mgr.get_state();
        assert!(!st.is_scanning);
        assert_eq!(st.current_dir, sub_dir);
        assert_eq!(st.items.len(), 1);
        assert_eq!(st.items[0].title, "groove");

        let resolved = mgr.resolve_media_item_cached(&song);
        assert!(resolved.is_some());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
