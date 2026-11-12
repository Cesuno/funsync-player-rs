use directories::ProjectDirs;
use eframe::egui::{self, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailKind {
    Poster,
    Storyboard,
}

pub struct ThumbnailJob {
    pub video_path: PathBuf,
    pub duration_secs: f64,
    pub kind: ThumbnailKind,
    pub job_key: String,
}

pub const MAX_CACHED_TEXTURES: usize = 1024;
pub const STORYBOARD_TILES: usize = 10;

/// Computes normalized texture UV crop rectangle for tile `tile_idx` of a horizontal `total_tiles` sprite sheet.
pub fn storyboard_tile_uv(tile_idx: usize, total_tiles: usize) -> Rect {
    let total = total_tiles.max(1);
    let idx = tile_idx.min(total - 1);
    let x0 = idx as f32 / total as f32;
    let x1 = (idx + 1) as f32 / total as f32;
    Rect::from_min_max(Pos2::new(x0, 0.0), Pos2::new(x1, 1.0))
}

pub struct ThumbnailManager {
    cache_dir: PathBuf,
    job_tx: Sender<ThumbnailJob>,
    // In-memory cache of uploaded textures: key -> TextureHandle
    textures: Arc<RwLock<HashMap<String, TextureHandle>>>,
    // LRU access tracking for bounded memory usage
    access_order: Arc<RwLock<VecDeque<String>>>,
    // Track jobs queued or in-flight to prevent duplicate queueing
    pending: Arc<RwLock<HashSet<String>>>,
    // Cooldown backoff for paths whose ffmpeg extraction failed
    failed_until: Arc<RwLock<HashMap<String, Instant>>>,
    // Cached disk stats `(count, bytes)` with short TTL to avoid per-frame read_dir
    cached_stats: Arc<RwLock<Option<(Instant, (usize, u64))>>>,
    // Saved egui context to request repaint upon thumbnail generation
    egui_ctx: Arc<RwLock<Option<egui::Context>>>,
}

impl ThumbnailManager {
    pub fn new() -> Arc<Self> {
        let cache_dir = if let Some(proj_dirs) = ProjectDirs::from("com", "funsync", "funsync-player-rs") {
            let dir = proj_dirs.cache_dir().join("thumbnails");
            let _ = fs::create_dir_all(&dir);
            dir
        } else {
            let dir = std::env::temp_dir().join("funsync-thumbnails");
            let _ = fs::create_dir_all(&dir);
            dir
        };

        let (job_tx, job_rx) = mpsc::channel::<ThumbnailJob>();
        let job_rx = Arc::new(parking_lot::Mutex::new(job_rx));
        let egui_ctx = Arc::new(RwLock::new(None::<egui::Context>));
        let textures = Arc::new(RwLock::new(HashMap::new()));
        let access_order = Arc::new(RwLock::new(VecDeque::new()));
        let pending = Arc::new(RwLock::new(HashSet::new()));
        let failed_until: Arc<RwLock<HashMap<String, Instant>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let cached_stats: Arc<RwLock<Option<(Instant, (usize, u64))>>> =
            Arc::new(RwLock::new(None));

        // Launch 4 concurrent worker threads for parallel poster & storyboard extraction
        let num_workers = 4;
        for _ in 0..num_workers {
            let rx = job_rx.clone();
            let cache_dir_clone = cache_dir.clone();
            let egui_ctx_clone = egui_ctx.clone();
            let pending_clone = pending.clone();
            let failed_clone = failed_until.clone();
            let stats_clone = cached_stats.clone();

            std::thread::spawn(move || {
                loop {
                    let job = {
                        let lock = rx.lock();
                        match lock.recv() {
                            Ok(j) => j,
                            Err(_) => break,
                        }
                    };

                    let id = Self::hash_path(&job.video_path);
                    let ok = match job.kind {
                        ThumbnailKind::Poster => {
                            let poster_path = cache_dir_clone.join(format!("{}_poster.jpg", id));
                            if poster_path.exists() {
                                true
                            } else {
                                let poster_time = 15.0_f64.min(job.duration_secs * 0.15).max(1.0);
                                Self::extract_frame(&job.video_path, poster_time, &poster_path)
                            }
                        }
                        ThumbnailKind::Storyboard => {
                            let sprite_path = cache_dir_clone.join(format!("{}_story10.jpg", id));
                            if sprite_path.exists() {
                                true
                            } else {
                                Self::extract_storyboard(
                                    &job.video_path,
                                    job.duration_secs.max(5.0),
                                    &sprite_path,
                                )
                            }
                        }
                    };

                    pending_clone.write().remove(&job.job_key);
                    if ok {
                        failed_clone.write().remove(&job.job_key);
                        *stats_clone.write() = None;
                        if let Some(ctx) = egui_ctx_clone.read().as_ref() {
                            ctx.request_repaint();
                        }
                    } else {
                        failed_clone
                            .write()
                            .insert(job.job_key, Instant::now() + Duration::from_secs(60));
                    }
                }
            });
        }

        Arc::new(Self {
            cache_dir,
            job_tx,
            textures,
            access_order,
            pending,
            failed_until,
            cached_stats,
            egui_ctx,
        })
    }

    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        *self.egui_ctx.write() = Some(ctx);
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Returns `(cached_file_count, total_bytes)` for thumbnails on disk (cached with 5s TTL).
    pub fn cache_stats(&self) -> (usize, u64) {
        if let Some((ts, stats)) = *self.cached_stats.read() {
            if ts.elapsed() < Duration::from_secs(5) {
                return stats;
            }
        }
        let mut count = 0usize;
        let mut bytes = 0u64;
        if let Ok(entries) = fs::read_dir(&self.cache_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Ok(meta) = entry.metadata() {
                        count += 1;
                        bytes += meta.len();
                    }
                }
            }
        }
        let stats = (count, bytes);
        *self.cached_stats.write() = Some((Instant::now(), stats));
        stats
    }

    /// Clears cached thumbnails from disk and memory, returning removed file count.
    pub fn clear_cache(&self) -> anyhow::Result<usize> {
        let mut removed = 0usize;
        if self.cache_dir.exists() {
            for entry in fs::read_dir(&self.cache_dir)? {
                if let Ok(entry) = entry {
                    let path = entry.path();
                    if path.is_file() && fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
        self.textures.write().clear();
        self.access_order.write().clear();
        self.pending.write().clear();
        self.failed_until.write().clear();
        *self.cached_stats.write() = None;
        Ok(removed)
    }

    fn hash_path(path: &Path) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        path.to_string_lossy().hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// Fast keyframe extraction using optimized FFmpeg flags.
    fn extract_frame(video_path: &Path, time_secs: f64, out_path: &Path) -> bool {
        let time_arg = format!("{:.2}", time_secs);
        let status = Command::new("ffmpeg")
            .arg("-noaccurate_seek")
            .arg("-ss")
            .arg(&time_arg)
            .arg("-i")
            .arg(video_path)
            .arg("-frames:v")
            .arg("1")
            .arg("-an")
            .arg("-sn")
            .arg("-dn")
            .arg("-vf")
            .arg("scale=320:-2:flags=fast_bilinear")
            .arg("-q:v")
            .arg("5")
            .arg("-nostats")
            .arg("-loglevel")
            .arg("error")
            .arg("-y")
            .arg(out_path)
            .output();
        status
            .map(|o| o.status.success() && fs::metadata(out_path).map_or(false, |m| m.len() > 0))
            .unwrap_or(false)
    }

    /// Single-pass tiled storyboard sprite sheet extraction (`10x1`, 240x135 per frame).
    fn extract_storyboard(video_path: &Path, duration_secs: f64, out_path: &Path) -> bool {
        let mut cmd = Command::new("ffmpeg");
        let mut filter_parts = Vec::with_capacity(STORYBOARD_TILES + 1);
        let mut concat_inputs = String::new();

        for i in 0..STORYBOARD_TILES {
            let pct = 0.05 + (i as f64 / STORYBOARD_TILES as f64) * 0.90;
            let ts = (duration_secs * pct).max(0.1);
            cmd.arg("-noaccurate_seek")
                .arg("-ss")
                .arg(format!("{:.2}", ts))
                .arg("-i")
                .arg(video_path);
            filter_parts.push(format!(
                "[{i}:v]scale=240:135:flags=fast_bilinear:force_original_aspect_ratio=decrease,pad=240:135:(ow-iw)/2:(oh-ih)/2:color=black[v{i}]"
            ));
            concat_inputs.push_str(&format!("[v{i}]"));
        }

        filter_parts.push(format!(
            "{}hstack=inputs={}[out]",
            concat_inputs, STORYBOARD_TILES
        ));
        let filter_complex = filter_parts.join(";");

        let ok = cmd
            .arg("-filter_complex")
            .arg(&filter_complex)
            .arg("-map")
            .arg("[out]")
            .arg("-frames:v")
            .arg("1")
            .arg("-an")
            .arg("-sn")
            .arg("-dn")
            .arg("-q:v")
            .arg("5")
            .arg("-nostats")
            .arg("-loglevel")
            .arg("error")
            .arg("-y")
            .arg(out_path)
            .output()
            .map(|o| o.status.success() && fs::metadata(out_path).map_or(false, |m| m.len() > 0))
            .unwrap_or(false);

        if ok {
            return true;
        }
        // Fallback: extract a single midpoint frame so container quirks still produce a clean preview
        Self::extract_frame(video_path, duration_secs * 0.25, out_path)
    }

    fn is_in_failure_cooldown(&self, key: &str) -> bool {
        if let Some(&until) = self.failed_until.read().get(key) {
            if Instant::now() < until {
                return true;
            }
        }
        false
    }

    /// Queues poster thumbnail extraction if not already cached, pending, or in failure cooldown.
    pub fn ensure_thumbnails(&self, ctx: &egui::Context, video_path: &Path, duration_secs: Option<f64>) {
        if crate::library::is_audio_file(video_path) {
            return;
        }
        if self.egui_ctx.read().is_none() {
            *self.egui_ctx.write() = Some(ctx.clone());
        }

        let id = Self::hash_path(video_path);
        let poster_key = format!("{}_poster", id);

        if self.textures.read().contains_key(&poster_key) || self.is_in_failure_cooldown(&poster_key) {
            return;
        }
        let poster_path = self.cache_dir.join(format!("{}.jpg", poster_key));
        if poster_path.exists() {
            return;
        }

        let mut pending = self.pending.write();
        if !pending.insert(poster_key.clone()) {
            return;
        }

        let _ = self.job_tx.send(ThumbnailJob {
            video_path: video_path.to_path_buf(),
            duration_secs: duration_secs.unwrap_or(60.0),
            kind: ThumbnailKind::Poster,
            job_key: poster_key,
        });
    }

    /// Queues single-pass 10-frame storyboard sprite extraction on demand.
    pub fn ensure_hover_previews(&self, ctx: &egui::Context, video_path: &Path, duration_secs: Option<f64>) {
        if crate::library::is_audio_file(video_path) {
            return;
        }
        if self.egui_ctx.read().is_none() {
            *self.egui_ctx.write() = Some(ctx.clone());
        }

        let id = Self::hash_path(video_path);
        let story_key = format!("{}_story10", id);

        if self.textures.read().contains_key(&story_key) || self.is_in_failure_cooldown(&story_key) {
            return;
        }
        let story_path = self.cache_dir.join(format!("{}.jpg", story_key));
        if story_path.exists() {
            return;
        }

        let mut pending = self.pending.write();
        if !pending.insert(story_key.clone()) {
            return;
        }

        let _ = self.job_tx.send(ThumbnailJob {
            video_path: video_path.to_path_buf(),
            duration_secs: duration_secs.unwrap_or(60.0),
            kind: ThumbnailKind::Storyboard,
            job_key: story_key,
        });
    }

    fn touch_texture(&self, key: &str) {
        let mut order = self.access_order.write();
        if let Some(pos) = order.iter().position(|k| k == key) {
            order.remove(pos);
        }
        order.push_back(key.to_string());
    }

    fn insert_texture(&self, key: String, tex: TextureHandle) {
        let mut textures = self.textures.write();
        let mut order = self.access_order.write();

        if let Some(pos) = order.iter().position(|k| k == &key) {
            order.remove(pos);
        }
        order.push_back(key.clone());
        textures.insert(key, tex);

        while textures.len() > MAX_CACHED_TEXTURES {
            if let Some(oldest) = order.pop_front() {
                textures.remove(&oldest);
            } else {
                break;
            }
        }
    }

    /// Gets poster thumbnail texture
    pub fn get_poster_texture(&self, ctx: &egui::Context, video_path: &Path) -> Option<TextureHandle> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = Self::hash_path(video_path);
        let key = format!("{}_poster", id);

        if let Some(tex) = self.textures.read().get(&key) {
            self.touch_texture(&key);
            return Some(tex.clone());
        }

        let poster_path = self.cache_dir.join(format!("{}.jpg", key));
        if poster_path.exists() {
            if let Some(tex) = Self::load_image_file(ctx, &key, &poster_path) {
                self.insert_texture(key, tex.clone());
                return Some(tex);
            }
        }

        None
    }

    fn get_storyboard_tile_uv(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        tile_idx: usize,
    ) -> Option<(TextureHandle, Rect)> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = Self::hash_path(video_path);
        let key = format!("{}_story10", id);

        let tex = if let Some(t) = self.textures.read().get(&key) {
            self.touch_texture(&key);
            Some(t.clone())
        } else {
            let sprite_path = self.cache_dir.join(format!("{}.jpg", key));
            if sprite_path.exists() {
                Self::load_image_file(ctx, &key, &sprite_path).map(|t| {
                    self.insert_texture(key, t.clone());
                    t
                })
            } else {
                None
            }
        };

        if let Some(sprite) = tex {
            // Detect whether sprite sheet has wide multi-tile aspect or single fallback image
            let [w, h] = sprite.size();
            let tiles = if h > 0 && w >= h * (STORYBOARD_TILES / 2) {
                STORYBOARD_TILES
            } else {
                1
            };
            return Some((sprite, storyboard_tile_uv(tile_idx, tiles)));
        }

        let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        self.get_poster_texture(ctx, video_path).map(|t| (t, full_uv))
    }

    /// Gets animated hover preview texture + UV crop rect cycling across storyboard tiles.
    pub fn get_hover_texture_uv(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        hover_elapsed: Duration,
    ) -> Option<(TextureHandle, Rect)> {
        let tile_idx = ((hover_elapsed.as_millis() / 280) % STORYBOARD_TILES as u128) as usize;
        self.get_storyboard_tile_uv(ctx, video_path, tile_idx)
    }

    /// Gets timeline scrub hover thumbnail preview + UV crop rect corresponding to `time_secs`.
    pub fn get_timeline_preview_uv(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        time_secs: f64,
        duration_secs: f64,
    ) -> Option<(TextureHandle, Rect)> {
        self.ensure_hover_previews(ctx, video_path, Some(duration_secs));
        let pct = if duration_secs > 0.0 {
            (time_secs / duration_secs).clamp(0.0, 0.9999)
        } else {
            0.0
        };
        let tile_idx = ((pct * STORYBOARD_TILES as f64).floor() as usize).min(STORYBOARD_TILES - 1);
        self.get_storyboard_tile_uv(ctx, video_path, tile_idx)
    }

    /// Backward-compatible wrapper returning hover texture handle (prefer `get_hover_texture_uv`).
    pub fn get_hover_texture(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        hover_elapsed: Duration,
    ) -> Option<TextureHandle> {
        self.get_hover_texture_uv(ctx, video_path, hover_elapsed).map(|(t, _)| t)
    }

    fn load_image_file(ctx: &egui::Context, name: &str, path: &Path) -> Option<TextureHandle> {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (width, height) = rgba.dimensions();
                let color_image = ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    &rgba.into_raw(),
                );
                return Some(ctx.load_texture(name, color_image, TextureOptions::LINEAR));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thumbnail_lru_eviction() {
        let mgr = ThumbnailManager::new();
        let ctx = egui::Context::default();
        let dummy_img = ColorImage::new([1, 1], egui::Color32::WHITE);

        // Insert MAX_CACHED_TEXTURES + 10 items
        for i in 0..(MAX_CACHED_TEXTURES + 10) {
            let key = format!("tex_{}", i);
            let tex = ctx.load_texture(&key, dummy_img.clone(), TextureOptions::LINEAR);
            mgr.insert_texture(key, tex);
        }

        assert_eq!(mgr.textures.read().len(), MAX_CACHED_TEXTURES);
        // The first 10 items should have been evicted
        for i in 0..10 {
            assert!(!mgr.textures.read().contains_key(&format!("tex_{}", i)));
        }
        // Items from 10 onwards should be present
        for i in 10..(MAX_CACHED_TEXTURES + 10) {
            assert!(mgr.textures.read().contains_key(&format!("tex_{}", i)));
        }
    }

    #[test]
    fn test_storyboard_tile_uv_slices() {
        let r0 = storyboard_tile_uv(0, STORYBOARD_TILES);
        assert!((r0.min.x - 0.0).abs() < 1e-6);
        assert!((r0.max.x - 0.1).abs() < 1e-6);

        let r9 = storyboard_tile_uv(9, STORYBOARD_TILES);
        assert!((r9.min.x - 0.9).abs() < 1e-6);
        assert!((r9.max.x - 1.0).abs() < 1e-6);

        // Out-of-bounds clamps cleanly to last tile
        let r_clamp = storyboard_tile_uv(99, STORYBOARD_TILES);
        assert_eq!(r_clamp, r9);
    }
}
