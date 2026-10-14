use crate::config::SortOption;
use crate::funscript::Funscript;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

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
}

#[derive(Debug, Clone, Default)]
pub struct LibraryState {
    pub watched_folders: Vec<PathBuf>,
    pub items: Vec<MediaItem>,
    pub is_scanning: bool,
}

pub struct LibraryManager {
    state: Arc<RwLock<LibraryState>>,
    _watcher: Option<RecommendedWatcher>,
}

impl LibraryManager {
    pub fn new(initial_folders: Vec<PathBuf>) -> Arc<Self> {
        let state = Arc::new(RwLock::new(LibraryState {
            watched_folders: initial_folders.clone(),
            items: Vec::new(),
            is_scanning: false,
        }));

        let state_clone = state.clone();
        let mut watcher = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    if event.kind.is_create() || event.kind.is_remove() || event.kind.is_modify() {
                        let folders = state_clone.read().watched_folders.clone();
                        Self::scan_folders_internal(&state_clone, &folders);
                    }
                }
            },
            notify::Config::default(),
        ).ok();

        if let Some(ref mut w) = watcher {
            for folder in &initial_folders {
                if folder.exists() {
                    let _ = w.watch(folder, RecursiveMode::Recursive);
                }
            }
        }

        let mgr = Arc::new(Self {
            state: state.clone(),
            _watcher: watcher,
        });

        // Initial scan
        Self::scan_folders_internal(&state, &initial_folders);

        mgr
    }

    pub fn add_folder(&self, path: PathBuf) {
        let mut s = self.state.write();
        if !s.watched_folders.contains(&path) && path.exists() {
            s.watched_folders.push(path.clone());
            let folders = s.watched_folders.clone();
            drop(s);
            Self::scan_folders_internal(&self.state, &folders);
        }
    }

    pub fn remove_folder(&self, path: &Path) {
        let mut s = self.state.write();
        s.watched_folders.retain(|f| f != path);
        let folders = s.watched_folders.clone();
        drop(s);
        Self::scan_folders_internal(&self.state, &folders);
    }

    pub fn rescan(&self) {
        let folders = self.state.read().watched_folders.clone();
        Self::scan_folders_internal(&self.state, &folders);
    }

    pub fn get_state(&self) -> LibraryState {
        self.state.read().clone()
    }

    /// Discovers all .funscript files in the parent directory matching this video's stem.
    pub fn discover_funscripts_for_video(video_path: &Path) -> Vec<PathBuf> {
        let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let parent = video_path.parent().unwrap_or(Path::new(""));

        let mut scripts = Vec::new();
        if let Ok(entries) = std::fs::read_dir(parent) {
            for entry in entries.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_file() {
                    if let Some(file_name) = p.file_name().and_then(|n| n.to_str()) {
                        if file_name.ends_with(".funscript") && file_name.starts_with(stem) {
                            scripts.push(p);
                        }
                    }
                }
            }
        }

        // Sort so primary <stem>.funscript comes first, then .ai.funscript, then alphabetical
        let exact_standard = format!("{}.funscript", stem);
        let ai_standard = format!("{}.ai.funscript", stem);

        scripts.sort_by(|a, b| {
            let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or("");

            let a_rank = if a_name == exact_standard {
                0
            } else if a_name == ai_standard {
                1
            } else {
                2
            };

            let b_rank = if b_name == exact_standard {
                0
            } else if b_name == ai_standard {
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

        scripts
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

    fn scan_folders_internal(state: &Arc<RwLock<LibraryState>>, folders: &[PathBuf]) {
        state.write().is_scanning = true;

        let mut items = Vec::new();
        let video_extensions: HashSet<&str> = ["mp4", "mkv", "webm", "avi", "mov", "m4v"]
            .iter()
            .cloned()
            .collect();

        for folder in folders {
            if !folder.exists() {
                continue;
            }

            for entry in WalkDir::new(folder).into_iter().filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_file() {
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase();

                    if video_extensions.contains(ext.as_str()) {
                        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        let parent = path.parent().unwrap_or(Path::new(""));

                        // Discover all associated funscripts
                        let available = Self::discover_funscripts_for_video(path);

                        let primary_standard = parent.join(format!("{}.funscript", stem));
                        let primary = if primary_standard.exists() {
                            Some(primary_standard)
                        } else {
                            // First non-edge/gush script, or first available
                            available.iter().find(|p| {
                                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                                !name.ends_with(".edge.funscript") && !name.ends_with(".gush.funscript")
                            }).cloned().or_else(|| available.first().cloned())
                        };

                        let edge_funscript = parent.join(format!("{}.edge.funscript", stem));
                        let gush_funscript = parent.join(format!("{}.gush.funscript", stem));

                        let edge = if edge_funscript.exists() {
                            Some(edge_funscript)
                        } else {
                            None
                        };

                        let gush = if gush_funscript.exists() {
                            Some(gush_funscript)
                        } else {
                            None
                        };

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

                        let metadata = entry.metadata().ok();
                        let file_size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
                        let modified_time_ms = metadata
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);

                        // If primary funscript exists, load duration instantly
                        let duration_secs = if let Some(ref p_path) = primary {
                            Funscript::load_from_file(p_path)
                                .ok()
                                .map(|s| s.duration_ms() as f64 / 1000.0)
                        } else {
                            None
                        };

                        items.push(MediaItem {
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
                        });
                    }
                }
            }
        }

        items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));

        let mut s = state.write();
        s.items = items;
        s.is_scanning = false;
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

        let found = LibraryManager::discover_funscripts_for_video(&vid_path);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].file_name().unwrap(), "clip1.funscript");
        assert_eq!(found[1].file_name().unwrap(), "clip1.ai.funscript");
        assert_eq!(found[2].file_name().unwrap(), "clip1.edge.funscript");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
