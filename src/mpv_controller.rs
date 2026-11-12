use parking_lot::RwLock;
use std::path::PathBuf;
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
}

/// Thread-safe bridge relaying embedded player telemetry and loop seek requests to `SyncWorker`.
pub struct MpvController {
    status: Arc<RwLock<MpvStatus>>,
    pending_seek: Arc<RwLock<Option<f64>>>,
}

impl MpvController {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            status: Arc::new(RwLock::new(MpvStatus {
                speed: 1.0,
                ..Default::default()
            })),
            pending_seek: Arc::new(RwLock::new(None)),
        })
    }

    /// Queues an absolute seek (in seconds) requested by [`crate::sync_worker::SyncWorker`]
    /// (for example on A-B loop wrap) to be applied by the embedded player on the UI thread.
    pub fn seek(&self, target_secs: f64) -> anyhow::Result<()> {
        *self.pending_seek.write() = Some(target_secs.max(0.0));
        Ok(())
    }

    /// Consumes and returns any pending absolute seek requested by background sync workers.
    pub fn take_pending_seek(&self) -> Option<f64> {
        self.pending_seek.write().take()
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
        let mut s = self.status.write();
        s.is_active = file.is_some();
        s.current_file = file;
        s.position_secs = pos;
        s.duration_secs = dur;
        s.paused = paused;
        s.speed = if speed > 0.0 { speed } else { 1.0 };
        s.paused_for_cache = paused_for_cache;
    }

    pub fn stop_external(&self) {
        *self.pending_seek.write() = None;
    }
}
