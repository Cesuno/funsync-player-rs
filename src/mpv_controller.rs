use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Snapshot of active embedded `libmpv` playback state shared with UI and [`crate::sync_worker::SyncWorker`].
#[derive(Debug, Clone, Default)]
pub struct MpvStatus {
    pub is_active: bool,
    pub current_file: Option<PathBuf>,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub paused: bool,
    pub speed: f64,
    pub paused_for_cache: bool,
    pub revision: u64,
}

/// Thread-safe bridge relaying embedded player telemetry to `SyncWorker`.
pub struct MpvController {
    status: Arc<RwLock<MpvStatus>>,
    revision: AtomicU64,
}

impl MpvController {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            status: Arc::new(RwLock::new(MpvStatus {
                speed: 1.0,
                ..Default::default()
            })),
            revision: AtomicU64::new(0),
        })
    }

    #[allow(dead_code)]
    pub fn status_revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn set_volume(&self, _volume: i64) {
        // Embedded player updates volume directly via libmpv properties; retained for controller symmetry.
    }

    pub fn get_status(&self) -> MpvStatus {
        self.status.read().clone()
    }

    /// Synchronizes state from the embedded `libmpv` OpenGL renderer.
    pub fn update_from_embedded(
        &self,
        file: Option<PathBuf>,
        pos: f64,
        dur: f64,
        paused: bool,
        speed: f64,
        paused_for_cache: bool,
    ) {
        let norm_speed = if speed > 0.0 { speed } else { 1.0 };
        let is_active = file.is_some();
        let mut s = self.status.write();
        let changed = s.is_active != is_active
            || s.current_file != file
            || (s.position_secs - pos).abs() > 1e-4
            || (s.duration_secs - dur).abs() > 1e-4
            || s.paused != paused
            || (s.speed - norm_speed).abs() > 1e-4
            || s.paused_for_cache != paused_for_cache;
        if changed {
            s.is_active = is_active;
            s.current_file = file;
            s.position_secs = pos;
            s.duration_secs = dur;
            s.paused = paused;
            s.speed = norm_speed;
            s.paused_for_cache = paused_for_cache;
            s.revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        }
    }
}
