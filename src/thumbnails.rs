use directories::ProjectDirs;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailKind {
    Poster,
    HoverPreviews,
}

pub struct ThumbnailJob {
    pub video_path: PathBuf,
    pub duration_secs: f64,
    pub kind: ThumbnailKind,
}

pub const MAX_CACHED_TEXTURES: usize = 200;

pub struct ThumbnailManager {
    cache_dir: PathBuf,
    job_tx: Sender<ThumbnailJob>,
    // In-memory cache of uploaded textures: key -> TextureHandle
    textures: Arc<RwLock<HashMap<String, TextureHandle>>>,
    // LRU access tracking for bounded memory usage
    access_order: Arc<RwLock<VecDeque<String>>>,
    // Track jobs queued or in-flight to prevent duplicate queueing
    pending: Arc<RwLock<HashSet<String>>>,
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

        // Launch 4 concurrent worker threads for high-speed parallel extraction
        let num_workers = 4;
        for _ in 0..num_workers {
            let rx = job_rx.clone();
            let cache_dir_clone = cache_dir.clone();
            let egui_ctx_clone = egui_ctx.clone();

            std::thread::spawn(move || {
                loop {
                    let job = {
                        let lock = rx.lock();
                        match lock.recv() {
                            Ok(j) => j,
                            Err(_) => break, // Channel disconnected
                        }
                    };

                    let id = Self::hash_path(&job.video_path);
                    match job.kind {
                        ThumbnailKind::Poster => {
                            let poster_path = cache_dir_clone.join(format!("{}_poster.jpg", id));
                            if !poster_path.exists() {
                                let poster_time = 15.0_f64.min(job.duration_secs * 0.15).max(1.0);
                                Self::extract_frame(&job.video_path, poster_time, &poster_path);
                                if let Some(ctx) = egui_ctx_clone.read().as_ref() {
                                    ctx.request_repaint();
                                }
                            }
                        }
                        ThumbnailKind::HoverPreviews => {
                            let dur = job.duration_secs.max(10.0);
                            for i in 0..4 {
                                let prev_path = cache_dir_clone.join(format!("{}_prev_{}.jpg", id, i));
                                if !prev_path.exists() {
                                    let pct = 0.2 + (i as f64 * 0.2); // 20%, 40%, 60%, 80%
                                    Self::extract_frame(&job.video_path, dur * pct, &prev_path);
                                }
                            }
                            if let Some(ctx) = egui_ctx_clone.read().as_ref() {
                                ctx.request_repaint();
                            }
                        }
                    }
                }
            });
        }

        Arc::new(Self {
            cache_dir,
            job_tx,
            textures,
            access_order,
            pending: Arc::new(RwLock::new(HashSet::new())),
            egui_ctx,
        })
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Returns `(cached_file_count, total_bytes)` for thumbnails on disk.
    pub fn cache_stats(&self) -> (usize, u64) {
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
        (count, bytes)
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
        Ok(removed)
    }

    fn hash_path(path: &Path) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        path.to_string_lossy().hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// Fast keyframe extraction using optimized FFmpeg flags (sub-30ms)
    fn extract_frame(video_path: &Path, time_secs: f64, out_path: &Path) {
        let time_arg = format!("{:.2}", time_secs);
        let _ = Command::new("ffmpeg")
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
    }

    /// Queues poster thumbnail extraction if not already cached or pending
    pub fn ensure_thumbnails(&self, ctx: &egui::Context, video_path: &Path, duration_secs: Option<f64>) {
        if self.egui_ctx.read().is_none() {
            *self.egui_ctx.write() = Some(ctx.clone());
        }

        let id = Self::hash_path(video_path);
        let poster_key = format!("{}_poster", id);

        // If already loaded in memory or present on disk, do nothing
        if self.textures.read().contains_key(&poster_key) {
            return;
        }
        let poster_path = self.cache_dir.join(format!("{}.jpg", poster_key));
        if poster_path.exists() {
            return;
        }

        // Deduplicate: avoid re-sending jobs across multiple frames
        let mut pending = self.pending.write();
        if !pending.insert(poster_key) {
            return;
        }

        let _ = self.job_tx.send(ThumbnailJob {
            video_path: video_path.to_path_buf(),
            duration_secs: duration_secs.unwrap_or(60.0),
            kind: ThumbnailKind::Poster,
        });
    }

    /// Queues hover preview extraction on-demand (only when user hovers over a video)
    pub fn ensure_hover_previews(&self, ctx: &egui::Context, video_path: &Path, duration_secs: Option<f64>) {
        if self.egui_ctx.read().is_none() {
            *self.egui_ctx.write() = Some(ctx.clone());
        }

        let id = Self::hash_path(video_path);
        let hover_key = format!("{}_hover", id);

        let first_prev = self.cache_dir.join(format!("{}_prev_0.jpg", id));
        if first_prev.exists() {
            return;
        }

        let mut pending = self.pending.write();
        if !pending.insert(hover_key) {
            return;
        }

        let _ = self.job_tx.send(ThumbnailJob {
            video_path: video_path.to_path_buf(),
            duration_secs: duration_secs.unwrap_or(60.0),
            kind: ThumbnailKind::HoverPreviews,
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

    /// Gets animated hover preview texture by cycling frames (triggers on-demand extraction)
    pub fn get_hover_texture(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        hover_elapsed: Duration,
    ) -> Option<TextureHandle> {
        let id = Self::hash_path(video_path);
        let frame_idx = ((hover_elapsed.as_millis() / 320) % 4) as usize;
        let key = format!("{}_prev_{}", id, frame_idx);

        if let Some(tex) = self.textures.read().get(&key) {
            self.touch_texture(&key);
            return Some(tex.clone());
        }

        let frame_path = self.cache_dir.join(format!("{}.jpg", key));
        if frame_path.exists() {
            if let Some(tex) = Self::load_image_file(ctx, &key, &frame_path) {
                self.insert_texture(key, tex.clone());
                return Some(tex);
            }
        }

        // Fallback to poster thumbnail while hover frames generate
        self.get_poster_texture(ctx, video_path)
    }

    /// Gets seekbar hover thumbnail preview corresponding to the hovered timestamp.
    /// Uses pre-extracted hover preview frames or falls back to poster thumbnail.
    pub fn get_timeline_preview(
        &self,
        ctx: &egui::Context,
        video_path: &Path,
        time_secs: f64,
        duration_secs: f64,
    ) -> Option<TextureHandle> {
        self.ensure_hover_previews(ctx, video_path, Some(duration_secs));

        let id = Self::hash_path(video_path);
        let pct = if duration_secs > 0.0 {
            (time_secs / duration_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let frame_idx = ((pct * 4.0).floor() as usize).min(3);
        let key = format!("{}_prev_{}", id, frame_idx);

        if let Some(tex) = self.textures.read().get(&key) {
            self.touch_texture(&key);
            return Some(tex.clone());
        }

        let frame_path = self.cache_dir.join(format!("{}.jpg", key));
        if frame_path.exists() {
            if let Some(tex) = Self::load_image_file(ctx, &key, &frame_path) {
                self.insert_texture(key, tex.clone());
                return Some(tex);
            }
        }

        // Smooth fallback to poster thumbnail if preview frames are still extracting
        self.get_poster_texture(ctx, video_path)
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
}
