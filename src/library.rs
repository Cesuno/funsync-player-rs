use crate::config::SortOption;
use crate::funscript::Funscript;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

pub fn cmp_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a
            .bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.bytes().map(|c| c.to_ascii_lowercase()));
    }
    a.chars()
        .flat_map(|c| c.to_lowercase())
        .cmp(b.chars().flat_map(|c| c.to_lowercase()))
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            SUPPORTED_AUDIO_EXTENSIONS
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
        .unwrap_or(false)
}

pub fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            SUPPORTED_VIDEO_EXTENSIONS
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
                || SUPPORTED_AUDIO_EXTENSIONS
                    .iter()
                    .any(|s| ext.eq_ignore_ascii_case(s))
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
            let mut candidates = vec![
                PathBuf::from("ffprobe"),
                PathBuf::from("/run/current-system/sw/bin/ffprobe"),
            ];
            if let Ok(user) = std::env::var("USER") {
                candidates.push(PathBuf::from(format!(
                    "/etc/profiles/per-user/{user}/bin/ffprobe"
                )));
            }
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

#[derive(Default)]
struct DirectoryIndex {
    folders: Vec<FolderItem>,
    video_paths: Vec<PathBuf>,
    file_names: HashSet<String>,
    funscripts: Vec<(PathBuf, String, String)>,
    subtitles: HashMap<String, PathBuf>,
}

impl DirectoryIndex {
    fn scan_folder(dir: &Path, show_hidden: bool) -> Result<Self, std::io::Error> {
        Self::scan_internal(dir, show_hidden, true)
    }

    fn scan_auxiliary_files(dir: &Path) -> Self {
        Self::scan_internal(dir, true, false).unwrap_or_default()
    }

    fn scan_internal(
        dir: &Path,
        show_hidden: bool,
        collect_folders_and_videos: bool,
    ) -> Result<Self, std::io::Error> {
        let mut idx = Self::default();
        for entry in std::fs::read_dir(dir)?.filter_map(|e| e.ok()) {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().to_string();
            let is_hidden = file_name.starts_with('.');
            let ft = entry.file_type().ok();
            let is_dir = ft
                .as_ref()
                .map(|t| t.is_dir() || (t.is_symlink() && path.is_dir()))
                .unwrap_or_else(|| path.is_dir());

            if is_dir {
                if collect_folders_and_videos && !(is_hidden && !show_hidden) {
                    idx.folders.push(FolderItem {
                        name: file_name,
                        path,
                        video_count: None,
                        is_hidden,
                    });
                }
                continue;
            }

            let is_file = ft
                .as_ref()
                .map(|t| t.is_file() || (t.is_symlink() && path.is_file()))
                .unwrap_or_else(|| path.is_file());
            if !is_file {
                continue;
            }

            if collect_folders_and_videos && !(is_hidden && !show_hidden) && is_video_file(&path) {
                idx.video_paths.push(path.clone());
            }

            if file_name.ends_with(".funscript") {
                let script_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let norm_script = normalize_media_stem(script_stem);
                idx.funscripts.push((path, file_name.clone(), norm_script));
            } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("srt") {
                    if let Some(s_stem) = path.file_stem().and_then(|s| s.to_str()) {
                        idx.subtitles.insert(s_stem.to_string(), path);
                    }
                } else if ext.eq_ignore_ascii_case("vtt") {
                    if let Some(s_stem) = path.file_stem().and_then(|s| s.to_str()) {
                        idx.subtitles.entry(s_stem.to_string()).or_insert(path);
                    }
                }
            }

            idx.file_names.insert(file_name);
        }

        if collect_folders_and_videos {
            idx.folders.sort_by(|a, b| cmp_ignore_case(&a.name, &b.name));
        }

        Ok(idx)
    }
}

fn extract_central_hashes(file_name: &str) -> Vec<String> {
    let bytes = file_name.as_bytes();
    let mut hashes = Vec::new();
    if bytes.len() < 10 {
        return hashes;
    }
    for i in 0..=bytes.len() - 10 {
        if bytes[i] == b'_'
            && bytes[i + 9] == b'.'
            && bytes[i + 1..i + 9].iter().all(|b| b.is_ascii_hexdigit())
        {
            if let Ok(s) = std::str::from_utf8(&bytes[i + 1..i + 9]) {
                hashes.push(s.to_ascii_lowercase());
            }
        }
    }
    hashes
}

struct CentralScriptsIndex {
    by_hash: HashMap<String, Vec<(PathBuf, String)>>,
}

impl CentralScriptsIndex {
    fn scan(c_dir: &Path) -> Option<Self> {
        let entries = std::fs::read_dir(c_dir).ok()?;
        let mut by_hash: HashMap<String, Vec<(PathBuf, String)>> = HashMap::new();
        for entry in entries.filter_map(|e| e.ok()) {
            let p = entry.path();
            let ft = entry.file_type().ok();
            let is_file = ft
                .as_ref()
                .map(|t| t.is_file() || (t.is_symlink() && p.is_file()))
                .unwrap_or_else(|| p.is_file());
            if !is_file {
                continue;
            }
            if let Some(file_name) = p.file_name().and_then(|n| n.to_str()) {
                if file_name.ends_with(".funscript") {
                    let hashes = extract_central_hashes(file_name);
                    if !hashes.is_empty() {
                        let name_owned = file_name.to_string();
                        for h in hashes {
                            by_hash
                                .entry(h)
                                .or_default()
                                .push((p.clone(), name_owned.clone()));
                        }
                    }
                }
            }
        }
        if by_hash.is_empty() {
            None
        } else {
            Some(Self { by_hash })
        }
    }

    fn matching_scripts(&self, video_path: &Path, stem: &str) -> Vec<PathBuf> {
        let primary_hash = crate::ai_generator::canonical_video_hash(video_path);
        let legacy_hash = crate::ai_generator::legacy_default_video_hash(video_path);
        let mut candidates: Vec<(u8, &str, PathBuf)> = Vec::new();
        let mut seen: HashSet<&Path> = HashSet::new();

        let mut collect_for_hash = |hash: &str, rank_base: u8| {
            let Some(entries) = self.by_hash.get(hash) else {
                return;
            };
            let target_prefix = format!("{}_{}", stem, hash);
            let exact_central = format!("{}_{}.funscript", stem, hash);
            let ai_central = format!("{}_{}.ai.funscript", stem, hash);
            let suffix_plain = format!("_{}.funscript", hash);
            let suffix_ai = format!("_{}.ai.funscript", hash);

            for (p, file_name) in entries {
                if (file_name.starts_with(&target_prefix)
                    || file_name.ends_with(&suffix_plain)
                    || file_name.ends_with(&suffix_ai))
                    && seen.insert(p.as_path())
                {
                    let rank = if file_name == &exact_central {
                        rank_base
                    } else if file_name == &ai_central {
                        rank_base + 1
                    } else {
                        rank_base + 2
                    };
                    candidates.push((rank, file_name.as_str(), p.clone()));
                }
            }
        };

        collect_for_hash(&primary_hash, 0);
        if legacy_hash != primary_hash {
            collect_for_hash(&legacy_hash, 3);
        }

        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        candidates.into_iter().map(|(_, _, p)| p).collect()
    }
}

fn discover_funscripts_with_indices(
    video_path: &Path,
    stem: &str,
    dir_idx: &DirectoryIndex,
    central_idx: Option<&CentralScriptsIndex>,
) -> Vec<PathBuf> {
    let norm_stem = normalize_media_stem(stem);
    let exact_standard = format!("{}.funscript", stem);
    let ai_standard = format!("{}.ai.funscript", stem);

    let mut local_ranked: Vec<(u8, &str, PathBuf)> = Vec::new();
    for (p, file_name, norm_script) in &dir_idx.funscripts {
        let is_prefix = file_name.starts_with(stem);
        let is_norm_match = !norm_stem.is_empty()
            && !norm_script.is_empty()
            && (norm_script == &norm_stem
                || norm_stem.starts_with(norm_script.as_str())
                || norm_script.starts_with(norm_stem.as_str()));
        if is_prefix || is_norm_match {
            let rank = if file_name == &exact_standard {
                0
            } else if file_name == &ai_standard {
                1
            } else if is_prefix {
                2
            } else {
                3
            };
            local_ranked.push((rank, file_name.as_str(), p.clone()));
        }
    }

    local_ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut all_scripts: Vec<PathBuf> = local_ranked.into_iter().map(|(_, _, p)| p).collect();

    if let Some(c_idx) = central_idx {
        for c_script in c_idx.matching_scripts(video_path, stem) {
            if !all_scripts.contains(&c_script) {
                all_scripts.push(c_script);
            }
        }
    }

    all_scripts
}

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
        let parent = path.parent().unwrap_or(Path::new(""));
        let dir_idx = DirectoryIndex::scan_auxiliary_files(parent);
        let central_idx = central_dir.and_then(CentralScriptsIndex::scan);
        let snapshot_ref = duration_cache.as_deref();
        let (item, newly_probed) = Self::from_video_path_indexed(
            path,
            &dir_idx,
            central_idx.as_ref(),
            snapshot_ref,
            allow_sync_probe,
        )?;
        if let (Some(c), Some(probed)) = (duration_cache, newly_probed) {
            c.insert(
                (path.to_path_buf(), item.file_size_bytes, item.modified_time_ms),
                probed,
            );
        }
        Some(item)
    }

    fn from_video_path_indexed(
        path: &Path,
        dir_idx: &DirectoryIndex,
        central_idx: Option<&CentralScriptsIndex>,
        duration_snapshot: Option<&DurationCacheMap>,
        allow_sync_probe: bool,
    ) -> Option<(Self, Option<Option<f64>>)> {
        let metadata = std::fs::metadata(path).ok()?;
        let file_size = metadata.len();
        let modified_time_ms = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let parent = path.parent().unwrap_or(Path::new(""));

        let available = discover_funscripts_with_indices(path, stem, dir_idx, central_idx);

        let primary_name = format!("{}.funscript", stem);
        let primary = if dir_idx.file_names.contains(&primary_name) {
            Some(parent.join(&primary_name))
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

        let edge_name = format!("{}.edge.funscript", stem);
        let edge = if dir_idx.file_names.contains(&edge_name) {
            Some(parent.join(&edge_name))
        } else {
            available
                .iter()
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .ends_with(".edge.funscript")
                })
                .cloned()
        };

        let gush_name = format!("{}.gush.funscript", stem);
        let gush = if dir_idx.file_names.contains(&gush_name) {
            Some(parent.join(&gush_name))
        } else {
            available
                .iter()
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .ends_with(".gush.funscript")
                })
                .cloned()
        };

        // Discover companion multi-axis scripts (F-21)
        let mut axis_scripts = HashMap::new();
        let recognized_axes = ["surge", "sway", "pitch", "roll", "twist", "yaw", "suction", "pump"];
        for axis in &recognized_axes {
            let axis_name = format!("{}.{}.funscript", stem, axis);
            let axis_suffix = format!(".{}.funscript", axis);
            if dir_idx.file_names.contains(&axis_name) {
                axis_scripts.insert((*axis).to_string(), parent.join(axis_name));
            } else if let Some(found) = available.iter().find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .contains(&axis_suffix)
            }) {
                axis_scripts.insert((*axis).to_string(), found.clone());
            }
        }

        let sub = dir_idx.subtitles.get(stem).cloned();

        let key = (path.to_path_buf(), file_size, modified_time_ms);
        let mut newly_probed = None;
        let mut lookup_duration = || {
            if let Some(c) = duration_snapshot {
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
            newly_probed = Some(probed);
            probed
        };

        let duration_secs = if let Some(ref p_path) = primary {
            Funscript::load_from_file(p_path)
                .ok()
                .map(|s| s.duration_ms() as f64 / 1000.0)
                .or_else(&mut lookup_duration)
        } else {
            lookup_duration()
        };

        let is_hidden = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.starts_with('.'))
            .unwrap_or(false);

        Some((
            MediaItem {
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
            },
            newly_probed,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPlace {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

pub fn sandbox_root() -> Option<PathBuf> {
    let raw = std::env::var_os("FUNSYNC_SANDBOX_ROOT").filter(|v| !v.is_empty())?;
    let p = PathBuf::from(raw);
    Some(std::fs::canonicalize(&p).unwrap_or(p))
}

pub fn is_path_allowed_in_sandbox(path: &Path) -> bool {
    let Some(root) = sandbox_root() else {
        return true;
    };
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved.starts_with(&root)
}

pub fn get_system_places() -> Vec<SystemPlace> {
    if let Some(root) = sandbox_root() {
        let mut places = Vec::new();
        if let Some(user_dirs) = directories::UserDirs::new() {
            let candidates = [
                ("Home", "user-home-symbolic", Some(user_dirs.home_dir())),
                ("Videos", "folder-videos-symbolic", user_dirs.video_dir()),
                ("Downloads", "folder-download-symbolic", user_dirs.download_dir()),
                ("Documents", "folder-documents-symbolic", user_dirs.document_dir()),
            ];
            for (name, icon, dir_opt) in candidates {
                if let Some(dir) = dir_opt {
                    if dir.exists() && is_path_allowed_in_sandbox(dir) {
                        places.push(SystemPlace {
                            name: name.to_string(),
                            icon,
                            path: dir.to_path_buf(),
                        });
                    }
                }
            }
        }
        places.push(SystemPlace {
            name: "Sandbox Root".to_string(),
            icon: "drive-harddisk-symbolic",
            path: root,
        });
        return places;
    }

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
            icon: "user-home-symbolic",
            path: user_dirs.home_dir().to_path_buf(),
        });
        if let Some(vids) = user_dirs.video_dir() {
            if vids.exists() {
                places.push(SystemPlace {
                    name: "Videos".to_string(),
                    icon: "folder-videos-symbolic",
                    path: vids.to_path_buf(),
                });
            }
        }
        if let Some(downloads) = user_dirs.download_dir() {
            if downloads.exists() {
                places.push(SystemPlace {
                    name: "Downloads".to_string(),
                    icon: "folder-download-symbolic",
                    path: downloads.to_path_buf(),
                });
            }
        }
        if let Some(docs) = user_dirs.document_dir() {
            if docs.exists() {
                places.push(SystemPlace {
                    name: "Documents".to_string(),
                    icon: "folder-documents-symbolic",
                    path: docs.to_path_buf(),
                });
            }
        }
    }

    places.push(SystemPlace {
        name: "Root Filesystem".to_string(),
        icon: "drive-harddisk-symbolic",
        path: PathBuf::from("/"),
    });

    *guard = Some((Instant::now(), places.clone()));
    places
}

pub fn get_mounted_drives() -> Vec<SystemPlace> {
    if sandbox_root().is_some() {
        return Vec::new();
    }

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
                                icon: "drive-harddisk-symbolic",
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

type ResolvedItemsCache = HashMap<PathBuf, (u64, u64, Option<PathBuf>, MediaItem)>;
type WatcherTrigger = (parking_lot::Mutex<Option<(Instant, PathBuf)>>, parking_lot::Condvar);
type LibraryChangeCallback = Arc<RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>;

pub struct LibraryManager {
    state: Arc<RwLock<LibraryState>>,
    watcher: Arc<parking_lot::Mutex<Option<RecommendedWatcher>>>,
    watcher_trigger: Arc<WatcherTrigger>,
    duration_cache: Arc<parking_lot::Mutex<DurationCacheMap>>,
    resolved_items_cache: Arc<parking_lot::Mutex<ResolvedItemsCache>>,
    on_change: LibraryChangeCallback,
    scan_generation: Arc<AtomicU64>,
    probe_tx: mpsc::Sender<(PathBuf, u64, u64)>,
    queued_probes: Arc<parking_lot::Mutex<HashSet<(PathBuf, u64, u64)>>>,
    shutdown: Arc<AtomicBool>,
}

impl Drop for LibraryManager {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.watcher_trigger.1.notify_all();
    }
}

impl LibraryManager {
    #[allow(dead_code)]
    pub fn new(
        initial_dir: PathBuf,
        show_hidden: bool,
        central_scripts_dir: Option<PathBuf>,
    ) -> Arc<Self> {
        Self::new_inner(initial_dir, show_hidden, central_scripts_dir, true)
    }

    pub fn new_async(
        initial_dir: PathBuf,
        show_hidden: bool,
        central_scripts_dir: Option<PathBuf>,
    ) -> Arc<Self> {
        Self::new_inner(initial_dir, show_hidden, central_scripts_dir, false)
    }

    fn new_inner(
        initial_dir: PathBuf,
        show_hidden: bool,
        central_scripts_dir: Option<PathBuf>,
        sync_initial_scan: bool,
    ) -> Arc<Self> {
        let resolved_dir = if initial_dir.exists()
            && initial_dir.is_dir()
            && is_path_allowed_in_sandbox(&initial_dir)
        {
            initial_dir
        } else if let Some(root) = sandbox_root() {
            root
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
            is_scanning: !sync_initial_scan,
            revision: 0,
        }));

        let watcher = Arc::new(parking_lot::Mutex::new(None));
        let watcher_trigger: Arc<WatcherTrigger> =
            Arc::new((parking_lot::Mutex::new(None), parking_lot::Condvar::new()));
        let duration_cache = Arc::new(parking_lot::Mutex::new(HashMap::new()));
        let resolved_items_cache = Arc::new(parking_lot::Mutex::new(HashMap::new()));
        let on_change: LibraryChangeCallback = Arc::new(RwLock::new(None));
        let scan_generation = Arc::new(AtomicU64::new(0));
        let (probe_tx, probe_rx) = mpsc::channel::<(PathBuf, u64, u64)>();
        let queued_probes: Arc<parking_lot::Mutex<HashSet<(PathBuf, u64, u64)>>> =
            Arc::new(parking_lot::Mutex::new(HashSet::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        // Background ffprobe worker: probes durations lazily off the UI/scan threads and batches callbacks.
        {
            let state_bg = state.clone();
            let cache_bg = duration_cache.clone();
            let cb_bg = on_change.clone();
            let queued_bg = queued_probes.clone();
            let shutdown_bg = shutdown.clone();
            std::thread::Builder::new()
                .name("library-ffprobe".into())
                .spawn(move || {
                    let mut pending_updates: Vec<(PathBuf, f64)> = Vec::new();
                    let mut last_flush = Instant::now();

                    let flush_updates = |updates: &mut Vec<(PathBuf, f64)>| {
                        if updates.is_empty() {
                            return;
                        }
                        let mut changed = false;
                        {
                            let mut s = state_bg.write();
                            for (path, d) in updates.drain(..) {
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
                    };

                    loop {
                        if shutdown_bg.load(Ordering::Acquire) {
                            break;
                        }
                        let next_item = if pending_updates.is_empty() {
                            match probe_rx.recv() {
                                Ok(item) => Some(item),
                                Err(_) => break,
                            }
                        } else {
                            let remaining =
                                Duration::from_millis(250).saturating_sub(last_flush.elapsed());
                            match probe_rx.recv_timeout(remaining) {
                                Ok(item) => Some(item),
                                Err(mpsc::RecvTimeoutError::Timeout) => None,
                                Err(mpsc::RecvTimeoutError::Disconnected) => {
                                    flush_updates(&mut pending_updates);
                                    break;
                                }
                            }
                        };

                        if shutdown_bg.load(Ordering::Acquire) {
                            break;
                        }

                        let mut timed_out = true;
                        if let Some((path, size, mtime)) = next_item {
                            timed_out = false;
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
                                if pending_updates.is_empty() {
                                    last_flush = Instant::now();
                                }
                                pending_updates.push((path, d));
                            }
                        }

                        if !pending_updates.is_empty()
                            && (timed_out
                                || pending_updates.len() >= 10
                                || last_flush.elapsed() >= Duration::from_millis(250))
                        {
                            flush_updates(&mut pending_updates);
                            last_flush = Instant::now();
                        }
                    }
                })
                .ok();
        }

        // Background debounced filesystem watcher reloader (~250ms coalesce).
        {
            let state_bg = state.clone();
            let trigger_bg = watcher_trigger.clone();
            let cache_bg = duration_cache.clone();
            let resolved_bg = resolved_items_cache.clone();
            let cb_bg = on_change.clone();
            let probe_tx_bg = probe_tx.clone();
            let queued_bg = queued_probes.clone();
            let shutdown_bg = shutdown.clone();
            std::thread::Builder::new()
                .name("library-watcher-debounce".into())
                .spawn(move || {
                    loop {
                        let target_dir = {
                            let (lock, cvar) = &*trigger_bg;
                            let mut guard = lock.lock();
                            loop {
                                if shutdown_bg.load(Ordering::Acquire) {
                                    return;
                                }
                                match guard.as_ref().map(|(d, _)| *d) {
                                    None => cvar.wait(&mut guard),
                                    Some(deadline) => {
                                        let now = Instant::now();
                                        if deadline <= now {
                                            break guard.take().map(|(_, p)| p);
                                        }
                                        cvar.wait_until(&mut guard, deadline);
                                    }
                                }
                            }
                        };

                        let Some(dir) = target_dir else {
                            continue;
                        };
                        let (cur, show_hidden, central_dir) = {
                            let s = state_bg.read();
                            (
                                s.current_dir.clone(),
                                s.show_hidden,
                                s.central_scripts_dir.clone(),
                            )
                        };
                        if cur != dir {
                            continue;
                        }
                        resolved_bg.lock().clear();
                        let dur_snap = cache_bg.lock().clone();
                        let (folders, items, error_msg) = Self::scan_dir_contents(
                            &cur,
                            show_hidden,
                            central_dir.as_deref(),
                            Some(&dur_snap),
                        );
                        Self::enqueue_missing_durations_shared(&items, &probe_tx_bg, &queued_bg);
                        {
                            let mut s = state_bg.write();
                            if s.current_dir != cur {
                                continue;
                            }
                            s.folders = folders;
                            s.items = items;
                            s.error_message = error_msg;
                            s.revision = s.revision.wrapping_add(1);
                        }
                        if let Some(ref cb) = *cb_bg.read() {
                            cb();
                        }
                    }
                })
                .ok();
        }

        let mgr = Arc::new(Self {
            state: state.clone(),
            watcher: watcher.clone(),
            watcher_trigger,
            duration_cache,
            resolved_items_cache,
            on_change,
            scan_generation,
            probe_tx,
            queued_probes,
            shutdown,
        });

        if sync_initial_scan {
            mgr.read_directory_internal(&resolved_dir);
        } else {
            mgr.read_directory_async(&resolved_dir);
        }

        mgr
    }

    pub fn set_change_callback<F: Fn() + Send + Sync + 'static>(&self, cb: F) {
        *self.on_change.write() = Some(Arc::new(cb));
    }

    fn enqueue_missing_durations_shared(
        items: &[MediaItem],
        probe_tx: &mpsc::Sender<(PathBuf, u64, u64)>,
        queued_probes: &parking_lot::Mutex<HashSet<(PathBuf, u64, u64)>>,
    ) {
        let mut queued = queued_probes.lock();
        let global_cache = global_duration_cache().read();
        for item in items {
            if item.duration_secs.is_none() {
                let key = (
                    item.video_path.clone(),
                    item.file_size_bytes,
                    item.modified_time_ms,
                );
                if !global_cache.contains_key(&key) && queued.insert(key.clone()) {
                    let _ = probe_tx.send(key);
                }
            }
        }
    }

    fn enqueue_missing_durations(&self, items: &[MediaItem]) {
        Self::enqueue_missing_durations_shared(items, &self.probe_tx, &self.queued_probes);
    }

    pub fn resolve_media_item_cached(&self, path: &Path) -> Option<MediaItem> {
        let central_dir = {
            let s = self.state.read();
            if let Some(found) = s.items.iter().find(|i| i.video_path == path) {
                return Some(found.clone());
            }
            if let Some(found) = s.collection_items.iter().find(|i| i.video_path == path) {
                return Some(found.clone());
            }
            s.central_scripts_dir.clone()
        };

        let meta = std::fs::metadata(path).ok()?;
        let size = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        {
            let mut cache = self.resolved_items_cache.lock();
            if let Some((c_size, c_mtime, c_central, item)) = cache.get_mut(path) {
                if *c_size == size && *c_mtime == mtime_ms && *c_central == central_dir {
                    if item.duration_secs.is_none() {
                        let key = (path.to_path_buf(), size, mtime_ms);
                        if let Some(Some(d)) = global_duration_cache().read().get(&key).copied() {
                            item.duration_secs = Some(d);
                        }
                    }
                    return Some(item.clone());
                }
            }
        }

        let item = MediaItem::from_video_path_nonblocking(path, central_dir.as_deref(), None)?;
        {
            let mut cache = self.resolved_items_cache.lock();
            if cache.len() >= 2048 {
                cache.clear();
            }
            cache.insert(
                path.to_path_buf(),
                (size, mtime_ms, central_dir, item.clone()),
            );
        }
        Self::enqueue_missing_durations_shared(
            std::slice::from_ref(&item),
            &self.probe_tx,
            &self.queued_probes,
        );
        Some(item)
    }

    pub fn set_central_scripts_dir(&self, dir: PathBuf) {
        self.resolved_items_cache.lock().clear();
        self.state.write().central_scripts_dir = Some(dir);
        self.refresh_async();
    }

    #[allow(dead_code)]
    pub fn set_show_hidden(&self, show_hidden: bool) {
        self.resolved_items_cache.lock().clear();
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
        self.state
            .read()
            .current_dir
            .parent()
            .is_some_and(is_path_allowed_in_sandbox)
    }

    #[cfg(test)]
    pub fn navigate_to(&self, target: PathBuf) {
        if !target.exists() || !target.is_dir() || !is_path_allowed_in_sandbox(&target) {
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
        if !target.exists() || !target.is_dir() || !is_path_allowed_in_sandbox(&target) {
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
            if parent_buf != current && is_path_allowed_in_sandbox(&parent_buf) {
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
        self.resolved_items_cache.lock().clear();
        self.state.write().show_hidden = show_hidden;
        self.refresh_async();
    }

    #[allow(dead_code)]
    pub fn refresh(&self) {
        self.resolved_items_cache.lock().clear();
        let cur = self.state.read().current_dir.clone();
        self.read_directory_internal(&cur);
    }

    pub fn refresh_async(&self) {
        self.resolved_items_cache.lock().clear();
        let cur = self.state.read().current_dir.clone();
        self.read_directory_async(&cur);
    }

    #[allow(dead_code)]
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
        let dur_snap = self.duration_cache.lock().clone();
        let items = Self::scan_monitored_folders(
            folders,
            include_subfolders,
            show_hidden,
            central_dir.as_deref(),
            Some(&dur_snap),
        );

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
            if s.active_collection_name.as_deref() != Some(col_name.as_str()) {
                s.collection_items.clear();
                s.revision = s.revision.wrapping_add(1);
            }
            s.active_collection_name = Some(col_name.clone());
            s.is_scanning = true;
            (s.show_hidden, s.central_scripts_dir.clone())
        };
        let dur_snap = self.duration_cache.lock().clone();

        let state_bg = self.state.clone();
        let gen_bg = self.scan_generation.clone();
        let cb_bg = self.on_change.clone();
        let probe_tx = self.probe_tx.clone();
        let queued_bg = self.queued_probes.clone();

        std::thread::Builder::new()
            .name("library-collection-scan".into())
            .spawn(move || {
                let items = Self::scan_monitored_folders(
                    &folders,
                    include_subfolders,
                    show_hidden,
                    central_dir.as_deref(),
                    Some(&dur_snap),
                );

                if gen_bg.load(Ordering::SeqCst) != gen {
                    return;
                }
                Self::enqueue_missing_durations_shared(&items, &probe_tx, &queued_bg);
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
            })
            .ok();
    }

    pub fn scan_monitored_folders(
        folders: &[PathBuf],
        include_subfolders: bool,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
        duration_snapshot: Option<&DurationCacheMap>,
    ) -> Vec<MediaItem> {
        let mut items = Vec::new();
        let mut seen_files: HashSet<PathBuf> = HashSet::new();
        let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
        let central_idx = central_scripts_dir.and_then(CentralScriptsIndex::scan);

        for folder in folders {
            if !folder.exists() || !folder.is_dir() {
                continue;
            }
            Self::scan_monitored_dir_internal(
                folder,
                include_subfolders,
                show_hidden,
                central_idx.as_ref(),
                duration_snapshot,
                &mut seen_files,
                &mut visited_dirs,
                &mut items,
            );
        }

        items.sort_by(|a, b| cmp_ignore_case(&a.title, &b.title));
        items
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_monitored_dir_internal(
        dir: &Path,
        include_subfolders: bool,
        show_hidden: bool,
        central_idx: Option<&CentralScriptsIndex>,
        duration_snapshot: Option<&DurationCacheMap>,
        seen_files: &mut HashSet<PathBuf>,
        visited_dirs: &mut HashSet<PathBuf>,
        items: &mut Vec<MediaItem>,
    ) {
        let canon_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(canon_dir) {
            return;
        }

        let Ok(dir_idx) = DirectoryIndex::scan_folder(dir, show_hidden) else {
            return;
        };

        for path in &dir_idx.video_paths {
            let canon_file = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            if seen_files.insert(canon_file) {
                if let Some((item, _)) = MediaItem::from_video_path_indexed(
                    path,
                    &dir_idx,
                    central_idx,
                    duration_snapshot,
                    false,
                ) {
                    items.push(item);
                }
            }
        }

        if include_subfolders {
            for folder in &dir_idx.folders {
                Self::scan_monitored_dir_internal(
                    &folder.path,
                    include_subfolders,
                    show_hidden,
                    central_idx,
                    duration_snapshot,
                    seen_files,
                    visited_dirs,
                    items,
                );
            }
        }
    }

    fn read_directory_internal(&self, dir: &Path) {
        self.scan_generation.fetch_add(1, Ordering::SeqCst);
        let (show_hidden, central_dir) = {
            let s = self.state.read();
            (s.show_hidden, s.central_scripts_dir.clone())
        };
        let dur_snap = self.duration_cache.lock().clone();
        let (folders, items, error_msg) =
            Self::scan_dir_contents(dir, show_hidden, central_dir.as_deref(), Some(&dur_snap));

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
        let dur_snap = self.duration_cache.lock().clone();

        let state_bg = self.state.clone();
        let gen_bg = self.scan_generation.clone();
        let cb_bg = self.on_change.clone();
        let probe_tx = self.probe_tx.clone();
        let queued_bg = self.queued_probes.clone();

        std::thread::Builder::new()
            .name("library-dir-scan".into())
            .spawn(move || {
                let (folders, items, error_msg) = Self::scan_dir_contents(
                    &dir_buf,
                    show_hidden,
                    central_dir.as_deref(),
                    Some(&dur_snap),
                );
                if gen_bg.load(Ordering::SeqCst) != gen {
                    return;
                }
                Self::enqueue_missing_durations_shared(&items, &probe_tx, &queued_bg);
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
            })
            .ok();
    }

    fn scan_dir_contents(
        dir: &Path,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
        duration_snapshot: Option<&DurationCacheMap>,
    ) -> (Vec<FolderItem>, Vec<MediaItem>, Option<String>) {
        match DirectoryIndex::scan_folder(dir, show_hidden) {
            Ok(dir_idx) => {
                let central_idx = central_scripts_dir.and_then(CentralScriptsIndex::scan);
                let mut items = Vec::with_capacity(dir_idx.video_paths.len());
                for path in &dir_idx.video_paths {
                    if let Some((item, _)) = MediaItem::from_video_path_indexed(
                        path,
                        &dir_idx,
                        central_idx.as_ref(),
                        duration_snapshot,
                        false,
                    ) {
                        items.push(item);
                    }
                }
                items.sort_by(|a, b| cmp_ignore_case(&a.title, &b.title));
                (dir_idx.folders, items, None)
            }
            Err(e) => (
                Vec::new(),
                Vec::new(),
                Some(format!("Cannot open folder '{}': {}", dir.display(), e)),
            ),
        }
    }

    #[allow(dead_code)]
    pub fn scan_dir_recursive(
        dir: &Path,
        max_depth: usize,
        show_hidden: bool,
        central_scripts_dir: Option<&Path>,
    ) -> Vec<MediaItem> {
        let mut results = Vec::new();
        let central_idx = central_scripts_dir.and_then(CentralScriptsIndex::scan);
        Self::scan_dir_recursive_internal(
            dir,
            0,
            max_depth,
            show_hidden,
            central_idx.as_ref(),
            &mut results,
        );
        results.sort_by(|a, b| cmp_ignore_case(&a.title, &b.title));
        results
    }

    #[allow(dead_code)]
    fn scan_dir_recursive_internal(
        dir: &Path,
        current_depth: usize,
        max_depth: usize,
        show_hidden: bool,
        central_idx: Option<&CentralScriptsIndex>,
        results: &mut Vec<MediaItem>,
    ) {
        if current_depth > max_depth {
            return;
        }
        let Ok(dir_idx) = DirectoryIndex::scan_folder(dir, show_hidden) else {
            return;
        };
        for path in &dir_idx.video_paths {
            if let Some((item, _)) =
                MediaItem::from_video_path_indexed(path, &dir_idx, central_idx, None, true)
            {
                results.push(item);
            }
        }
        for folder in &dir_idx.folders {
            Self::scan_dir_recursive_internal(
                &folder.path,
                current_depth + 1,
                max_depth,
                show_hidden,
                central_idx,
                results,
            );
        }
    }

    fn update_watcher(&self, dir: &Path) {
        let current_dir = dir.to_path_buf();
        let trigger = self.watcher_trigger.clone();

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
                            *trigger.0.lock() = Some((
                                Instant::now() + Duration::from_millis(250),
                                current_dir.clone(),
                            ));
                            trigger.1.notify_one();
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
        let parent = video_path.parent().unwrap_or(Path::new(""));
        let dir_idx = DirectoryIndex::scan_auxiliary_files(parent);
        let central_idx = central_dir.and_then(CentralScriptsIndex::scan);
        discover_funscripts_with_indices(video_path, stem, &dir_idx, central_idx.as_ref())
    }

    pub fn sort_items(items: &mut [MediaItem], sort_by: SortOption) {
        match sort_by {
            SortOption::NameAsc => {
                items.sort_by(|a, b| cmp_ignore_case(&a.title, &b.title));
            }
            SortOption::NameDesc => {
                items.sort_by(|a, b| cmp_ignore_case(&b.title, &a.title));
            }
            SortOption::DateNewest => {
                items.sort_by_key(|a| std::cmp::Reverse(a.modified_time_ms));
            }
            SortOption::DateOldest => {
                items.sort_by_key(|a| a.modified_time_ms);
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
                items.sort_by_key(|a| std::cmp::Reverse(a.file_size_bytes));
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
        assert_eq!(st.folders[0].video_count, None);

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

    #[test]
    fn test_new_async_legacy_hash_and_collection_switch_clear() {
        let temp_root = std::env::temp_dir().join(format!("funsync_test_lib_p3_{}", std::process::id()));
        let vid_dir = temp_root.join("videos");
        let central_dir = temp_root.join("central");
        let empty_col_dir = temp_root.join("empty_col");
        let _ = std::fs::remove_dir_all(&temp_root);
        std::fs::create_dir_all(&vid_dir).unwrap();
        std::fs::create_dir_all(&central_dir).unwrap();
        std::fs::create_dir_all(&empty_col_dir).unwrap();

        let vid = vid_dir.join("legacy_clip.mp4");
        std::fs::write(&vid, b"dummy").unwrap();
        let legacy_hash = crate::ai_generator::legacy_default_video_hash(&vid);
        let legacy_script = central_dir.join(format!("legacy_clip_{}.ai.funscript", legacy_hash));
        std::fs::write(&legacy_script, b"{}").unwrap();

        let mgr = LibraryManager::new_async(vid_dir.clone(), false, Some(central_dir.clone()));
        for _ in 0..80 {
            let st = mgr.get_state();
            if !st.is_scanning && !st.items.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let st = mgr.get_state();
        assert!(!st.is_scanning);
        assert_eq!(st.items.len(), 1);
        assert_eq!(st.items[0].primary_funscript.as_ref(), Some(&legacy_script));

        mgr.load_monitored_collection(Some("ColA"), std::slice::from_ref(&vid_dir), false);
        assert_eq!(mgr.get_state().collection_items.len(), 1);

        // Switching collections must clear stale collection items immediately before async scan finishes.
        mgr.load_monitored_collection_async(Some("ColB"), std::slice::from_ref(&empty_col_dir), false);
        for _ in 0..80 {
            let st2 = mgr.get_state();
            if !st2.is_scanning && st2.active_collection_name.as_deref() == Some("ColB") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let st_b = mgr.get_state();
        assert_eq!(st_b.active_collection_name.as_deref(), Some("ColB"));
        assert!(st_b.collection_items.is_empty());

        let _ = std::fs::remove_dir_all(&temp_root);
    }
}
