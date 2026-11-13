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

/// Thread-safe bridge relaying embedded player telemetry to `SyncWorker`.
pub struct MpvController {
    status: Arc<RwLock<MpvStatus>>,
}

impl MpvController {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            status: Arc::new(RwLock::new(MpvStatus {
                speed: 1.0,
                ..Default::default()
            })),
        })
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
}
