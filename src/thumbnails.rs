use directories::ProjectDirs;
use parking_lot::{Condvar, Mutex, RwLock};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Toolkit-agnostic decoded RGBA8 image buffer for GTK texture upload and custom drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[cfg(test)]
impl DecodedImage {
    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
}

/// Normalized UV crop rectangle in `[0.0, 1.0]` coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedRect {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl NormalizedRect {
    pub const FULL: Self = Self {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
    };

    pub fn from_min_max(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailKind {
    Poster,
    HoverClip,
    TimelineSheet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum JobPriority {
    PosterBackground = 0,
    PosterVisible = 1,
    HoverClip = 2,
    TimelineSheet = 3,
    WarmCache = 4,
}

pub struct ThumbnailJob {
    pub video_path: PathBuf,
    pub duration_secs: Option<f64>,
    pub kind: ThumbnailKind,
    pub job_key: String,
    priority: JobPriority,
    poster_generation: u64,
    warm_only: bool,
}

struct TimelineFrameRequest {
    video_path: PathBuf,
    time_secs: f64,
    job_key: String,
}

struct TimelineSlotState {
    req: Option<TimelineFrameRequest>,
    shutdown: bool,
}

#[derive(Default)]
struct JobQueue {
    warm_cache: VecDeque<ThumbnailJob>,
    timeline_sheet: VecDeque<ThumbnailJob>,
    hover_clip: VecDeque<ThumbnailJob>,
    poster_visible: VecDeque<ThumbnailJob>,
    poster_background: VecDeque<ThumbnailJob>,
    poster_generation: u64,
    shutdown: bool,
}

impl JobQueue {
    fn push(&mut self, job: ThumbnailJob) {
        if self.shutdown {
            return;
        }
        match job.priority {
            JobPriority::WarmCache => self.warm_cache.push_back(job),
            JobPriority::TimelineSheet => self.timeline_sheet.push_back(job),
            JobPriority::HoverClip => self.hover_clip.push_back(job),
            JobPriority::PosterVisible => self.poster_visible.push_back(job),
            JobPriority::PosterBackground => self.poster_background.push_back(job),
        }
    }

    fn pop(&mut self) -> Option<ThumbnailJob> {
        loop {
            if let Some(j) = self.warm_cache.pop_front() {
                return Some(j);
            }
            if let Some(j) = self.timeline_sheet.pop_front() {
                return Some(j);
            }
            if let Some(j) = self.hover_clip.pop_front() {
                return Some(j);
            }
            if let Some(j) = self.poster_visible.pop_front() {
                if j.kind == ThumbnailKind::Poster && j.poster_generation < self.poster_generation {
                    continue;
                }
                return Some(j);
            }
            if let Some(j) = self.poster_background.pop_front() {
                if j.kind == ThumbnailKind::Poster && j.poster_generation < self.poster_generation {
                    continue;
                }
                return Some(j);
            }
            return None;
        }
    }

    fn drain_stale_posters(&mut self, new_generation: u64) -> Vec<String> {
        let mut dropped_keys = Vec::new();
        let mut filter_queue = |q: &mut VecDeque<ThumbnailJob>| {
            let mut kept = VecDeque::with_capacity(q.len());
            while let Some(job) = q.pop_front() {
                if job.kind == ThumbnailKind::Poster && job.poster_generation < new_generation {
                    dropped_keys.push(job.job_key);
                } else {
                    kept.push_back(job);
                }
            }
            *q = kept;
        };
        filter_queue(&mut self.poster_visible);
        filter_queue(&mut self.poster_background);
        filter_queue(&mut self.warm_cache);
        dropped_keys
    }
}

pub const MAX_TEXTURE_CACHE_BYTES: usize = 256 * 1024 * 1024;
const MAX_DISK_CACHE_BYTES: u64 = 1024 * 1024 * 1024;
const DISK_PRUNE_TARGET_BYTES: u64 = 768 * 1024 * 1024;
pub const HOVER_CLIP_COLS: usize = 10;
pub const HOVER_CLIP_ROWS: usize = 10;
pub const HOVER_CLIP_MAX_FRAMES: usize = HOVER_CLIP_COLS * HOVER_CLIP_ROWS;
pub const HOVER_CLIP_FPS: usize = 10;
pub const HOVER_CLIP_FRAME_MS: u128 = 1000 / HOVER_CLIP_FPS as u128;

pub const TIMELINE_SHEET_COLS: usize = 5;
pub const TIMELINE_SHEET_ROWS: usize = 4;
pub const TIMELINE_SHEET_TILES: usize = TIMELINE_SHEET_COLS * TIMELINE_SHEET_ROWS;

const TILE_W: u32 = 192;
const TILE_H: u32 = 108;

/// Computes normalized UV crop rectangle for tile `tile_idx` inside a `cols x rows` sprite grid.
pub fn grid_tile_uv(tile_idx: usize, cols: usize, rows: usize) -> NormalizedRect {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let idx = tile_idx.min(cols * rows - 1);
    let col = idx % cols;
    let row = idx / cols;
    let x0 = col as f32 / cols as f32;
    let x1 = (col + 1) as f32 / cols as f32;
    let y0 = row as f32 / rows as f32;
    let y1 = (row + 1) as f32 / rows as f32;
    NormalizedRect::from_min_max(x0, y0, x1, y1)
}

/// Quantizes a timeline hover timestamp into a stable cache bucket in milliseconds.
pub fn quantize_timeline_bucket_ms(time_secs: f64, duration_secs: f64) -> u64 {
    let step_ms: f64 = if duration_secs > 0.0 && duration_secs < 45.0 {
        500.0
    } else {
        1000.0
    };
    let max_ms = if duration_secs > 0.3 {
        ((duration_secs - 0.15) * 1000.0).max(0.0)
    } else {
        0.0
    };
    let raw_ms = (time_secs.max(0.0) * 1000.0 / step_ms).round() * step_ms;
    raw_ms.clamp(0.0, max_ms) as u64
}

#[cfg(test)]
pub const STORYBOARD_TILES: usize = 10;

#[cfg(test)]
/// Computes normalized texture UV crop rectangle for tile `tile_idx` of a horizontal `total_tiles` sprite sheet.
pub fn storyboard_tile_uv(tile_idx: usize, total_tiles: usize) -> NormalizedRect {
    grid_tile_uv(tile_idx, total_tiles, 1)
}

#[cfg(has_ffmpeg_c_api)]
mod ffmpeg_ffi {
    use super::DecodedImage;
    use std::ffi::{c_char, c_int, CString};
    use std::path::Path;
    use std::sync::Arc;

    #[repr(C)]
    struct FunsyncThumbBuffer {
        rgba: *mut u8,
        width: u32,
        height: u32,
        duration_secs: f64,
    }

    #[repr(C)]
    struct FunsyncTimelineSession {
        _private: [u8; 0],
    }

    extern "C" {
        fn funsync_thumb_free_buffer(buf: *mut FunsyncThumbBuffer);
        fn funsync_thumb_extract_frame(
            path: *const c_char,
            time_secs: f64,
            accurate: c_int,
            dst_width: c_int,
            thread_count: c_int,
            out: *mut FunsyncThumbBuffer,
        ) -> c_int;
        fn funsync_thumb_extract_timeline_sheet(
            path: *const c_char,
            dur_hint: f64,
            cols: c_int,
            rows: c_int,
            tile_w: c_int,
            tile_h: c_int,
            out: *mut FunsyncThumbBuffer,
        ) -> c_int;
        fn funsync_thumb_extract_hover_clip(
            path: *const c_char,
            dur_hint: f64,
            cols: c_int,
            rows: c_int,
            tile_w: c_int,
            tile_h: c_int,
            fps: c_int,
            max_frames: c_int,
            thread_count: c_int,
            out: *mut FunsyncThumbBuffer,
            out_valid_frames: *mut c_int,
        ) -> c_int;
        fn funsync_timeline_session_new() -> *mut FunsyncTimelineSession;
        fn funsync_timeline_session_free(sess: *mut FunsyncTimelineSession);
        fn funsync_timeline_session_extract(
            sess: *mut FunsyncTimelineSession,
            path: *const c_char,
            time_secs: f64,
            dst_width: c_int,
            thread_count: c_int,
            out: *mut FunsyncThumbBuffer,
        ) -> c_int;
    }

    fn path_to_cstring(path: &Path) -> Option<CString> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            CString::new(path.as_os_str().as_bytes()).ok()
        }
        #[cfg(not(unix))]
        {
            CString::new(path.to_str()?.as_bytes()).ok()
        }
    }

    unsafe fn take_buffer(buf: &mut FunsyncThumbBuffer) -> Option<(DecodedImage, f64)> {
        if buf.rgba.is_null() || buf.width == 0 || buf.height == 0 {
            funsync_thumb_free_buffer(buf);
            return None;
        }
        let len = (buf.width as usize)
            .checked_mul(buf.height as usize)?
            .checked_mul(4)?;
        let vec = std::slice::from_raw_parts(buf.rgba, len).to_vec();
        let dur = buf.duration_secs;
        let width = buf.width;
        let height = buf.height;
        funsync_thumb_free_buffer(buf);
        Some((
            DecodedImage {
                width,
                height,
                rgba: Arc::new(vec),
            },
            dur,
        ))
    }

    pub fn extract_frame(
        video_path: &Path,
        time_secs: f64,
        accurate: bool,
        dst_width: u32,
        thread_count: usize,
    ) -> Option<(DecodedImage, f64)> {
        let c_path = path_to_cstring(video_path)?;
        let mut buf = FunsyncThumbBuffer {
            rgba: std::ptr::null_mut(),
            width: 0,
            height: 0,
            duration_secs: 0.0,
        };
        let rc = unsafe {
            funsync_thumb_extract_frame(
                c_path.as_ptr(),
                time_secs,
                if accurate { 1 } else { 0 },
                dst_width as c_int,
                thread_count as c_int,
                &mut buf,
            )
        };
        if rc != 0 {
            unsafe { funsync_thumb_free_buffer(&mut buf) };
            return None;
        }
        unsafe { take_buffer(&mut buf) }
    }

    pub fn extract_timeline_sheet(
        video_path: &Path,
        dur_hint: f64,
        cols: usize,
        rows: usize,
        tile_w: u32,
        tile_h: u32,
    ) -> Option<(DecodedImage, f64)> {
        let c_path = path_to_cstring(video_path)?;
        let mut buf = FunsyncThumbBuffer {
            rgba: std::ptr::null_mut(),
            width: 0,
            height: 0,
            duration_secs: 0.0,
        };
        let rc = unsafe {
            funsync_thumb_extract_timeline_sheet(
                c_path.as_ptr(),
                dur_hint,
                cols as c_int,
                rows as c_int,
                tile_w as c_int,
                tile_h as c_int,
                &mut buf,
            )
        };
        if rc != 0 {
            unsafe { funsync_thumb_free_buffer(&mut buf) };
            return None;
        }
        unsafe { take_buffer(&mut buf) }
    }

    pub struct HoverClipParams {
        pub cols: usize,
        pub rows: usize,
        pub tile_w: u32,
        pub tile_h: u32,
        pub fps: usize,
        pub max_frames: usize,
        pub thread_count: usize,
    }

    pub fn extract_hover_clip(
        video_path: &Path,
        dur_hint: f64,
        params: HoverClipParams,
    ) -> Option<(DecodedImage, usize, f64)> {
        let c_path = path_to_cstring(video_path)?;
        let mut buf = FunsyncThumbBuffer {
            rgba: std::ptr::null_mut(),
            width: 0,
            height: 0,
            duration_secs: 0.0,
        };
        let mut valid_frames: c_int = 0;
        let rc = unsafe {
            funsync_thumb_extract_hover_clip(
                c_path.as_ptr(),
                dur_hint,
                params.cols as c_int,
                params.rows as c_int,
                params.tile_w as c_int,
                params.tile_h as c_int,
                params.fps as c_int,
                params.max_frames as c_int,
                params.thread_count as c_int,
                &mut buf,
                &mut valid_frames,
            )
        };
        if rc != 0 || valid_frames <= 0 {
            unsafe { funsync_thumb_free_buffer(&mut buf) };
            return None;
        }
        let (img, dur) = unsafe { take_buffer(&mut buf)? };
        Some((img, valid_frames as usize, dur))
    }

    pub struct TimelineSession {
        raw: *mut FunsyncTimelineSession,
    }

    impl TimelineSession {
        pub fn new() -> Self {
            Self {
                raw: unsafe { funsync_timeline_session_new() },
            }
        }

        pub fn extract(
            &mut self,
            video_path: &Path,
            time_secs: f64,
            dst_width: u32,
            thread_count: usize,
        ) -> Option<(DecodedImage, f64)> {
            if self.raw.is_null() {
                return None;
            }
            let c_path = path_to_cstring(video_path)?;
            let mut buf = FunsyncThumbBuffer {
                rgba: std::ptr::null_mut(),
                width: 0,
                height: 0,
                duration_secs: 0.0,
            };
            let rc = unsafe {
                funsync_timeline_session_extract(
                    self.raw,
                    c_path.as_ptr(),
                    time_secs,
                    dst_width as c_int,
                    thread_count as c_int,
                    &mut buf,
                )
            };
            if rc != 0 {
                unsafe { funsync_thumb_free_buffer(&mut buf) };
                return None;
            }
            unsafe { take_buffer(&mut buf) }
        }
    }

    impl Drop for TimelineSession {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { funsync_timeline_session_free(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }
}

struct CacheEntry {
    img: DecodedImage,
    bytes: usize,
    stamp: u64,
}

struct TextureCache {
    map: HashMap<String, CacheEntry>,
    order: VecDeque<(u64, String)>,
    next_stamp: u64,
    total_bytes: usize,
    max_bytes: usize,
}

impl TextureCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            next_stamp: 0,
            total_bytes: 0,
            max_bytes: max_bytes.max(1),
        }
    }

    fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn get(&mut self, key: &str) -> Option<DecodedImage> {
        let entry = self.map.get_mut(key)?;
        self.next_stamp = self.next_stamp.wrapping_add(1);
        entry.stamp = self.next_stamp;
        let img = entry.img.clone();
        self.order.push_back((entry.stamp, key.to_string()));
        if self.order.len() > self.map.len() * 4 + 128 {
            self.compact_order();
        }
        Some(img)
    }

    fn compact_order(&mut self) {
        let target_len = self.map.len() * 2;
        while self.order.len() > target_len {
            let Some((stamp, key)) = self.order.pop_front() else {
                break;
            };
            if self.map.get(&key).is_some_and(|e| e.stamp == stamp) {
                self.order.push_back((stamp, key));
                break;
            }
        }
    }

    fn insert(&mut self, key: String, img: DecodedImage) {
        let bytes = (img.width as usize)
            .saturating_mul(img.height as usize)
            .saturating_mul(4)
            .max(img.rgba.len())
            .max(1);
        self.next_stamp = self.next_stamp.wrapping_add(1);
        let stamp = self.next_stamp;
        if let Some(old) = self.map.insert(
            key.clone(),
            CacheEntry {
                img,
                bytes,
                stamp,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.order.push_back((stamp, key));

        while self.total_bytes > self.max_bytes && self.map.len() > 1 {
            let Some((pop_stamp, pop_key)) = self.order.pop_front() else {
                break;
            };
            if self.map.get(&pop_key).is_some_and(|e| e.stamp == pop_stamp) {
                if let Some(removed) = self.map.remove(&pop_key) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                }
            }
        }
        if self.order.len() > self.map.len() * 4 + 128 {
            self.compact_order();
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    #[cfg(test)]
    fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes.max(1);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

#[derive(Default)]
struct DiskCacheTracker {
    known_keys: HashSet<String>,
    file_count: usize,
    total_bytes: u64,
    initialized: bool,
    pruning: bool,
}

type ReadyCallback = Arc<RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>;
type LatestTimelineSlot = Arc<(Mutex<TimelineSlotState>, Condvar)>;
type SharedJobQueue = Arc<(Mutex<JobQueue>, Condvar)>;
type PathHashCache = RwLock<HashMap<PathBuf, (Instant, String)>>;

pub struct ThumbnailManager {
    cache_dir: PathBuf,
    job_queue: SharedJobQueue,
    poster_generation: AtomicU64,
    // O(1) byte-budgeted in-memory LRU cache of decoded RGBA images
    cache: Arc<Mutex<TextureCache>>,
    // Valid frame count per hover preview clip (`1..=100`)
    clip_frame_counts: Arc<RwLock<HashMap<String, usize>>>,
    // Track jobs queued or in-flight to prevent duplicate queueing
    pending: Arc<RwLock<HashSet<String>>>,
    // Cooldown backoff for paths whose ffmpeg extraction failed
    failed_until: Arc<RwLock<HashMap<String, Instant>>>,
    // Single-slot latest-wins request for on-demand exact timeline hover frames
    timeline_req: LatestTimelineSlot,
    // Background-indexed disk keys & byte totals to avoid UI-thread exists()/read_dir() calls
    disk_tracker: Arc<RwLock<DiskCacheTracker>>,
    // Short-TTL path hash cache avoiding repeated stat()/canonicalize() on UI hover
    path_hash_cache: PathHashCache,
    // Saved UI wakeup callback invoked upon thumbnail generation
    on_ready: ReadyCallback,
}

impl Drop for ThumbnailManager {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.job_queue;
            let mut q = lock.lock();
            q.shutdown = true;
            cvar.notify_all();
        }
        {
            let (lock, cvar) = &*self.timeline_req;
            let mut s = lock.lock();
            s.shutdown = true;
            cvar.notify_all();
        }
    }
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
        Self::with_cache_dir(cache_dir)
    }

    pub fn with_cache_dir(cache_dir: PathBuf) -> Arc<Self> {
        let _ = fs::create_dir_all(&cache_dir);

        let job_queue: SharedJobQueue = Arc::new((Mutex::new(JobQueue::default()), Condvar::new()));
        let on_ready: ReadyCallback = Arc::new(RwLock::new(None));
        let cache = Arc::new(Mutex::new(TextureCache::new(MAX_TEXTURE_CACHE_BYTES)));
        let clip_frame_counts = Arc::new(RwLock::new(HashMap::new()));
        let pending = Arc::new(RwLock::new(HashSet::new()));
        let failed_until: Arc<RwLock<HashMap<String, Instant>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let timeline_req: LatestTimelineSlot = Arc::new((
            Mutex::new(TimelineSlotState {
                req: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let disk_tracker = Arc::new(RwLock::new(DiskCacheTracker::default()));

        let mgr = Arc::new(Self {
            cache_dir,
            job_queue,
            poster_generation: AtomicU64::new(0),
            cache,
            clip_frame_counts,
            pending,
            failed_until,
            timeline_req,
            disk_tracker,
            path_hash_cache: RwLock::new(HashMap::new()),
            on_ready,
        });

        // One-shot startup scan: seeds known_keys + disk byte stats and enforces MAX_DISK_CACHE_BYTES.
        {
            let cache_dir_scan = mgr.cache_dir.clone();
            let tracker_scan = mgr.disk_tracker.clone();
            std::thread::Builder::new()
                .name("thumb-disk-index".into())
                .spawn(move || {
                    Self::scan_and_prune_disk_cache(&cache_dir_scan, &tracker_scan);
                })
                .ok();
        }

        let num_workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(4, 8);

        for _ in 0..num_workers {
            let queue = mgr.job_queue.clone();
            let cache_dir_clone = mgr.cache_dir.clone();
            let cache_clone = mgr.cache.clone();
            let on_ready_clone = mgr.on_ready.clone();
            let pending_clone = mgr.pending.clone();
            let failed_clone = mgr.failed_until.clone();
            let tracker_clone = mgr.disk_tracker.clone();
            let counts_clone = mgr.clip_frame_counts.clone();

            std::thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, cvar) = &*queue;
                        let mut guard = lock.lock();
                        loop {
                            if let Some(j) = guard.pop() {
                                break j;
                            }
                            if guard.shutdown {
                                return;
                            }
                            cvar.wait(&mut guard);
                        }
                    };

                    let id = Self::hash_path(&job.video_path);
                    let mut cached_img: Option<DecodedImage> = None;

                    let ok = match job.kind {
                        ThumbnailKind::Poster => {
                            let poster_path = cache_dir_clone.join(format!("{}_poster.jpg", id));
                            if poster_path.exists() {
                                if let Some(img) = Self::load_image_file(&poster_path) {
                                    cached_img = Some(img);
                                    true
                                } else {
                                    Self::remove_corrupt_disk_entry(
                                        &tracker_clone,
                                        &job.job_key,
                                        &poster_path,
                                    );
                                    cached_img = Self::extract_poster_decoded(
                                        &job.video_path,
                                        job.duration_secs,
                                        &poster_path,
                                    );
                                    if cached_img.is_some() {
                                        Self::record_disk_file_added(
                                            &cache_dir_clone,
                                            &tracker_clone,
                                            &job.job_key,
                                            &poster_path,
                                        );
                                    }
                                    cached_img.is_some()
                                }
                            } else if job.warm_only {
                                false
                            } else {
                                cached_img = Self::extract_poster_decoded(
                                    &job.video_path,
                                    job.duration_secs,
                                    &poster_path,
                                );
                                if cached_img.is_some() {
                                    Self::record_disk_file_added(
                                        &cache_dir_clone,
                                        &tracker_clone,
                                        &job.job_key,
                                        &poster_path,
                                    );
                                }
                                cached_img.is_some()
                            }
                        }
                        ThumbnailKind::HoverClip => {
                            let clip_path = cache_dir_clone.join(format!("{}_clip10.jpg", id));
                            let meta_path = cache_dir_clone.join(format!("{}_clip10.meta", id));
                            let loaded_from_disk = if clip_path.exists() && meta_path.exists() {
                                if let (Some(img), Ok(raw)) = (
                                    Self::load_image_file(&clip_path),
                                    fs::read_to_string(&meta_path),
                                ) {
                                    if let Ok(n) = raw.trim().parse::<usize>() {
                                        counts_clone.write().insert(
                                            job.job_key.clone(),
                                            n.clamp(1, HOVER_CLIP_MAX_FRAMES),
                                        );
                                    }
                                    cached_img = Some(img);
                                    true
                                } else {
                                    Self::remove_corrupt_disk_entry(
                                        &tracker_clone,
                                        &job.job_key,
                                        &clip_path,
                                    );
                                    let _ = fs::remove_file(&meta_path);
                                    false
                                }
                            } else {
                                false
                            };
                            if loaded_from_disk {
                                true
                            } else if job.warm_only && !clip_path.exists() && !meta_path.exists() {
                                false
                            } else {
                                match Self::extract_hover_clip_decoded(
                                    &job.video_path,
                                    job.duration_secs,
                                    &clip_path,
                                    &meta_path,
                                ) {
                                    Some((img, n)) => {
                                        counts_clone.write().insert(job.job_key.clone(), n);
                                        Self::record_disk_file_added(
                                            &cache_dir_clone,
                                            &tracker_clone,
                                            &job.job_key,
                                            &clip_path,
                                        );
                                        cached_img = Some(img);
                                        true
                                    }
                                    None => false,
                                }
                            }
                        }
                        ThumbnailKind::TimelineSheet => {
                            let sheet_path = cache_dir_clone.join(format!("{}_tl20.jpg", id));
                            let loaded_from_disk = if sheet_path.exists() {
                                if let Some(img) = Self::load_image_file(&sheet_path) {
                                    cached_img = Some(img);
                                    true
                                } else {
                                    Self::remove_corrupt_disk_entry(
                                        &tracker_clone,
                                        &job.job_key,
                                        &sheet_path,
                                    );
                                    false
                                }
                            } else {
                                false
                            };
                            if loaded_from_disk {
                                true
                            } else {
                                cached_img = Self::extract_timeline_sheet_decoded(
                                    &job.video_path,
                                    job.duration_secs,
                                    &sheet_path,
                                );
                                if cached_img.is_some() {
                                    Self::record_disk_file_added(
                                        &cache_dir_clone,
                                        &tracker_clone,
                                        &job.job_key,
                                        &sheet_path,
                                    );
                                }
                                cached_img.is_some()
                            }
                        }
                    };

                    if let Some(img) = cached_img {
                        cache_clone.lock().insert(job.job_key.clone(), img);
                    }
                    pending_clone.write().remove(&job.job_key);
                    if ok {
                        failed_clone.write().remove(&job.job_key);
                        if let Some(cb) = on_ready_clone.read().as_ref() {
                            cb();
                        }
                    } else if !job.warm_only {
                        failed_clone
                            .write()
                            .insert(job.job_key, Instant::now() + Duration::from_secs(60));
                    }
                }
            });
        }

        // Dedicated latest-wins worker for exact-timestamp timeline hover thumbnails
        {
            let slot = mgr.timeline_req.clone();
            let cache_dir_clone = mgr.cache_dir.clone();
            let cache_clone = mgr.cache.clone();
            let failed_clone = mgr.failed_until.clone();
            let tracker_clone = mgr.disk_tracker.clone();
            let on_ready_clone = mgr.on_ready.clone();
            std::thread::spawn(move || {
                #[cfg(has_ffmpeg_c_api)]
                let mut session = ffmpeg_ffi::TimelineSession::new();
                let (lock, cvar) = &*slot;
                loop {
                    let req = {
                        let mut guard = lock.lock();
                        loop {
                            if let Some(r) = guard.req.take() {
                                break r;
                            }
                            if guard.shutdown {
                                return;
                            }
                            cvar.wait(&mut guard);
                        }
                    };

                    let out_path = cache_dir_clone.join(format!("{}.jpg", req.job_key));
                    let mut cached_img: Option<DecodedImage> = None;
                    let loaded_disk = if out_path.exists() {
                        if let Some(img) = Self::load_image_file(&out_path) {
                            cached_img = Some(img);
                            true
                        } else {
                            Self::remove_corrupt_disk_entry(
                                &tracker_clone,
                                &req.job_key,
                                &out_path,
                            );
                            false
                        }
                    } else {
                        false
                    };
                    let ok = if loaded_disk {
                        true
                    } else {
                        #[cfg(has_ffmpeg_c_api)]
                        let from_c = session
                            .extract(&req.video_path, req.time_secs, 320, 2)
                            .and_then(|(img, dur)| {
                                if dur > 0.0 {
                                    crate::library::cache_video_duration(&req.video_path, dur);
                                }
                                if Self::save_rgba_as_jpeg_atomic(&img, &out_path, 85) {
                                    Some(img)
                                } else {
                                    None
                                }
                            });
                        #[cfg(not(has_ffmpeg_c_api))]
                        let from_c: Option<DecodedImage> = None;

                        if let Some(img) = from_c {
                            Self::record_disk_file_added(
                                &cache_dir_clone,
                                &tracker_clone,
                                &req.job_key,
                                &out_path,
                            );
                            cached_img = Some(img);
                            true
                        } else if Self::extract_frame(&req.video_path, req.time_secs, &out_path, true)
                        {
                            Self::record_disk_file_added(
                                &cache_dir_clone,
                                &tracker_clone,
                                &req.job_key,
                                &out_path,
                            );
                            cached_img = Self::load_image_file(&out_path);
                            cached_img.is_some()
                        } else {
                            false
                        }
                    };

                    if let Some(img) = cached_img {
                        cache_clone.lock().insert(req.job_key.clone(), img);
                    }

                    if ok {
                        failed_clone.write().remove(&req.job_key);
                        if let Some(cb) = on_ready_clone.read().as_ref() {
                            cb();
                        }
                    } else {
                        failed_clone
                            .write()
                            .insert(req.job_key, Instant::now() + Duration::from_secs(60));
                    }
                }
            });
        }

        mgr
    }

    #[cfg(test)]
    fn new_headless(cache_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            cache_dir,
            job_queue: Arc::new((Mutex::new(JobQueue::default()), Condvar::new())),
            poster_generation: AtomicU64::new(0),
            cache: Arc::new(Mutex::new(TextureCache::new(MAX_TEXTURE_CACHE_BYTES))),
            clip_frame_counts: Arc::new(RwLock::new(HashMap::new())),
            pending: Arc::new(RwLock::new(HashSet::new())),
            failed_until: Arc::new(RwLock::new(HashMap::new())),
            timeline_req: Arc::new((
                Mutex::new(TimelineSlotState {
                    req: None,
                    shutdown: false,
                }),
                Condvar::new(),
            )),
            disk_tracker: Arc::new(RwLock::new(DiskCacheTracker::default())),
            path_hash_cache: RwLock::new(HashMap::new()),
            on_ready: Arc::new(RwLock::new(None)),
        })
    }

    fn scan_and_prune_disk_cache(cache_dir: &Path, tracker: &RwLock<DiskCacheTracker>) {
        let mut count = 0usize;
        let mut total_bytes = 0u64;
        let mut known_jpgs: HashSet<String> = HashSet::new();
        let mut known_metas: HashSet<String> = HashSet::new();
        let mut entries_with_mtime: Vec<(PathBuf, u64, std::time::SystemTime, Option<String>)> =
            Vec::new();

        if let Ok(entries) = fs::read_dir(cache_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let len = meta.len();
                count += 1;
                total_bytes = total_bytes.saturating_add(len);
                let name = entry.file_name().to_string_lossy().to_string();
                let key_opt = if let Some(stem) = name.strip_suffix(".jpg") {
                    if !stem.ends_with(".tmp") {
                        known_jpgs.insert(stem.to_string());
                        Some(stem.to_string())
                    } else {
                        None
                    }
                } else if let Some(stem) = name.strip_suffix(".meta") {
                    if !stem.ends_with(".tmp") {
                        known_metas.insert(stem.to_string());
                    }
                    None
                } else {
                    None
                };
                let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                entries_with_mtime.push((path, len, modified, key_opt));
            }
        }

        if total_bytes > MAX_DISK_CACHE_BYTES {
            entries_with_mtime.sort_by_key(|(_, _, mtime, _)| *mtime);
            for (path, len, _, key_opt) in entries_with_mtime {
                if total_bytes <= DISK_PRUNE_TARGET_BYTES {
                    break;
                }
                if fs::remove_file(&path).is_ok() {
                    count = count.saturating_sub(1);
                    total_bytes = total_bytes.saturating_sub(len);
                    if let Some(k) = key_opt {
                        known_jpgs.remove(&k);
                    }
                }
            }
        }

        known_jpgs.retain(|k| !k.ends_with("_clip10") || known_metas.contains(k));

        let mut g = tracker.write();
        g.known_keys = known_jpgs;
        g.file_count = count;
        g.total_bytes = total_bytes;
        g.initialized = true;
        g.pruning = false;
    }

    fn remove_corrupt_disk_entry(
        tracker: &RwLock<DiskCacheTracker>,
        key: &str,
        path: &Path,
    ) {
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(path).is_ok() {
            let mut g = tracker.write();
            g.known_keys.remove(key);
            g.file_count = g.file_count.saturating_sub(1);
            g.total_bytes = g.total_bytes.saturating_sub(len);
        } else {
            tracker.write().known_keys.remove(key);
        }
    }

    fn record_disk_file_added(
        cache_dir: &Path,
        tracker: &Arc<RwLock<DiskCacheTracker>>,
        key: &str,
        path: &Path,
    ) {
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let needs_prune = {
            let mut g = tracker.write();
            if g.known_keys.insert(key.to_string()) {
                g.file_count += 1;
            }
            g.total_bytes = g.total_bytes.saturating_add(len);
            if g.total_bytes > MAX_DISK_CACHE_BYTES && !g.pruning {
                g.pruning = true;
                true
            } else {
                false
            }
        };
        if needs_prune {
            let dir = cache_dir.to_path_buf();
            let tr = tracker.clone();
            std::thread::Builder::new()
                .name("thumb-disk-prune".into())
                .spawn(move || {
                    Self::scan_and_prune_disk_cache(&dir, &tr);
                })
                .ok();
        }
    }

    /// Registers a UI callback invoked on thumbnail worker completion so GTK can refresh visible cards.
    pub fn set_ready_callback<F>(&self, cb: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *self.on_ready.write() = Some(Arc::new(cb));
    }

    #[allow(dead_code)]
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Returns `(cached_file_count, total_bytes)` for thumbnails on disk without blocking UI.
    pub fn cache_stats(&self) -> (usize, u64) {
        let g = self.disk_tracker.read();
        (g.file_count, g.total_bytes)
    }

    /// Clears cached thumbnails from disk and memory, returning removed file count.
    pub fn clear_cache(&self) -> anyhow::Result<usize> {
        let mut removed = 0usize;
        if self.cache_dir.exists() {
            for entry in fs::read_dir(&self.cache_dir)?.flatten() {
                let path = entry.path();
                if path.is_file() && fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
        {
            let mut q = self.job_queue.0.lock();
            q.warm_cache.clear();
            q.timeline_sheet.clear();
            q.hover_clip.clear();
            q.poster_visible.clear();
            q.poster_background.clear();
            q.poster_generation = q.poster_generation.wrapping_add(1);
            self.poster_generation.store(q.poster_generation, Ordering::Release);
        }
        self.cache.lock().clear();
        self.clip_frame_counts.write().clear();
        self.pending.write().clear();
        self.failed_until.write().clear();
        self.path_hash_cache.write().clear();
        self.timeline_req.0.lock().req = None;
        {
            let mut g = self.disk_tracker.write();
            g.known_keys.clear();
            g.file_count = 0;
            g.total_bytes = 0;
            g.initialized = true;
            g.pruning = false;
        }
        Ok(removed)
    }

    fn hash_path(path: &Path) -> String {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let (size, mtime_ms) = fs::metadata(&canon)
            .or_else(|_| fs::metadata(path))
            .ok()
            .map(|m| {
                let sz = m.len();
                let mt = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                (sz, mt)
            })
            .unwrap_or((0, 0));

        let mut hash: u64 = 0xcbf29ce484222325;
        for &b in canon.to_string_lossy().as_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        for &b in &size.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        for &b in &mtime_ms.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        format!("{:016x}", hash)
    }

    fn hash_for_path(&self, path: &Path) -> String {
        {
            let map = self.path_hash_cache.read();
            if let Some((ts, id)) = map.get(path) {
                if ts.elapsed() < Duration::from_secs(5) {
                    return id.clone();
                }
            }
        }
        let id = Self::hash_path(path);
        let mut map = self.path_hash_cache.write();
        if map.len() > 2048 {
            map.clear();
        }
        map.insert(path.to_path_buf(), (Instant::now(), id.clone()));
        id
    }

    fn save_rgba_as_jpeg_atomic(img: &DecodedImage, out_path: &Path, quality: u8) -> bool {
        thread_local! {
            static RGB_SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let tmp_path = out_path.with_extension("tmp.jpg");
        let ok = RGB_SCRATCH.with(|cell| {
            let mut rgb = cell.borrow_mut();
            let needed = (img.width as usize) * (img.height as usize) * 3;
            rgb.clear();
            rgb.reserve(needed);
            for px in img.rgba.as_chunks::<4>().0 {
                rgb.push(px[0]);
                rgb.push(px[1]);
                rgb.push(px[2]);
            }
            (|| -> Option<()> {
                let file = fs::File::create(&tmp_path).ok()?;
                let mut writer = BufWriter::new(file);
                let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, quality);
                image::ImageEncoder::write_image(
                    encoder,
                    &rgb,
                    img.width,
                    img.height,
                    image::ExtendedColorType::Rgb8,
                )
                .ok()?;
                writer.flush().ok()?;
                Some(())
            })()
            .is_some()
        });

        if ok && fs::rename(&tmp_path, out_path).is_ok() {
            return true;
        }
        let _ = fs::remove_file(&tmp_path);
        false
    }

    fn extract_poster_decoded(
        video_path: &Path,
        duration_secs: Option<f64>,
        out_path: &Path,
    ) -> Option<DecodedImage> {
        #[cfg(has_ffmpeg_c_api)]
        {
            let time_hint = duration_secs
                .filter(|&d| d > 0.0)
                .map(|d| 15.0_f64.min(d * 0.15).max(1.0))
                .unwrap_or(-1.0);
            if let Some((img, dur)) = ffmpeg_ffi::extract_frame(video_path, time_hint, false, 320, 1)
            {
                if dur > 0.0 {
                    crate::library::cache_video_duration(video_path, dur);
                }
                if Self::save_rgba_as_jpeg_atomic(&img, out_path, 85) {
                    return Some(img);
                }
            }
        }

        let poster_time = duration_secs
            .filter(|&d| d > 0.0)
            .map(|d| 15.0_f64.min(d * 0.15).max(1.0))
            .unwrap_or(5.0);
        if Self::extract_frame(video_path, poster_time, out_path, false)
            || (duration_secs.is_none() && Self::extract_frame(video_path, 0.5, out_path, false))
        {
            return Self::load_image_file(out_path);
        }
        None
    }

    /// Atomically extracts a single frame thumbnail using `ffmpeg`.
    /// When `accurate` is `true`, seeks accurately to `time_secs` for timeline hover accuracy.
    fn extract_frame(video_path: &Path, time_secs: f64, out_path: &Path, accurate: bool) -> bool {
        #[cfg(has_ffmpeg_c_api)]
        {
            let threads = if accurate { 2 } else { 1 };
            if let Some((img, dur)) =
                ffmpeg_ffi::extract_frame(video_path, time_secs.max(0.0), accurate, 320, threads)
            {
                if dur > 0.0 {
                    crate::library::cache_video_duration(video_path, dur);
                }
                if Self::save_rgba_as_jpeg_atomic(&img, out_path, 85) {
                    return true;
                }
            }
        }

        let tmp_path = out_path.with_extension("tmp.jpg");
        let time_arg = format!("{:.3}", time_secs.max(0.0));
        let mut cmd = Command::new("ffmpeg");
        if accurate {
            cmd.args(["-probesize", "262144", "-analyzeduration", "500000", "-threads", "2"]);
        } else {
            cmd.args([
                "-probesize",
                "131072",
                "-analyzeduration",
                "200000",
                "-threads",
                "1",
                "-skip_frame",
                "nokey",
                "-noaccurate_seek",
            ]);
        }
        let ok = cmd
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
            .arg(&tmp_path)
            .output()
            .map(|o| o.status.success() && fs::metadata(&tmp_path).is_ok_and(|m| m.len() > 0))
            .unwrap_or(false);

        if ok {
            return fs::rename(&tmp_path, out_path).is_ok();
        }
        let _ = fs::remove_file(&tmp_path);
        false
    }

    fn extract_hover_clip_decoded(
        video_path: &Path,
        duration_secs: Option<f64>,
        out_path: &Path,
        meta_path: &Path,
    ) -> Option<(DecodedImage, usize)> {
        #[cfg(has_ffmpeg_c_api)]
        {
            let dur_hint = duration_secs.filter(|&d| d > 0.0).unwrap_or(0.0);
            if let Some((img, valid_frames, dur)) = ffmpeg_ffi::extract_hover_clip(
                video_path,
                dur_hint,
                ffmpeg_ffi::HoverClipParams {
                    cols: HOVER_CLIP_COLS,
                    rows: HOVER_CLIP_ROWS,
                    tile_w: TILE_W,
                    tile_h: TILE_H,
                    fps: HOVER_CLIP_FPS,
                    max_frames: HOVER_CLIP_MAX_FRAMES,
                    thread_count: 2,
                },
            ) {
                if dur > 0.0 {
                    crate::library::cache_video_duration(video_path, dur);
                }
                let tmp_meta = meta_path.with_extension("tmp.meta");
                if fs::write(&tmp_meta, format!("{valid_frames}")).is_ok()
                    && fs::rename(&tmp_meta, meta_path).is_ok()
                    && Self::save_rgba_as_jpeg_atomic(&img, out_path, 80)
                {
                    return Some((img, valid_frames));
                }
                let _ = fs::remove_file(&tmp_meta);
            }
        }

        let dur = duration_secs
            .filter(|&d| d > 0.0)
            .or_else(|| crate::library::probe_video_duration(video_path))
            .unwrap_or(30.0);
        let valid_frames = Self::extract_hover_clip_cli(video_path, dur, out_path, meta_path)?;
        let img = Self::load_image_file(out_path)?;
        Some((img, valid_frames))
    }

    /// Extracts a continuous 10-second `10fps` hover preview clip as a `10x10` JPEG sheet.
    /// Returns the exact number of valid frames encoded (`1..=100`).
    #[cfg_attr(not(test), allow(dead_code))]
    fn extract_hover_clip(
        video_path: &Path,
        duration_secs: f64,
        out_path: &Path,
        meta_path: &Path,
    ) -> Option<usize> {
        Self::extract_hover_clip_decoded(video_path, Some(duration_secs), out_path, meta_path)
            .map(|(_, n)| n)
    }

    fn extract_hover_clip_cli(
        video_path: &Path,
        duration_secs: f64,
        out_path: &Path,
        meta_path: &Path,
    ) -> Option<usize> {
        let start_secs = if duration_secs > 14.0 {
            (duration_secs * 0.15).min((duration_secs - 10.5).max(0.0))
        } else {
            0.0
        };
        let clip_dur = (duration_secs - start_secs).clamp(0.5, 10.0);
        let tmp_jpg = out_path.with_extension("tmp.jpg");
        let tmp_meta = meta_path.with_extension("tmp.meta");

        let vf = format!(
            "fps={HOVER_CLIP_FPS},scale={TILE_W}:{TILE_H}:flags=fast_bilinear:force_original_aspect_ratio=decrease,pad={TILE_W}:{TILE_H}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,tile={HOVER_CLIP_COLS}x{HOVER_CLIP_ROWS}"
        );
        let output = Command::new("ffmpeg")
            .args([
                "-probesize",
                "131072",
                "-analyzeduration",
                "200000",
                "-threads",
                "2",
                "-noaccurate_seek",
            ])
            .arg("-ss")
            .arg(format!("{:.2}", start_secs))
            .arg("-t")
            .arg(format!("{:.2}", clip_dur))
            .arg("-i")
            .arg(video_path)
            .arg("-an")
            .arg("-sn")
            .arg("-dn")
            .arg("-vf")
            .arg(&vf)
            .arg("-frames:v")
            .arg("1")
            .arg("-q:v")
            .arg("6")
            .arg("-nostats")
            .arg("-loglevel")
            .arg("error")
            .arg("-y")
            .arg(&tmp_jpg)
            .output()
            .ok()?;

        if !output.status.success() || !fs::metadata(&tmp_jpg).is_ok_and(|m| m.len() > 0) {
            let _ = fs::remove_file(&tmp_jpg);
            return None;
        }

        let valid_frames =
            ((clip_dur * HOVER_CLIP_FPS as f64).floor() as usize).clamp(1, HOVER_CLIP_MAX_FRAMES);

        if fs::write(&tmp_meta, format!("{valid_frames}")).is_ok()
            && fs::rename(&tmp_meta, meta_path).is_ok()
            && fs::rename(&tmp_jpg, out_path).is_ok()
        {
            Some(valid_frames)
        } else {
            let _ = fs::remove_file(&tmp_meta);
            let _ = fs::remove_file(&tmp_jpg);
            None
        }
    }

    fn extract_timeline_sheet_decoded(
        video_path: &Path,
        duration_secs: Option<f64>,
        out_path: &Path,
    ) -> Option<DecodedImage> {
        #[cfg(has_ffmpeg_c_api)]
        {
            let dur_hint = duration_secs.filter(|&d| d > 0.0).unwrap_or(0.0);
            if let Some((img, dur)) = ffmpeg_ffi::extract_timeline_sheet(
                video_path,
                dur_hint,
                TIMELINE_SHEET_COLS,
                TIMELINE_SHEET_ROWS,
                TILE_W,
                TILE_H,
            ) {
                if dur > 0.0 {
                    crate::library::cache_video_duration(video_path, dur);
                }
                if Self::save_rgba_as_jpeg_atomic(&img, out_path, 85) {
                    return Some(img);
                }
            }
        }

        let dur = duration_secs
            .filter(|&d| d > 0.0)
            .or_else(|| crate::library::probe_video_duration(video_path))
            .unwrap_or(30.0);
        if Self::extract_timeline_sheet_cli(video_path, dur, out_path) {
            return Self::load_image_file(out_path);
        }
        None
    }

    /// Single-pass `5x4` (`20`-tile) evenly spaced storyboard sheet using even `192x108` tiles.
    #[cfg_attr(not(test), allow(dead_code))]
    fn extract_timeline_sheet(video_path: &Path, duration_secs: f64, out_path: &Path) -> bool {
        Self::extract_timeline_sheet_decoded(video_path, Some(duration_secs), out_path).is_some()
    }

    fn extract_timeline_sheet_cli(video_path: &Path, duration_secs: f64, out_path: &Path) -> bool {
        let tmp_path = out_path.with_extension("tmp.jpg");
        let mut cmd = Command::new("ffmpeg");
        let mut filter_parts =
            Vec::with_capacity(TIMELINE_SHEET_TILES + TIMELINE_SHEET_ROWS + 1);

        for i in 0..TIMELINE_SHEET_TILES {
            let pct = 0.02 + (i as f64 / (TIMELINE_SHEET_TILES - 1).max(1) as f64) * 0.96;
            let ts = (duration_secs * pct).max(0.05);
            cmd.args([
                "-probesize",
                "131072",
                "-analyzeduration",
                "200000",
                "-threads",
                "1",
                "-skip_frame",
                "nokey",
                "-noaccurate_seek",
            ])
            .arg("-ss")
            .arg(format!("{:.2}", ts))
            .arg("-i")
            .arg(video_path);
            filter_parts.push(format!(
                "[{i}:v]scale={TILE_W}:{TILE_H}:flags=fast_bilinear:force_original_aspect_ratio=decrease,pad={TILE_W}:{TILE_H}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1[v{i}]"
            ));
        }

        let mut vstack_inputs = String::new();
        for row in 0..TIMELINE_SHEET_ROWS {
            let mut row_inputs = String::new();
            for col in 0..TIMELINE_SHEET_COLS {
                let idx = row * TIMELINE_SHEET_COLS + col;
                row_inputs.push_str(&format!("[v{idx}]"));
            }
            filter_parts.push(format!("{row_inputs}hstack=inputs={TIMELINE_SHEET_COLS}[r{row}]"));
            vstack_inputs.push_str(&format!("[r{row}]"));
        }
        filter_parts.push(format!(
            "{vstack_inputs}vstack=inputs={TIMELINE_SHEET_ROWS}[out]"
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
            .arg(&tmp_path)
            .output()
            .map(|o| o.status.success() && fs::metadata(&tmp_path).is_ok_and(|m| m.len() > 0))
            .unwrap_or(false);

        if ok {
            return fs::rename(&tmp_path, out_path).is_ok();
        }
        let _ = fs::remove_file(&tmp_path);
        false
    }

    fn is_in_failure_cooldown(&self, key: &str) -> bool {
        if let Some(&until) = self.failed_until.read().get(key) {
            if Instant::now() < until {
                return true;
            }
        }
        false
    }

    /// Starts a new library poster batch, cancelling unstarted queued poster jobs from older folders.
    pub fn begin_poster_batch(&self) {
        let (dropped, new_gen) = {
            let mut q = self.job_queue.0.lock();
            let new_gen = q.poster_generation.wrapping_add(1);
            q.poster_generation = new_gen;
            self.poster_generation.store(new_gen, Ordering::Release);
            let dropped = q.drain_stale_posters(new_gen);
            (dropped, new_gen)
        };
        let _ = new_gen;
        if !dropped.is_empty() {
            let mut pending = self.pending.write();
            for k in dropped {
                pending.remove(&k);
            }
        }
    }

    fn queue_job(
        &self,
        video_path: &Path,
        duration_secs: Option<f64>,
        kind: ThumbnailKind,
        job_key: String,
        priority: JobPriority,
    ) {
        if crate::library::is_audio_file(video_path) {
            return;
        }
        if self.cache.lock().contains_key(&job_key) || self.is_in_failure_cooldown(&job_key) {
            return;
        }

        let warm_only = self.disk_tracker.read().known_keys.contains(&job_key);

        if !self.pending.write().insert(job_key.clone()) {
            return;
        }

        let eff_priority = if warm_only {
            JobPriority::WarmCache
        } else {
            priority
        };
        let gen = self.poster_generation.load(Ordering::Acquire);
        let (lock, cvar) = &*self.job_queue;
        {
            let mut q = lock.lock();
            q.push(ThumbnailJob {
                video_path: video_path.to_path_buf(),
                duration_secs,
                kind,
                job_key,
                priority: eff_priority,
                poster_generation: gen,
                warm_only,
            });
        }
        cvar.notify_one();
    }

    /// Queues poster thumbnail extraction or async disk warm-up if not already cached in memory.
    pub fn ensure_thumbnails(&self, video_path: &Path, duration_secs: Option<f64>) {
        self.ensure_thumbnails_prioritized(video_path, duration_secs, true);
    }

    /// Queues poster thumbnail extraction with explicit viewport priority (`high_priority = true`
    /// for visible cards, `false` for off-screen cards).
    pub fn ensure_thumbnails_prioritized(
        &self,
        video_path: &Path,
        duration_secs: Option<f64>,
        high_priority: bool,
    ) {
        let id = self.hash_for_path(video_path);
        self.queue_job(
            video_path,
            duration_secs,
            ThumbnailKind::Poster,
            format!("{id}_poster"),
            if high_priority {
                JobPriority::PosterVisible
            } else {
                JobPriority::PosterBackground
            },
        );
    }

    /// Queues 10-second smooth hover preview clip extraction on demand.
    pub fn ensure_hover_previews(&self, video_path: &Path, duration_secs: Option<f64>) {
        let id = self.hash_for_path(video_path);
        self.queue_job(
            video_path,
            duration_secs,
            ThumbnailKind::HoverClip,
            format!("{id}_clip10"),
            JobPriority::HoverClip,
        );
    }

    /// Pre-warms the `5x4` timeline scrub sheet for coarse instant scrubbing feedback.
    pub fn ensure_timeline_sheet(&self, video_path: &Path, duration_secs: Option<f64>) {
        let id = self.hash_for_path(video_path);
        self.queue_job(
            video_path,
            duration_secs,
            ThumbnailKind::TimelineSheet,
            format!("{id}_tl20"),
            JobPriority::TimelineSheet,
        );
    }

    /// Schedules latest-wins exact-timestamp thumbnail extraction for timeline hover.
    pub fn ensure_timeline_frame_at(&self, video_path: &Path, time_secs: f64, bucket_ms: u64) {
        if crate::library::is_audio_file(video_path) {
            return;
        }
        let id = self.hash_for_path(video_path);
        let job_key = format!("{id}_at_{bucket_ms}");
        if self.cache.lock().contains_key(&job_key) || self.is_in_failure_cooldown(&job_key) {
            return;
        }

        let (lock, cvar) = &*self.timeline_req;
        lock.lock().req = Some(TimelineFrameRequest {
            video_path: video_path.to_path_buf(),
            time_secs,
            job_key,
        });
        cvar.notify_one();
    }

    #[cfg(test)]
    fn insert_texture(&self, key: String, img: DecodedImage) {
        self.cache.lock().insert(key, img);
    }

    fn get_cached_texture_mem(&self, key: &str) -> Option<DecodedImage> {
        self.cache.lock().get(key)
    }

    /// Looks up a cached thumbnail by `key`, loading `{key}.jpg` from disk on miss without
    /// holding `self.cache` locks across disk I/O.
    fn get_or_load_cached_texture(&self, key: &str) -> Option<DecodedImage> {
        if let Some(img) = self.get_cached_texture_mem(key) {
            return Some(img);
        }

        let path = self.cache_dir.join(format!("{key}.jpg"));
        if path.exists() {
            if let Some(img) = Self::load_image_file(&path) {
                self.cache.lock().insert(key.to_string(), img.clone());
                return Some(img);
            }
        }

        None
    }

    fn get_clip_valid_frames_mem(&self, key: &str) -> usize {
        self.clip_frame_counts
            .read()
            .get(key)
            .copied()
            .map(|n| n.clamp(1, HOVER_CLIP_MAX_FRAMES))
            .unwrap_or(HOVER_CLIP_MAX_FRAMES)
    }

    fn get_clip_valid_frames(&self, key: &str) -> usize {
        let cached = self.clip_frame_counts.read().get(key).copied();
        if let Some(n) = cached {
            return n.clamp(1, HOVER_CLIP_MAX_FRAMES);
        }
        let meta_path = self.cache_dir.join(format!("{key}.meta"));
        if let Ok(raw) = fs::read_to_string(&meta_path) {
            if let Ok(n) = raw.trim().parse::<usize>() {
                let clamped = n.clamp(1, HOVER_CLIP_MAX_FRAMES);
                self.clip_frame_counts
                    .write()
                    .insert(key.to_string(), clamped);
                return clamped;
            }
        }
        HOVER_CLIP_MAX_FRAMES
    }

    /// Gets cached poster thumbnail from in-memory RAM cache without performing disk I/O.
    pub fn get_poster_texture_mem(&self, video_path: &Path) -> Option<DecodedImage> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let key = format!("{}_poster", id);
        self.get_cached_texture_mem(&key)
    }

    /// Gets cached poster thumbnail image, loading from disk cache on demand.
    #[allow(dead_code)]
    pub fn get_poster_texture(&self, video_path: &Path) -> Option<DecodedImage> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let key = format!("{}_poster", id);
        self.get_or_load_cached_texture(&key)
    }

    /// Gets `(sprite_sheet, uv_rect, frame_idx)` from RAM cache without blocking on disk JPEG decode.
    pub fn get_hover_clip_frame_uv_mem(
        &self,
        video_path: &Path,
        hover_elapsed: Duration,
    ) -> Option<(DecodedImage, NormalizedRect, usize)> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let key = format!("{}_clip10", id);
        let sprite = self.get_cached_texture_mem(&key)?;
        let valid_frames = self.get_clip_valid_frames_mem(&key);
        let frame_idx = ((hover_elapsed.as_millis() / HOVER_CLIP_FRAME_MS) as usize) % valid_frames;
        let uv = grid_tile_uv(frame_idx, HOVER_CLIP_COLS, HOVER_CLIP_ROWS);
        Some((sprite, uv, frame_idx))
    }

    /// Gets `(sprite_sheet, uv_rect, frame_idx)` for the 10-second `10fps` hover preview clip.
    /// Returns `None` until the preview clip is ready so the poster remains cleanly shown while extracting.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_hover_clip_frame_uv(
        &self,
        video_path: &Path,
        hover_elapsed: Duration,
    ) -> Option<(DecodedImage, NormalizedRect, usize)> {
        if crate::library::is_audio_file(video_path) {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let key = format!("{}_clip10", id);
        let sprite = self.get_or_load_cached_texture(&key)?;
        let valid_frames = self.get_clip_valid_frames(&key);
        let frame_idx = ((hover_elapsed.as_millis() / HOVER_CLIP_FRAME_MS) as usize) % valid_frames;
        let uv = grid_tile_uv(frame_idx, HOVER_CLIP_COLS, HOVER_CLIP_ROWS);
        Some((sprite, uv, frame_idx))
    }

    /// Gets timeline hover thumbnail at `time_secs` strictly from RAM cache (never blocking UI on disk).
    /// When `queue_exact_seek` is `true`, schedules background exact/coarse extraction if missing.
    pub fn get_timeline_preview_uv_opts(
        &self,
        video_path: &Path,
        time_secs: f64,
        duration_secs: f64,
        queue_exact_seek: bool,
    ) -> Option<(DecodedImage, NormalizedRect)> {
        if crate::library::is_audio_file(video_path) || duration_secs <= 0.0 {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let bucket_ms = quantize_timeline_bucket_ms(time_secs, duration_secs);
        let exact_key = format!("{id}_at_{bucket_ms}");

        if let Some(img) = self.get_cached_texture_mem(&exact_key) {
            return Some((img, NormalizedRect::FULL));
        }

        if queue_exact_seek {
            // Queue exact-second seek (latest-wins) and coarse 5x4 sheet if not yet ready
            self.ensure_timeline_frame_at(video_path, bucket_ms as f64 / 1000.0, bucket_ms);
            self.ensure_timeline_sheet(video_path, Some(duration_secs));
        }

        let sheet_key = format!("{id}_tl20");
        if let Some(sheet) = self.get_cached_texture_mem(&sheet_key) {
            let pct = (time_secs / duration_secs).clamp(0.0, 0.9999);
            let tile_idx =
                ((pct * TIMELINE_SHEET_TILES as f64).floor() as usize).min(TIMELINE_SHEET_TILES - 1);
            return Some((
                sheet,
                grid_tile_uv(tile_idx, TIMELINE_SHEET_COLS, TIMELINE_SHEET_ROWS),
            ));
        }

        None
    }

    /// Gets timeline hover thumbnail at `time_secs`: prefers the exact frame extracted at that
    /// timestamp, falling back to the nearest tile of the `5x4` timeline sheet while seeking.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_timeline_preview_uv(
        &self,
        video_path: &Path,
        time_secs: f64,
        duration_secs: f64,
    ) -> Option<(DecodedImage, NormalizedRect)> {
        if crate::library::is_audio_file(video_path) || duration_secs <= 0.0 {
            return None;
        }
        let id = self.hash_for_path(video_path);
        let bucket_ms = quantize_timeline_bucket_ms(time_secs, duration_secs);
        let exact_key = format!("{id}_at_{bucket_ms}");
        if let Some(img) = self.get_or_load_cached_texture(&exact_key) {
            return Some((img, NormalizedRect::FULL));
        }
        let sheet_key = format!("{id}_tl20");
        if let Some(sheet) = self.get_or_load_cached_texture(&sheet_key) {
            let pct = (time_secs / duration_secs).clamp(0.0, 0.9999);
            let tile_idx =
                ((pct * TIMELINE_SHEET_TILES as f64).floor() as usize).min(TIMELINE_SHEET_TILES - 1);
            return Some((
                sheet,
                grid_tile_uv(tile_idx, TIMELINE_SHEET_COLS, TIMELINE_SHEET_ROWS),
            ));
        }
        None
    }

    fn load_image_file(path: &Path) -> Option<DecodedImage> {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (width, height) = rgba.dimensions();
                return Some(DecodedImage {
                    width,
                    height,
                    rgba: Arc::new(rgba.into_raw()),
                });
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
        // 1x1 RGBA = 4 bytes per image; budget of 40 bytes holds 10 items.
        mgr.cache.lock().set_max_bytes(40);
        let dummy_img = DecodedImage {
            width: 1,
            height: 1,
            rgba: Arc::new(vec![255, 255, 255, 255]),
        };

        for i in 0..20 {
            let key = format!("tex_{}", i);
            mgr.insert_texture(key, dummy_img.clone());
        }

        {
            let cache = mgr.cache.lock();
            assert_eq!(cache.len(), 10);
            assert_eq!(cache.total_bytes(), 40);
            for i in 0..10 {
                assert!(!cache.contains_key(&format!("tex_{}", i)));
            }
            for i in 10..20 {
                assert!(cache.contains_key(&format!("tex_{}", i)));
            }
        }

        // Touch tex_10 via get_cached_texture_mem so tex_11 becomes oldest and is evicted next.
        assert!(mgr.get_cached_texture_mem("tex_10").is_some());
        mgr.insert_texture("tex_20".to_string(), dummy_img);
        {
            let cache = mgr.cache.lock();
            assert!(cache.contains_key("tex_10"));
            assert!(!cache.contains_key("tex_11"));
            assert!(cache.contains_key("tex_20"));
        }
    }

    #[test]
    fn test_storyboard_tile_uv_slices() {
        let r0 = storyboard_tile_uv(0, STORYBOARD_TILES);
        assert!((r0.min_x - 0.0).abs() < 1e-6);
        assert!((r0.max_x - 0.1).abs() < 1e-6);

        let r9 = storyboard_tile_uv(9, STORYBOARD_TILES);
        assert!((r9.min_x - 0.9).abs() < 1e-6);
        assert!((r9.max_x - 1.0).abs() < 1e-6);

        // Out-of-bounds clamps cleanly to last tile
        let r_clamp = storyboard_tile_uv(99, STORYBOARD_TILES);
        assert_eq!(r_clamp, r9);
    }

    #[test]
    fn test_storyboard_tile_loads_from_disk_without_deadlock() {
        let dir = std::env::temp_dir().join(format!(
            "funsync_thumb_deadlock_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mgr = ThumbnailManager::new_headless(dir.clone());

        let video_path = dir.join("sample_video.mp4");
        let id = ThumbnailManager::hash_path(&video_path);
        let clip_path = dir.join(format!("{id}_clip10.jpg"));
        let clip_meta_path = dir.join(format!("{id}_clip10.meta"));
        let sheet_path = dir.join(format!("{id}_tl20.jpg"));
        let exact_path = dir.join(format!("{id}_at_50000.jpg"));
        let poster_path = dir.join(format!("{id}_poster.jpg"));

        let clip_img = image::RgbImage::new(
            TILE_W * HOVER_CLIP_COLS as u32,
            TILE_H * HOVER_CLIP_ROWS as u32,
        );
        clip_img.save(&clip_path).unwrap();
        fs::write(&clip_meta_path, "80").unwrap();

        let sheet_img = image::RgbImage::new(
            TILE_W * TIMELINE_SHEET_COLS as u32,
            TILE_H * TIMELINE_SHEET_ROWS as u32,
        );
        sheet_img.save(&sheet_path).unwrap();

        let exact_img = image::RgbImage::new(320, 180);
        exact_img.save(&exact_path).unwrap();

        let poster_img = image::RgbImage::new(320, 180);
        poster_img.save(&poster_path).unwrap();

        // 1. Cold disk load of 10-second hover clip must not deadlock and wraps at valid_frames (80)
        let (img1, uv1, f1) = mgr
            .get_hover_clip_frame_uv(&video_path, Duration::from_millis(1100))
            .expect("hover clip should load from disk cache");
        assert_eq!(
            img1.size(),
            [TILE_W * HOVER_CLIP_COLS as u32, TILE_H * HOVER_CLIP_ROWS as u32]
        );
        assert_eq!(f1, 11);
        assert!((uv1.min_x - 0.1).abs() < 1e-6);
        assert!((uv1.min_y - 0.1).abs() < 1e-6);

        let (_, _, f_wrap) = mgr
            .get_hover_clip_frame_uv(&video_path, Duration::from_millis(8200))
            .expect("hover clip should wrap cleanly over valid_frames");
        assert_eq!(f_wrap, 2);

        // 1b. Non-blocking scrub lookup skips cold disk decode when not yet in RAM
        assert!(mgr
            .get_timeline_preview_uv_opts(&video_path, 50.0, 100.0, false)
            .is_none());

        // 2. Exact timestamp timeline frame takes priority over coarse 5x4 sheet
        let (img_exact, uv_exact) = mgr
            .get_timeline_preview_uv(&video_path, 50.0, 100.0)
            .expect("exact timestamp frame should be returned");
        assert_eq!(img_exact.size(), [320, 180]);
        assert_eq!(uv_exact, NormalizedRect::FULL);

        // 3. Timestamp without exact cached frame falls back to nearest 5x4 sheet tile (not poster)
        let (img_sheet, uv_sheet) = mgr
            .get_timeline_preview_uv(&video_path, 25.0, 100.0)
            .expect("timeline preview should fall back to coarse 5x4 sheet while seeking");
        assert_eq!(
            img_sheet.size(),
            [TILE_W * TIMELINE_SHEET_COLS as u32, TILE_H * TIMELINE_SHEET_ROWS as u32]
        );
        // 25% of 20 tiles = tile 5 => row 1, col 0
        assert!((uv_sheet.min_x - 0.0).abs() < 1e-6);
        assert!((uv_sheet.min_y - 0.25).abs() < 1e-6);

        // 3b. Once warmed in RAM, fast non-blocking scrub lookup returns the sheet tile immediately
        let (_, uv_fast) = mgr
            .get_timeline_preview_uv_opts(&video_path, 25.0, 100.0, false)
            .expect("RAM-cached sheet tile should be returned with queue_exact_seek=false");
        assert_eq!(uv_fast, uv_sheet);

        let poster = mgr
            .get_poster_texture(&video_path)
            .expect("poster should load from disk cache");
        assert_eq!(poster.size(), [320, 180]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_ffmpeg_extract_hover_clip_and_timeline_sheet() {
        let dir = std::env::temp_dir().join(format!(
            "funsync_thumb_ffmpeg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let video_path = dir.join("portrait_test.mp4");
        let gen = Command::new("ffmpeg")
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=180x320:d=2:r=20",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-loglevel",
                "error",
                "-y",
            ])
            .arg(&video_path)
            .status();
        if !matches!(gen, Ok(s) if s.success()) {
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let clip_path = dir.join("clip10.jpg");
        let meta_path = dir.join("clip10.meta");
        let frames = ThumbnailManager::extract_hover_clip(&video_path, 2.0, &clip_path, &meta_path)
            .expect("extract_hover_clip should succeed on portrait video");
        assert!((10..=HOVER_CLIP_MAX_FRAMES).contains(&frames));
        let clip_decoded = ThumbnailManager::load_image_file(&clip_path).unwrap();
        assert_eq!(
            clip_decoded.size(),
            [TILE_W * HOVER_CLIP_COLS as u32, TILE_H * HOVER_CLIP_ROWS as u32]
        );

        let sheet_path = dir.join("tl20.jpg");
        assert!(
            ThumbnailManager::extract_timeline_sheet(&video_path, 2.0, &sheet_path),
            "extract_timeline_sheet should succeed on portrait video without pad dimension error"
        );
        let sheet_decoded = ThumbnailManager::load_image_file(&sheet_path).unwrap();
        assert_eq!(
            sheet_decoded.size(),
            [
                TILE_W * TIMELINE_SHEET_COLS as u32,
                TILE_H * TIMELINE_SHEET_ROWS as u32
            ]
        );

        let exact_path = dir.join("exact_1500.jpg");
        assert!(ThumbnailManager::extract_frame(
            &video_path,
            1.5,
            &exact_path,
            true
        ));
        assert!(exact_path.exists());

        let poster_path = dir.join("poster_auto.jpg");
        let poster_img = ThumbnailManager::extract_poster_decoded(&video_path, None, &poster_path)
            .expect("extract_poster_decoded should succeed without pre-probed duration");
        assert_eq!(poster_img.width, 320);
        assert!(poster_path.exists());

        // Also test optimized CLI fallback path directly
        let cli_sheet_path = dir.join("tl20_cli.jpg");
        assert!(ThumbnailManager::extract_timeline_sheet_cli(
            &video_path,
            2.0,
            &cli_sheet_path
        ));
        assert!(cli_sheet_path.exists());

        #[cfg(has_ffmpeg_c_api)]
        {
            let mut session = ffmpeg_ffi::TimelineSession::new();
            let (f1, dur1) = session
                .extract(&video_path, 0.5, 320, 2)
                .expect("TimelineSession initial seek should succeed");
            assert_eq!(f1.width, 320);
            assert!(dur1 > 1.5);
            // Forward inline decode within 2s window
            let (f2, _) = session
                .extract(&video_path, 1.2, 320, 2)
                .expect("TimelineSession forward advance should succeed");
            assert_eq!(f2.width, 320);
            // Backward seek
            let (f3, _) = session
                .extract(&video_path, 0.2, 320, 2)
                .expect("TimelineSession backward seek should succeed");
            assert_eq!(f3.width, 320);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_priority_queue_and_poster_batch_cancellation() {
        let dir = std::env::temp_dir().join(format!(
            "funsync_thumb_prio_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mgr = ThumbnailManager::new_headless(dir.clone());

        let bg = dir.join("bg.mp4");
        let vis = dir.join("vis.mp4");
        let hov = dir.join("hov.mp4");
        let tl = dir.join("tl.mp4");

        mgr.ensure_thumbnails_prioritized(&bg, Some(10.0), false);
        mgr.ensure_thumbnails_prioritized(&vis, Some(10.0), true);
        mgr.ensure_hover_previews(&hov, Some(10.0));
        mgr.ensure_timeline_sheet(&tl, Some(10.0));

        // Highest priority pops first: TimelineSheet -> HoverClip -> PosterVisible -> PosterBackground
        {
            let mut q = mgr.job_queue.0.lock();
            assert_eq!(q.pop().unwrap().kind, ThumbnailKind::TimelineSheet);
            assert_eq!(q.pop().unwrap().kind, ThumbnailKind::HoverClip);
            assert_eq!(q.pop().unwrap().video_path, vis);
            assert_eq!(q.pop().unwrap().video_path, bg);
            assert!(q.pop().is_none());
        }
        mgr.pending.write().clear();

        // Batch bump cancels old posters while preserving TimelineSheet and HoverClip
        mgr.ensure_thumbnails_prioritized(&bg, Some(10.0), false);
        mgr.ensure_timeline_sheet(&tl, Some(10.0));
        mgr.begin_poster_batch();
        mgr.ensure_thumbnails_prioritized(&vis, Some(10.0), true);

        {
            let mut q = mgr.job_queue.0.lock();
            assert_eq!(q.pop().unwrap().kind, ThumbnailKind::TimelineSheet);
            let popped_poster = q.pop().unwrap();
            assert_eq!(popped_poster.video_path, vis);
            assert!(q.pop().is_none());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_deterministic_hash_tracks_file_size_and_mtime() {
        let dir = std::env::temp_dir().join(format!(
            "funsync_thumb_hash_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let vid = dir.join("clip.mp4");
        fs::write(&vid, b"12345").unwrap();
        let h1 = ThumbnailManager::hash_path(&vid);
        let h1_repeat = ThumbnailManager::hash_path(&vid);
        assert_eq!(h1, h1_repeat);
        assert_eq!(h1.len(), 16);

        fs::write(&vid, b"1234567890").unwrap();
        let h2 = ThumbnailManager::hash_path(&vid);
        assert_ne!(h1, h2, "hash_path must change when video file size changes");

        let _ = fs::remove_dir_all(&dir);
    }
}
