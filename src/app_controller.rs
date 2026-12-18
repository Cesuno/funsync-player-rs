use crate::ai_generator::AiJobResult;
use crate::config::{
    AppConfig, PlaybackRepeatMode, PlaybackResumeEntry, SortOption, RESUME_MIN_POSITION_SECS,
};
use crate::library::{LibraryManager, MediaItem};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Actions produced when playback hits end-of-file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EofAction {
    Stop,
    LoopFromStart,
    PlayIndex(usize),
}

/// Navigation section selected in the library sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LibrarySidebarSection {
    #[default]
    Home,
    Favorites,
    Recent,
    Collection(String),
    Playlist(String),
    Folder(PathBuf),
}

/// Filter pill applied to media item grids/lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaFilter {
    #[default]
    All,
    ScriptedOnly,
    MissingScript,
}

impl MediaFilter {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::All => "All",
            Self::ScriptedOnly => "Scripted",
            Self::MissingScript => "No Script",
        }
    }
}

/// Background AI generator notifications forwarded to the GTK main loop.
#[derive(Debug, Clone)]
pub enum AiEvent {
    Finished(Result<AiJobResult, (PathBuf, String)>),
}

/// Summary counts and totals for the currently visible media slice.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LibraryStats {
    pub total_items: usize,
    pub scripted_items: usize,
    pub total_duration_secs: f64,
    pub total_size_bytes: u64,
}

/// Decides how end-of-file behaves given repeat, shuffle, and playlist state.
pub fn resolve_eof_action(
    queue_len: usize,
    current_idx: Option<usize>,
    shuffle: bool,
    repeat_mode: PlaybackRepeatMode,
    auto_next_on_eof: bool,
    seed: usize,
) -> EofAction {
    if repeat_mode == PlaybackRepeatMode::RepeatOne {
        return EofAction::LoopFromStart;
    }

    if !auto_next_on_eof && repeat_mode == PlaybackRepeatMode::Off {
        return EofAction::Stop;
    }

    match pick_next_playlist_index(queue_len, current_idx, shuffle, repeat_mode, seed) {
        Some(idx) => {
            if Some(idx) == current_idx && queue_len <= 1 {
                EofAction::LoopFromStart
            } else {
                EofAction::PlayIndex(idx)
            }
        }
        None => EofAction::Stop,
    }
}

/// Picks the next index in a playlist queue, respecting shuffle and repeat mode.
pub fn pick_next_playlist_index(
    len: usize,
    current_idx: Option<usize>,
    shuffle: bool,
    repeat_mode: PlaybackRepeatMode,
    seed: usize,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if repeat_mode == PlaybackRepeatMode::RepeatOne {
        return current_idx.filter(|&i| i < len).or(Some(0));
    }

    if shuffle && len > 1 {
        let cur = current_idx.filter(|&i| i < len);
        if let Some(c) = cur {
            let offset = (seed % (len - 1)) + 1;
            return Some((c + offset) % len);
        }
        return Some(seed % len);
    }

    let next = current_idx.map(|i| i + 1).unwrap_or(0);
    if next < len {
        Some(next)
    } else if repeat_mode == PlaybackRepeatMode::RepeatAll {
        Some(0)
    } else {
        None
    }
}

/// Builds a collision-resistant screenshot output path in the user's Pictures folder
/// without blocking to create directories (call `ensure_parent_dir` when writing).
pub fn build_screenshot_path(video_path: Option<&Path>) -> PathBuf {
    let base_dir = directories::UserDirs::new()
        .and_then(|u| u.picture_dir().map(|p| p.to_path_buf()))
        .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Pictures")))
        .unwrap_or_else(std::env::temp_dir)
        .join("FunSync Screenshots");

    let stem = video_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("capture");

    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    base_dir.join(format!("{stem}_{millis}.png"))
}

#[allow(dead_code)]
pub fn ensure_parent_dir(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
}

/// Filters and sorts media items according to search query, script filter pill, and sort option.
pub fn filter_and_sort_items(
    items: &[MediaItem],
    search_query: &str,
    filter: MediaFilter,
    sort_by: SortOption,
) -> Vec<MediaItem> {
    let query_lower = search_query.trim().to_ascii_lowercase();
    let mut out: Vec<MediaItem> = items
        .iter()
        .filter(|item| {
            let filter_ok = match filter {
                MediaFilter::All => true,
                MediaFilter::ScriptedOnly => item.primary_funscript.is_some(),
                MediaFilter::MissingScript => item.primary_funscript.is_none(),
            };
            if !filter_ok {
                return false;
            }
            if query_lower.is_empty() {
                return true;
            }
            item.title.to_ascii_lowercase().contains(&query_lower)
                || item
                    .video_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|n| n.to_ascii_lowercase().contains(&query_lower))
                    .unwrap_or(false)
        })
        .cloned()
        .collect();

    LibraryManager::sort_items(&mut out, sort_by);
    out
}

/// Computes summary item count, scripted count, total duration, and total file size.
pub fn calculate_library_stats(items: &[MediaItem]) -> LibraryStats {
    let mut stats = LibraryStats {
        total_items: items.len(),
        ..Default::default()
    };
    for item in items {
        if item.primary_funscript.is_some() {
            stats.scripted_items += 1;
        }
        stats.total_duration_secs += item.duration_secs.unwrap_or(0.0);
        stats.total_size_bytes += item.file_size_bytes;
    }
    stats
}

/// Formats total collection runtime in compact human-readable form (e.g. `2h 14m` or `18m`).
pub fn format_total_duration(secs: f64) -> String {
    let total_mins = (secs.max(0.0) / 60.0).round() as u64;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// Formats byte sizes with binary/SI-friendly units for media cards and inspector tooltips.
pub fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Updates resume history for `path` if position exceeds `RESUME_MIN_POSITION_SECS`; clears it once playback reaches >= 97%.
pub fn update_resume_position(config: &mut AppConfig, path: &Path, pos_secs: f64, dur_secs: f64) {
    if !config.remember_playback_position || dur_secs <= 1.0 {
        return;
    }
    let ratio = pos_secs / dur_secs;
    if ratio >= 0.97 {
        config.resume_history.remove(path);
        return;
    }
    if pos_secs < RESUME_MIN_POSITION_SECS {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    config.resume_history.insert(
        path.to_path_buf(),
        PlaybackResumeEntry {
            path: path.to_path_buf(),
            position_secs: pos_secs,
            duration_secs: dur_secs,
            last_played_timestamp: now,
        },
    );
    config.prune_history();
}

/// Resolves media items for the "Continue Watching" Home shelf, newest-played first.
pub fn build_continue_watching_items(
    config: &AppConfig,
    library: &LibraryManager,
    limit: usize,
) -> Vec<(MediaItem, PlaybackResumeEntry)> {
    let mut entries: Vec<PlaybackResumeEntry> = config
        .resume_history
        .values()
        .filter(|e| {
            e.duration_secs > 1.0
                && e.position_secs >= RESUME_MIN_POSITION_SECS
                && (e.position_secs / e.duration_secs) < 0.97
        })
        .cloned()
        .collect();
    entries.sort_by_key(|a| std::cmp::Reverse(a.last_played_timestamp));

    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if !seen.insert(entry.path.clone()) {
            continue;
        }
        if let Some(item) = library.resolve_media_item_cached(&entry.path) {
            result.push((item, entry));
            if result.len() >= limit {
                break;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dummy_item(name: &str, scripted: bool, dur: f64, size: u64) -> MediaItem {
        MediaItem {
            id: name.to_string(),
            title: name.to_string(),
            video_path: PathBuf::from(format!("/videos/{name}.mp4")),
            primary_funscript: if scripted {
                Some(PathBuf::from(format!("/videos/{name}.funscript")))
            } else {
                None
            },
            edge_funscript: None,
            gush_funscript: None,
            subtitle_path: None,
            file_size_bytes: size,
            modified_time_ms: 0,
            duration_secs: Some(dur),
            available_funscripts: Vec::new(),
            axis_scripts: HashMap::new(),
            is_hidden: false,
        }
    }

    #[test]
    fn test_resolve_eof_action_modes() {
        assert_eq!(
            resolve_eof_action(3, Some(1), false, PlaybackRepeatMode::RepeatOne, true, 0),
            EofAction::LoopFromStart
        );
        assert_eq!(
            resolve_eof_action(3, Some(1), false, PlaybackRepeatMode::Off, false, 0),
            EofAction::Stop
        );
        assert_eq!(
            resolve_eof_action(3, Some(1), false, PlaybackRepeatMode::Off, true, 0),
            EofAction::PlayIndex(2)
        );
        assert_eq!(
            resolve_eof_action(3, Some(2), false, PlaybackRepeatMode::Off, true, 0),
            EofAction::Stop
        );
        assert_eq!(
            resolve_eof_action(3, Some(2), false, PlaybackRepeatMode::RepeatAll, true, 0),
            EofAction::PlayIndex(0)
        );
    }

    #[test]
    fn test_shuffle_avoids_repeating_current_track() {
        for seed in 0..20 {
            let next = pick_next_playlist_index(4, Some(2), true, PlaybackRepeatMode::RepeatAll, seed);
            assert!(next.is_some());
            assert_ne!(next, Some(2));
        }
    }

    #[test]
    fn test_filter_and_stats_helpers() {
        let items = vec![
            dummy_item("Alpha Clip", true, 120.0, 1024 * 1024),
            dummy_item("Beta Scene", false, 300.0, 2 * 1024 * 1024),
            dummy_item("Gamma Action", true, 60.0, 512 * 1024),
        ];

        let stats = calculate_library_stats(&items);
        assert_eq!(stats.total_items, 3);
        assert_eq!(stats.scripted_items, 2);
        assert!((stats.total_duration_secs - 480.0).abs() < 1e-6);

        let scripted = filter_and_sort_items(&items, "", MediaFilter::ScriptedOnly, SortOption::NameAsc);
        assert_eq!(scripted.len(), 2);

        let searched = filter_and_sort_items(&items, "beta", MediaFilter::All, SortOption::NameAsc);
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].title, "Beta Scene");

        assert_eq!(format_total_duration(5400.0), "1h 30m");
        assert_eq!(format_file_size(1_572_864), "1.5 MB");
    }

    #[test]
    fn test_update_resume_position_unified_threshold() {
        let mut cfg = AppConfig::default();
        let clip = PathBuf::from("/videos/test.mp4");
        update_resume_position(&mut cfg, &clip, 1.5, 120.0);
        assert!(!cfg.resume_history.contains_key(&clip));

        update_resume_position(&mut cfg, &clip, 2.5, 120.0);
        assert!(cfg.resume_history.contains_key(&clip));

        update_resume_position(&mut cfg, &clip, 118.0, 120.0);
        assert!(!cfg.resume_history.contains_key(&clip));
    }
}
