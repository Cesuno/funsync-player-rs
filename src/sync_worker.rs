use crate::config::AppConfig;
use crate::funscript::Funscript;
use crate::intiface::IntifaceClient;
use crate::mpv_controller::MpvController;
use crate::ui::debug_console::{log as debug_log, LogLevel, LogSubsystem};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const RECOGNIZED_AXES: [&str; 8] = [
    "surge", "sway", "pitch", "roll", "twist", "yaw", "suction", "pump",
];
const AXIS_SURGE: usize = 0;
const AXIS_SWAY: usize = 1;
const AXIS_PITCH: usize = 2;
const AXIS_ROLL: usize = 3;
const AXIS_TWIST: usize = 4;
const AXIS_YAW: usize = 5;
const AXIS_SUCTION: usize = 6;
const AXIS_PUMP: usize = 7;

/// Fixed-size zero-allocation multi-axis telemetry array evaluated per active tick.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AxisPositions {
    slots: [Option<f32>; 8],
}

impl AxisPositions {
    #[inline]
    pub fn set_slot(&mut self, idx: usize, val: f32) {
        if idx < self.slots.len() {
            self.slots[idx] = Some(val);
        }
    }

    #[inline]
    pub fn get(&self, axis: &str) -> Option<&f32> {
        RECOGNIZED_AXES
            .iter()
            .position(|&name| name == axis)
            .and_then(|idx| self.slots[idx].as_ref())
    }

    #[inline]
    pub fn clear(&mut self) {
        self.slots = [None; 8];
    }
}

#[derive(Debug, Clone)]
pub struct MotorSmoother {
    current_value: f32,
    last_update: Instant,
}

impl MotorSmoother {
    pub fn new() -> Self {
        Self {
            current_value: 0.0,
            last_update: Instant::now(),
        }
    }

    pub fn reset(&mut self) {
        self.current_value = 0.0;
        self.last_update = Instant::now();
    }

    pub fn update(&mut self, target: f32, smoothing_ms: u32) -> f32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last_update).as_secs_f32();
        self.last_update = now;

        if smoothing_ms == 0 || dt <= 0.0 {
            self.current_value = target;
            return target;
        }

        // Snap to zero when target is 0 and we are very close, preventing perpetual micro-vibrations
        if target == 0.0 && self.current_value < 0.015 {
            self.current_value = 0.0;
            return 0.0;
        }

        let tau = (smoothing_ms as f32) / 1000.0;
        let alpha = (1.0 - (-dt / tau).exp()).clamp(0.0, 1.0);
        self.current_value += alpha * (target - self.current_value);
        self.current_value
    }
}

pub fn should_transmit(
    elapsed: Duration,
    changed: bool,
    is_at_extrema: bool,
    ms_to_extrema: Option<i64>,
    extrema_sync_enabled: bool,
) -> bool {
    let elapsed_ms = elapsed.as_millis() as u64;

    // Strict physical BLE hardware cooldown: never send faster than 48ms
    if elapsed_ms < 48 {
        return false;
    }

    // Keepalive: always send if 150ms elapsed
    if elapsed_ms >= 150 {
        return true;
    }

    if extrema_sync_enabled {
        // Priority 1: At turnaround apex/crest and cooldown satisfied -> transmit immediately!
        if is_at_extrema {
            return true;
        }

        if !changed {
            return false;
        }

        // Priority 2: Peak Hold-off (Anti-Aliasing)
        // If an extrema is imminent within <= 25ms, hold transmission for 1-2 ticks
        // so the packet fires directly on the turnaround rather than slightly before it.
        // But do not hold off if we're already past 85ms (to avoid excessive delay).
        if let Some(ms_until) = ms_to_extrema {
            if (0..=25).contains(&ms_until) && elapsed_ms < 85 {
                return false;
            }
        }

        // Priority 3: Normal pacing cadence (70ms)
        elapsed_ms >= 70
    } else {
        if !changed {
            return false;
        }
        elapsed_ms >= 70
    }
}

#[derive(Debug, Clone, Default)]
pub struct LivePlaybackMetrics {
    pub playhead_ms: i64,
    pub duration_ms: i64,
    pub is_playing: bool,
    pub current_title: String,
    pub current_video_path: Option<PathBuf>,
    pub edge_m1_power: f32,
    pub edge_m2_power: f32,
    pub gush_m1_power: f32,
    pub has_primary_script: bool,
    pub has_edge_script: bool,
    pub has_gush_script: bool,
    pub heatmap: Arc<Vec<f32>>,
    pub curve_points: Arc<Vec<f32>>,
    pub extrema_locked: bool,
    pub current_primary_script_path: Option<PathBuf>,
    pub available_scripts: Arc<Vec<PathBuf>>,
    pub is_scrubbing: bool,
    pub playback_speed: f64,
    pub axis_positions: AxisPositions,
}

pub struct SyncWorker {
    metrics: Arc<RwLock<LivePlaybackMetrics>>,
    config: Arc<RwLock<AppConfig>>,
    intiface: Arc<IntifaceClient>,
    primary_script: Arc<RwLock<Option<Funscript>>>,
    edge_script: Arc<RwLock<Option<Funscript>>>,
    gush_script: Arc<RwLock<Option<Funscript>>>,
    axis_scripts: Arc<RwLock<[Option<Funscript>; 8]>>,
    loading_video: Arc<Mutex<Option<PathBuf>>>,
    test_pulse_gen: Arc<AtomicU64>,
    emergency_panic: Arc<AtomicBool>,
    haptic_muted: Arc<AtomicBool>,
    orgasm_mode: Arc<AtomicBool>,
    is_running: Arc<AtomicBool>,
    is_scrubbing: Arc<AtomicBool>,
}

impl Drop for SyncWorker {
    fn drop(&mut self) {
        self.is_running.store(false, Ordering::Relaxed);
    }
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn load_scripts_for_video(
    video_path: &Path,
    primary_script: &Arc<RwLock<Option<Funscript>>>,
    edge_script: &Arc<RwLock<Option<Funscript>>>,
    gush_script: &Arc<RwLock<Option<Funscript>>>,
    axis_scripts: &Arc<RwLock<[Option<Funscript>; 8]>>,
    metrics: &Arc<RwLock<LivePlaybackMetrics>>,
    config: &Arc<RwLock<AppConfig>>,
) {
    let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let parent = video_path.parent().unwrap_or(Path::new(""));

    let central_scripts_dir = config.read().ai_scripts_dir.clone();
    let available = crate::library::LibraryManager::discover_funscripts_for_video(
        video_path,
        Some(&central_scripts_dir),
    );

    // Determine target primary funscript:
    // 1. Check if user has an explicit preference in config.selected_scripts
    // 2. Otherwise prefer standard <stem>.funscript
    // 3. Otherwise first non-edge/gush script, or first available
    let pref_path = config.read().selected_scripts.get(video_path).cloned();
    let primary_standard = parent.join(format!("{}.funscript", stem));

    let resolved_primary_path = if let Some(ref p) = pref_path {
        if p.exists() {
            Some(p.clone())
        } else if primary_standard.exists() {
            Some(primary_standard)
        } else {
            available.first().cloned()
        }
    } else if primary_standard.exists() {
        Some(primary_standard)
    } else {
        available.iter().find(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !name.ends_with(".edge.funscript") && !name.ends_with(".gush.funscript")
        }).cloned().or_else(|| available.first().cloned())
    };

    let p_script = if let Some(ref path) = resolved_primary_path {
        Funscript::load_from_file(path).ok()
    } else {
        None
    };

    let edge_path = parent.join(format!("{}.edge.funscript", stem));
    let gush_path = parent.join(format!("{}.gush.funscript", stem));

    let resolved_edge_path = if edge_path.exists() {
        Some(edge_path)
    } else {
        available.iter().find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".edge.funscript"))
        }).cloned()
    };

    let resolved_gush_path = if gush_path.exists() {
        Some(gush_path)
    } else {
        available.iter().find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".gush.funscript"))
        }).cloned()
    };

    let e_script = if let Some(ref path) = resolved_edge_path {
        Funscript::load_from_file(path).ok()
    } else {
        None
    };

    let g_script = if let Some(ref path) = resolved_gush_path {
        Funscript::load_from_file(path).ok()
    } else {
        None
    };

    // Discover and load companion multi-axis funscripts (F-21)
    let mut loaded_axes: [Option<Funscript>; 8] = std::array::from_fn(|_| None);
    for (slot_idx, axis) in RECOGNIZED_AXES.iter().enumerate() {
        let axis_path = parent.join(format!("{}.{}.funscript", stem, axis));
        let resolved_path = if axis_path.exists() {
            Some(axis_path)
        } else {
            available.iter().find(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.contains(&format!(".{}.funscript", axis))
            }).cloned()
        };
        if let Some(p) = resolved_path {
            if let Ok(fs) = Funscript::load_from_file(&p) {
                loaded_axes[slot_idx] = Some(fs);
            }
        }
    }

    let visual_script = p_script
        .as_ref()
        .or(e_script.as_ref())
        .or(g_script.as_ref());

    let (heatmap, curve_points) = if let Some(s) = visual_script {
        (Arc::new(s.generate_heatmap(400)), Arc::new(s.generate_curve_points(400)))
    } else {
        // Emit empty vectors when unscripted so the timeline does not draw a fake flat line.
        (Arc::new(Vec::new()), Arc::new(Vec::new()))
    };

    let duration_ms = visual_script.map(|s| s.duration_ms()).unwrap_or(0);
    let title = stem.to_string();

    {
        let mut m = metrics.write();
        m.current_title = title;
        m.current_video_path = Some(video_path.to_path_buf());
        m.has_primary_script = p_script.is_some();
        m.has_edge_script = e_script.is_some();
        m.has_gush_script = g_script.is_some();
        m.heatmap = heatmap;
        m.curve_points = curve_points;
        m.duration_ms = duration_ms;
        m.current_primary_script_path = resolved_primary_path;
        m.available_scripts = Arc::new(available);
    }

    *primary_script.write() = p_script;
    *edge_script.write() = e_script;
    *gush_script.write() = g_script;
    *axis_scripts.write() = loaded_axes;
}

impl SyncWorker {
    pub fn new(
        config: Arc<RwLock<AppConfig>>,
        mpv: Arc<MpvController>,
        intiface: Arc<IntifaceClient>,
    ) -> Arc<Self> {
        let init_metrics = LivePlaybackMetrics::default();
        let metrics = Arc::new(RwLock::new(init_metrics));
        let primary_script = Arc::new(RwLock::new(None));
        let edge_script = Arc::new(RwLock::new(None));
        let gush_script = Arc::new(RwLock::new(None));
        let axis_scripts = Arc::new(RwLock::new(std::array::from_fn(|_| None)));
        let loading_video = Arc::new(Mutex::new(None));
        let test_pulse_gen = Arc::new(AtomicU64::new(0));
        let emergency_panic = Arc::new(AtomicBool::new(false));
        let haptic_muted = Arc::new(AtomicBool::new(false));
        let orgasm_mode = Arc::new(AtomicBool::new(false));
        let is_running = Arc::new(AtomicBool::new(true));
        let is_scrubbing = Arc::new(AtomicBool::new(false));
        let worker = Arc::new(Self {
            metrics: metrics.clone(),
            config: config.clone(),
            intiface: intiface.clone(),
            primary_script: primary_script.clone(),
            edge_script: edge_script.clone(),
            gush_script: gush_script.clone(),
            axis_scripts: axis_scripts.clone(),
            loading_video: loading_video.clone(),
            test_pulse_gen,
            emergency_panic: emergency_panic.clone(),
            haptic_muted: haptic_muted.clone(),
            orgasm_mode: orgasm_mode.clone(),
            is_running: is_running.clone(),
            is_scrubbing: is_scrubbing.clone(),
        });

        // 50Hz background synchronization loop
        std::thread::spawn(move || {
            let mut last_edge_m1 = 0.0f32;
            let mut last_edge_m2 = 0.0f32;
            let mut last_gush_m1 = 0.0f32;
            let mut edge_m1_smoother = MotorSmoother::new();
            let mut edge_m2_smoother = MotorSmoother::new();
            let mut gush_m1_smoother = MotorSmoother::new();
            let mut last_edge_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_gush_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_extrema_locked = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_linear_targets: HashMap<u32, (u64, u32, u32)> = HashMap::new();
            let mut last_aux_axis_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_rotate_val: HashMap<u32, f32> = HashMap::new();
            let mut was_active_or_playing = false;
            let mut was_orgasm = false;
            let mut last_orgasm_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_orgasm_linear_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut orgasm_linear_high = false;
            let mut inactive_ticks: u32 = 0;
            let mut ui_metrics_zeroed = true;
            let mut ui_scrub_reported = false;

            while is_running.load(Ordering::Relaxed) {
                let mpv_stat = mpv.get_status();
                let intiface_stat = intiface.get_state();
                let is_panic = emergency_panic.load(Ordering::Relaxed);

                if is_panic {
                    if was_active_or_playing || was_orgasm {
                        intiface.emergency_stop_all();
                        was_active_or_playing = false;
                        was_orgasm = false;
                    }
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                    inactive_ticks = 2;
                    if !ui_metrics_zeroed {
                        let mut m = metrics.write();
                        m.edge_m1_power = 0.0;
                        m.edge_m2_power = 0.0;
                        m.gush_m1_power = 0.0;
                        m.extrema_locked = false;
                        ui_metrics_zeroed = true;
                    }
                    last_edge_m1 = 0.0;
                    last_edge_m2 = 0.0;
                    last_gush_m1 = 0.0;
                    last_linear_targets.clear();
                    last_rotate_val.clear();
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }

                let is_scrub = is_scrubbing.load(Ordering::Relaxed);
                if is_scrub {
                    if was_active_or_playing || was_orgasm || last_edge_m1 > 0.0 || last_edge_m2 > 0.0 || last_gush_m1 > 0.0 {
                        intiface.emergency_stop_all();
                        was_active_or_playing = false;
                        was_orgasm = false;
                        last_edge_m1 = 0.0;
                        last_edge_m2 = 0.0;
                        last_gush_m1 = 0.0;
                    }
                    last_linear_targets.clear();
                    last_rotate_val.clear();
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                    if !ui_scrub_reported || !ui_metrics_zeroed {
                        let mut m = metrics.write();
                        m.is_scrubbing = true;
                        m.edge_m1_power = 0.0;
                        m.edge_m2_power = 0.0;
                        m.gush_m1_power = 0.0;
                        ui_scrub_reported = true;
                        ui_metrics_zeroed = true;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                    continue;
                } else if ui_scrub_reported {
                    metrics.write().is_scrubbing = false;
                    ui_scrub_reported = false;
                }

                let active_playing = mpv_stat.is_active && !mpv_stat.paused && !mpv_stat.paused_for_cache;
                if active_playing {
                    // Offload funscript discovery + parsing off the 50Hz haptic loop if track changed
                    if let Some(ref cf) = mpv_stat.current_file {
                        let need_reload = {
                            let m = metrics.read();
                            m.current_video_path.as_ref() != Some(cf)
                        };
                        if need_reload {
                            let mut in_flight = loading_video.lock();
                            if in_flight.as_ref() != Some(cf) {
                                *in_flight = Some(cf.clone());
                                drop(in_flight);
                                let cf_clone = cf.clone();
                                let p_clone = primary_script.clone();
                                let e_clone = edge_script.clone();
                                let g_clone = gush_script.clone();
                                let ax_clone = axis_scripts.clone();
                                let m_clone = metrics.clone();
                                let c_clone = config.clone();
                                let l_clone = loading_video.clone();
                                std::thread::Builder::new()
                                    .name("sync-script-loader".to_string())
                                    .spawn(move || {
                                        load_scripts_for_video(
                                            &cf_clone,
                                            &p_clone,
                                            &e_clone,
                                            &g_clone,
                                            &ax_clone,
                                            &m_clone,
                                            &c_clone,
                                        );
                                        let mut guard = l_clone.lock();
                                        if guard.as_ref() == Some(&cf_clone) {
                                            *guard = None;
                                        }
                                    })
                                    .ok();
                            }
                        }
                    }
                }

                let (playhead_ms, duration_ms, l_min_cfg, l_max_cfg) = {
                    let cfg = config.read();
                    let l_min = cfg.linear_min.clamp(0.0, 0.95);
                    let l_max = cfg.linear_max.clamp(l_min + 0.05, 1.0);
                    (
                        (mpv_stat.position_secs * 1000.0) as i64 + cfg.global_offset_ms,
                        (mpv_stat.duration_secs * 1000.0) as i64,
                        l_min,
                        l_max,
                    )
                };

                if haptic_muted.load(Ordering::Relaxed) {
                    if was_active_or_playing
                        || was_orgasm
                        || last_edge_m1 > 0.0
                        || last_edge_m2 > 0.0
                        || last_gush_m1 > 0.0
                        || !last_linear_targets.is_empty()
                        || !last_rotate_val.is_empty()
                    {
                        intiface.emergency_stop_all();
                        was_active_or_playing = false;
                        was_orgasm = false;
                        last_edge_m1 = 0.0;
                        last_edge_m2 = 0.0;
                        last_gush_m1 = 0.0;
                        last_linear_targets.clear();
                        last_rotate_val.clear();
                    }
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                    {
                        let mut m = metrics.write();
                        if active_playing {
                            m.playhead_ms = playhead_ms;
                            m.duration_ms = duration_ms;
                            m.is_playing = true;
                            m.playback_speed = mpv_stat.speed;
                            ui_metrics_zeroed = false;
                        } else {
                            m.is_playing = false;
                            ui_metrics_zeroed = true;
                        }
                        m.edge_m1_power = 0.0;
                        m.edge_m2_power = 0.0;
                        m.gush_m1_power = 0.0;
                        m.extrema_locked = false;
                        m.axis_positions.clear();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }

                let is_orgasm = orgasm_mode.load(Ordering::Relaxed);
                if was_orgasm && !is_orgasm {
                    intiface.emergency_stop_all();
                    was_orgasm = false;
                    was_active_or_playing = false;
                    last_edge_m1 = 0.0;
                    last_edge_m2 = 0.0;
                    last_gush_m1 = 0.0;
                    last_linear_targets.clear();
                    last_rotate_val.clear();
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                }

                if is_orgasm {
                    let now = Instant::now();
                    if !was_orgasm || last_orgasm_send.elapsed() >= Duration::from_millis(150) {
                        if intiface_stat.devices.is_empty() {
                            if let Some(edge_idx) = intiface_stat.edge_device_index {
                                intiface.send_vibrate_dual(edge_idx, 1.0, 1.0);
                            }
                            if let Some(gush_idx) = intiface_stat.gush_device_index {
                                intiface.send_vibrate_single(gush_idx, 0, 1.0);
                            }
                        } else {
                            for dev in &intiface_stat.devices {
                                if !dev.enabled {
                                    continue;
                                }
                                intiface.send_device_scalars_max(dev.index);
                                if dev.supports_rotate {
                                    intiface.send_rotate(dev.index, 0, 1.0, true);
                                }
                            }
                        }
                        last_orgasm_send = now;
                    }

                    if !was_orgasm || last_orgasm_linear_send.elapsed() >= Duration::from_millis(160) {
                        let target_pos = if orgasm_linear_high { l_min_cfg } else { l_max_cfg };
                        let mut sent_linear = false;
                        for dev in &intiface_stat.devices {
                            if !dev.enabled || !dev.supports_linear {
                                continue;
                            }
                            if dev.linear_actuators_count > 1 {
                                let vectors: Vec<(u32, u32, f64)> = (0..dev.linear_actuators_count)
                                    .map(|idx| (idx, 150, target_pos))
                                    .collect();
                                intiface.send_linear_vectors(dev.index, &vectors);
                            } else {
                                intiface.send_linear(dev.index, 150, target_pos);
                            }
                            sent_linear = true;
                        }
                        if sent_linear {
                            orgasm_linear_high = !orgasm_linear_high;
                            last_orgasm_linear_send = now;
                        }
                    }

                    was_orgasm = true;
                    was_active_or_playing = true;
                    inactive_ticks = 0;
                    last_edge_m1 = 1.0;
                    last_edge_m2 = 1.0;
                    last_gush_m1 = 1.0;
                    {
                        let mut m = metrics.write();
                        if active_playing {
                            m.playhead_ms = playhead_ms;
                            m.duration_ms = duration_ms;
                            m.is_playing = true;
                            m.playback_speed = mpv_stat.speed;
                        } else {
                            m.is_playing = false;
                        }
                        m.edge_m1_power = 1.0;
                        m.edge_m2_power = 1.0;
                        m.gush_m1_power = 1.0;
                        m.extrema_locked = false;
                    }
                    ui_metrics_zeroed = false;
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }

                if active_playing {
                    was_active_or_playing = true;
                    inactive_ticks = 0;

                    let cfg = config.read();

                    let p_guard = primary_script.read();
                    let e_guard = edge_script.read();
                    let g_guard = gush_script.read();

                    let any_solo = cfg.edge_m1.solo || cfg.edge_m2.solo || cfg.gush_m1.solo;

                    let edge_script_ref = e_guard.as_ref().or(p_guard.as_ref());
                    let gush_script_ref = g_guard.as_ref().or(p_guard.as_ref());

                    let edge_offset = intiface_stat
                        .edge_device_index
                        .map(|idx| intiface.get_device_latency_offset(idx))
                        .unwrap_or(0);
                    let edge_playhead_ms = playhead_ms + edge_offset;

                    let gush_offset = intiface_stat
                        .gush_device_index
                        .map(|idx| intiface.get_device_latency_offset(idx))
                        .unwrap_or(0);
                    let gush_playhead_ms = playhead_ms + gush_offset;

                    // Evaluate Edge 2 Motor 1 (Tip)
                    let m1_val = if let Some(s) = edge_script_ref {
                        cfg.edge_m1.evaluate(edge_playhead_ms, s, any_solo, mpv_stat.speed)
                    } else {
                        0.0
                    };

                    // Evaluate Edge 2 Motor 2 (Base)
                    let m2_val = if let Some(s) = edge_script_ref {
                        cfg.edge_m2.evaluate(edge_playhead_ms, s, any_solo, mpv_stat.speed)
                    } else {
                        0.0
                    };

                    // Evaluate Gush 2 Motor 1
                    let gush_val = if let Some(s) = gush_script_ref {
                        cfg.gush_m1.evaluate(gush_playhead_ms, s, any_solo, mpv_stat.speed)
                    } else {
                        0.0
                    };

                    let (edge_is_at_extrema, edge_ms_to_extrema) = if let Some(s) = edge_script_ref {
                        s.extrema_proximity(edge_playhead_ms)
                    } else {
                        (false, None)
                    };

                    let (gush_is_at_extrema, gush_ms_to_extrema) = if let Some(s) = gush_script_ref {
                        s.extrema_proximity(gush_playhead_ms)
                    } else {
                        (false, None)
                    };

                    let edge_extrema_sync = cfg.edge_m1.extrema_sync || cfg.edge_m2.extrema_sync;
                    let gush_extrema_sync = cfg.gush_m1.extrema_sync;

                    let m1_smooth = edge_m1_smoother.update(m1_val, cfg.edge_m1.smoothing_ms);
                    let m2_smooth = edge_m2_smoother.update(m2_val, cfg.edge_m2.smoothing_ms);
                    let gush_smooth = gush_m1_smoother.update(gush_val, cfg.gush_m1.smoothing_ms);

                    let linear_script_ref = p_guard.as_ref().or(e_guard.as_ref());
                    let l_min = cfg.linear_min.clamp(0.0, 0.95);
                    let l_max = cfg.linear_max.clamp(l_min + 0.05, 1.0);
                    let speed = mpv_stat.speed.max(0.1);
                    let speed_q = (speed * 100.0).round() as u32;

                    let axis_guard = axis_scripts.read();
                    let has_aux_axes = axis_guard.iter().any(Option::is_some);

                    // Pre-evaluate per-device LinearCmd targets with individual device offsets (H1)
                    // and multi-axis linear vectors for OSR2/SR6-class hardware (H2).
                    type LinearDispatchEntry = (u32, u64, u32, Vec<(u32, u32, f64)>);
                    let mut linear_dispatches: Vec<LinearDispatchEntry> = Vec::new();
                    for dev in &intiface_stat.devices {
                        if !dev.supports_linear || !dev.enabled {
                            continue;
                        }
                        let dev_playhead_ms = (playhead_ms + dev.latency_offset_ms).max(0) as u64;
                        if let Some((_k1, k2)) = linear_script_ref.and_then(|s| s.active_segment(dev_playhead_ms)) {
                            let adjusted_duration =
                                ((k2.0.saturating_sub(dev_playhead_ms) as f64) / speed).max(20.0) as u32;
                            let mapped_pos =
                                l_min + ((k2.1 as f64 / 100.0).clamp(0.0, 1.0)) * (l_max - l_min);

                            let mut vectors = vec![(0u32, adjusted_duration, mapped_pos)];
                            if dev.linear_actuators_count > 1 && has_aux_axes {
                                let aux_mapping = [
                                    (1u32, AXIS_SURGE),
                                    (2u32, AXIS_SWAY),
                                    (3u32, AXIS_ROLL),
                                    (4u32, AXIS_PITCH),
                                ];
                                for (vec_idx, axis_slot) in aux_mapping {
                                    if vec_idx < dev.linear_actuators_count {
                                        if let Some(ax_script) = axis_guard[axis_slot].as_ref() {
                                            if let Some(cmd) = ax_script.interpolate_linear_cmd(dev_playhead_ms) {
                                                let ax_dur =
                                                    ((cmd.duration_ms as f64) / speed).max(20.0) as u32;
                                                vectors.push((vec_idx, ax_dur, cmd.target_pos));
                                            }
                                        }
                                    }
                                }
                            }
                            let mapped_pos_q = (mapped_pos * 1000.0).round() as u32;
                            linear_dispatches.push((dev.index, k2.0, mapped_pos_q, vectors));
                        }
                    }

                    // Evaluate secondary multi-axis funscripts cleanly into zero-alloc struct
                    let mut evaluated_axes = AxisPositions::default();
                    if has_aux_axes {
                        for (slot_idx, opt_script) in axis_guard.iter().enumerate() {
                            if let Some(script) = opt_script {
                                let (pos, _vel, _rev, _up) = script.evaluate_at(playhead_ms);
                                evaluated_axes.set_slot(slot_idx, (pos / 100.0).clamp(0.0, 1.0));
                            }
                        }
                    }

                    let now = Instant::now();

                    // Transmit multi-axis companion channels to RotateCmd and typed ScalarCmd actuators
                    // using each device's individual `latency_offset_ms`.
                    if has_aux_axes && last_aux_axis_send.elapsed() >= Duration::from_millis(70) {
                        let eval_axis_at = |slot: usize, t_ms: i64| -> Option<f32> {
                            axis_guard[slot]
                                .as_ref()
                                .map(|s| (s.evaluate_at(t_ms).0 / 100.0).clamp(0.0, 1.0))
                        };
                        let mut sent_any_aux = false;
                        for dev in &intiface_stat.devices {
                            if !dev.enabled {
                                continue;
                            }
                            let dev_t = playhead_ms + dev.latency_offset_ms;
                            if dev.supports_rotate {
                                if let Some(twist_val) = eval_axis_at(AXIS_TWIST, dev_t)
                                    .or_else(|| eval_axis_at(AXIS_ROLL, dev_t))
                                    .or_else(|| eval_axis_at(AXIS_YAW, dev_t))
                                {
                                    let speed_norm = ((twist_val - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                                    let clockwise = twist_val >= 0.5;
                                    let prev = last_rotate_val.get(&dev.index).copied().unwrap_or(-1.0);
                                    if (twist_val - prev).abs() >= 0.02 {
                                        intiface.send_rotate(dev.index, 0, speed_norm as f64, clockwise);
                                        last_rotate_val.insert(dev.index, twist_val);
                                        sent_any_aux = true;
                                    }
                                }
                            }
                            if let Some(suction_val) = eval_axis_at(AXIS_SUCTION, dev_t)
                                .or_else(|| eval_axis_at(AXIS_PUMP, dev_t))
                            {
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Constrict", suction_val);
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Inflate", suction_val);
                            }
                            if let Some(osc_val) = eval_axis_at(AXIS_TWIST, dev_t)
                                .or_else(|| eval_axis_at(AXIS_SURGE, dev_t))
                            {
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Oscillate", osc_val);
                            }
                        }
                        if sent_any_aux {
                            last_aux_axis_send = now;
                        }
                    }

                    drop(axis_guard);
                    drop(cfg);
                    drop(p_guard);
                    drop(e_guard);
                    drop(g_guard);

                    // Transmit to Edge 2
                    if let Some(edge_idx) = intiface_stat.edge_device_index {
                        let edge_power_zero = m1_smooth == 0.0 && m2_smooth == 0.0;
                        let last_edge_zero = last_edge_m1 == 0.0 && last_edge_m2 == 0.0;

                        if edge_power_zero && !last_edge_zero {
                            // Immediate zero command (stop) without rate-limiting
                            intiface.send_vibrate_dual(edge_idx, 0.0, 0.0);
                            last_edge_m1 = 0.0;
                            last_edge_m2 = 0.0;
                            last_edge_send = now;
                        } else if !edge_power_zero {
                            let edge_changed = (m1_smooth - last_edge_m1).abs() >= 0.005 || (m2_smooth - last_edge_m2).abs() >= 0.005;
                            if should_transmit(last_edge_send.elapsed(), edge_changed, edge_is_at_extrema, edge_ms_to_extrema, edge_extrema_sync) {
                                intiface.send_vibrate_dual(edge_idx, m1_smooth, m2_smooth);
                                last_edge_m1 = m1_smooth;
                                last_edge_m2 = m2_smooth;
                                last_edge_send = now;
                                if edge_is_at_extrema && edge_extrema_sync {
                                    last_extrema_locked = now;
                                }
                            }
                        }
                    }

                    // Transmit to Gush 2
                    if let Some(gush_idx) = intiface_stat.gush_device_index {
                        let gush_power_zero = gush_smooth == 0.0;
                        let last_gush_zero = last_gush_m1 == 0.0;

                        if gush_power_zero && !last_gush_zero {
                            // Immediate zero command (stop) without rate-limiting
                            intiface.send_vibrate_single(gush_idx, 0, 0.0);
                            last_gush_m1 = 0.0;
                            last_gush_send = now;
                        } else if !gush_power_zero {
                            let gush_changed = (gush_smooth - last_gush_m1).abs() >= 0.005;
                            if should_transmit(last_gush_send.elapsed(), gush_changed, gush_is_at_extrema, gush_ms_to_extrema, gush_extrema_sync) {
                                intiface.send_vibrate_single(gush_idx, 0, gush_smooth);
                                last_gush_m1 = gush_smooth;
                                last_gush_send = now;
                                if gush_is_at_extrema && gush_extrema_sync {
                                    last_extrema_locked = now;
                                }
                            }
                        }
                    }

                    // Transmit to Linear devices (The Handy, OSR2, SR6, etc.) only on segment target/speed changes (H1 + H2)
                    for (dev_idx, target_at_ms, mapped_pos_q, vectors) in linear_dispatches {
                        let key = (target_at_ms, mapped_pos_q, speed_q);
                        let changed = last_linear_targets.get(&dev_idx).copied() != Some(key);
                        if changed {
                            if vectors.len() > 1 {
                                intiface.send_linear_vectors(dev_idx, &vectors);
                            } else if let Some(&(_, adj_dur, mapped_pos)) = vectors.first() {
                                intiface.send_linear(dev_idx, adj_dur, mapped_pos);
                            }
                            last_linear_targets.insert(dev_idx, key);
                        }
                    }

                    // Update UI metrics
                    {
                        let mut m = metrics.write();
                        m.playhead_ms = playhead_ms;
                        m.duration_ms = duration_ms;
                        m.is_playing = true;
                        m.edge_m1_power = m1_smooth;
                        m.edge_m2_power = m2_smooth;
                        m.gush_m1_power = gush_smooth;
                        m.extrema_locked = last_extrema_locked.elapsed().as_millis() <= 120;
                        m.playback_speed = mpv_stat.speed;
                        m.axis_positions = evaluated_axes;
                        ui_metrics_zeroed = false;
                    }

                    std::thread::sleep(Duration::from_millis(20)); // 50Hz active sync loop
                } else {
                    inactive_ticks = inactive_ticks.saturating_add(1);
                    // Require at least 2 consecutive inactive ticks before treating as full pause,
                    // protecting against transient 1-tick MPV property read glitches.
                    if inactive_ticks >= 2 {
                        edge_m1_smoother.reset();
                        edge_m2_smoother.reset();
                        gush_m1_smoother.reset();

                        if was_active_or_playing || last_edge_m1 > 0.0 || last_edge_m2 > 0.0 || last_gush_m1 > 0.0 {
                            intiface.emergency_stop_all();
                            last_edge_m1 = 0.0;
                            last_edge_m2 = 0.0;
                            last_gush_m1 = 0.0;
                            last_linear_targets.clear();
                            last_rotate_val.clear();
                            was_active_or_playing = false;
                        }

                        if !ui_metrics_zeroed {
                            let mut m = metrics.write();
                            m.is_playing = false;
                            m.edge_m1_power = 0.0;
                            m.edge_m2_power = 0.0;
                            m.gush_m1_power = 0.0;
                            m.extrema_locked = false;
                            m.axis_positions.clear();
                            ui_metrics_zeroed = true;
                        }
                        let idle_sleep = if mpv_stat.is_active { 45 } else { 80 };
                        std::thread::sleep(Duration::from_millis(idle_sleep));
                    } else {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        });

        worker
    }

    /// Automatically discovers and attaches funscripts for a video path without reloading MPV.
    pub fn update_active_scripts_for_path(&self, video_path: &Path) {
        load_scripts_for_video(
            video_path,
            &self.primary_script,
            &self.edge_script,
            &self.gush_script,
            &self.axis_scripts,
            &self.metrics,
            &self.config,
        );
    }

    /// Dynamically switches the active primary funscript during playback or standby.
    pub fn set_active_primary_script(&self, video_path: &Path, script_path: &Path) -> anyhow::Result<()> {
        self.apply_primary_script_internal(video_path, script_path, false)?;
        Ok(())
    }

    /// Persists the script preference for `video_path` and hot-loads it into active playback
    /// only if `video_path` is still the currently active video. Returns `true` if hot-loaded.
    pub fn set_active_primary_script_if_current(&self, video_path: &Path, script_path: &Path) -> anyhow::Result<bool> {
        self.apply_primary_script_internal(video_path, script_path, true)
    }

    fn apply_primary_script_internal(
        &self,
        video_path: &Path,
        script_path: &Path,
        only_if_current: bool,
    ) -> anyhow::Result<bool> {
        let loaded = Funscript::load_from_file(script_path)?;

        // Always persist preference in config, dropping write lock before performing disk I/O.
        let (central_scripts_dir, cfg_snapshot) = {
            let mut cfg = self.config.write();
            cfg.record_selected_script(video_path.to_path_buf(), script_path.to_path_buf());
            (cfg.ai_scripts_dir.clone(), cfg.clone())
        };
        let _ = cfg_snapshot.save();

        if only_if_current {
            let is_current = self
                .metrics
                .read()
                .current_video_path
                .as_deref()
                .is_some_and(|cur| paths_match(cur, video_path));
            if !is_current {
                return Ok(false);
            }
        }

        let heatmap = Arc::new(loaded.generate_heatmap(400));
        let curve_points = Arc::new(loaded.generate_curve_points(400));
        let duration_ms = loaded.duration_ms();

        let mut available = crate::library::LibraryManager::discover_funscripts_for_video(
            video_path,
            Some(&central_scripts_dir),
        );
        if !available.contains(&script_path.to_path_buf()) {
            available.push(script_path.to_path_buf());
        }

        *self.primary_script.write() = Some(loaded);

        {
            let mut m = self.metrics.write();
            m.has_primary_script = true;
            m.current_primary_script_path = Some(script_path.to_path_buf());
            m.heatmap = heatmap;
            m.curve_points = curve_points;
            m.available_scripts = Arc::new(available);
            if duration_ms > 0 && m.duration_ms == 0 {
                m.duration_ms = duration_ms;
            }
        }

        debug_log(
            LogSubsystem::SyncWorker,
            LogLevel::Info,
            format!("Switched active primary script to {}", script_path.display()),
        );
        Ok(true)
    }

    pub fn pause_sync(&self) {
        self.intiface.emergency_stop_all();
        let mut m = self.metrics.write();
        m.is_playing = false;
        m.edge_m1_power = 0.0;
        m.edge_m2_power = 0.0;
        m.gush_m1_power = 0.0;
        m.extrema_locked = false;
    }

    /// Stops hardware output and clears loaded scripts and active media telemetry.
    pub fn clear_active_media(&self) {
        self.pause_sync();
        *self.primary_script.write() = None;
        *self.edge_script.write() = None;
        *self.gush_script.write() = None;
        *self.axis_scripts.write() = std::array::from_fn(|_| None);
        *self.loading_video.lock() = None;

        let mut m = self.metrics.write();
        m.playhead_ms = 0;
        m.duration_ms = 0;
        m.current_title.clear();
        m.current_video_path = None;
        m.has_primary_script = false;
        m.has_edge_script = false;
        m.has_gush_script = false;
        m.heatmap = Arc::new(Vec::new());
        m.curve_points = Arc::new(Vec::new());
        m.current_primary_script_path = None;
        m.available_scripts = Arc::new(Vec::new());
        m.axis_positions.clear();
    }

    pub fn toggle_panic(&self) {
        let current = self.emergency_panic.load(Ordering::Relaxed);
        let next = !current;
        if next {
            self.orgasm_mode.store(false, Ordering::Relaxed);
        }
        self.emergency_panic.store(next, Ordering::Relaxed);
    }

    pub fn is_panic(&self) -> bool {
        self.emergency_panic.load(Ordering::Relaxed)
    }

    /// Toggles Orgasm Mode (cranks all enabled haptic actuators to maximum). Returns the new state.
    pub fn toggle_orgasm_mode(&self) -> bool {
        let next = !self.orgasm_mode.load(Ordering::Relaxed);
        self.set_orgasm_mode(next);
        next
    }

    pub fn set_orgasm_mode(&self, active: bool) {
        let prev = self.orgasm_mode.swap(active, Ordering::Relaxed);
        if active && self.emergency_panic.load(Ordering::Relaxed) {
            self.emergency_panic.store(false, Ordering::Relaxed);
        }
        if !active && prev {
            self.intiface.emergency_stop_all();
        }
    }

    pub fn is_orgasm_mode(&self) -> bool {
        self.orgasm_mode.load(Ordering::Relaxed)
    }

    /// Temporarily mutes or unmutes all haptic output while allowing video and audio playback to continue.
    pub fn set_haptic_muted(&self, muted: bool) {
        let prev = self.haptic_muted.swap(muted, Ordering::Relaxed);
        if muted && !prev {
            self.intiface.emergency_stop_all();
            let mut m = self.metrics.write();
            m.edge_m1_power = 0.0;
            m.edge_m2_power = 0.0;
            m.gush_m1_power = 0.0;
            m.extrema_locked = false;
            m.axis_positions.clear();
        }
    }

    pub fn is_haptic_muted(&self) -> bool {
        self.haptic_muted.load(Ordering::Relaxed)
    }

    pub fn test_pulse_motor(&self, dev_type: u8, motor_idx: u32) {
        let intiface = self.intiface.clone();
        let stat = intiface.get_state();

        let target_dev = if dev_type == 0 {
            stat.edge_device_index.or_else(|| stat.devices.first().map(|d| d.index))
        } else {
            stat.gush_device_index.or_else(|| {
                if stat.devices.len() > 1 {
                    Some(stat.devices[1].index)
                } else {
                    stat.devices.first().map(|d| d.index)
                }
            })
        };

        if let Some(idx) = target_dev {
            let gen_counter = self.test_pulse_gen.clone();
            let my_gen = gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
            debug_log(
                LogSubsystem::SyncWorker,
                LogLevel::Info,
                format!("Sending test vibration pulse to device #{idx}, motor #{motor_idx}"),
            );
            std::thread::spawn(move || {
                if dev_type == 0 {
                    if motor_idx == 0 {
                        intiface.send_vibrate_dual(idx, 0.55, 0.0);
                    } else {
                        intiface.send_vibrate_dual(idx, 0.0, 0.55);
                    }
                } else {
                    intiface.send_vibrate_single(idx, motor_idx, 0.55);
                }

                std::thread::sleep(Duration::from_millis(400));

                if gen_counter.load(Ordering::SeqCst) == my_gen {
                    if dev_type == 0 {
                        intiface.send_vibrate_dual(idx, 0.0, 0.0);
                    } else {
                        intiface.send_vibrate_single(idx, motor_idx, 0.0);
                    }
                }
            });
        } else {
            debug_log(
                LogSubsystem::SyncWorker,
                LogLevel::Warn,
                "Test pulse ignored: no device connected in Intiface".to_string(),
            );
        }
    }

    pub fn get_metrics(&self) -> LivePlaybackMetrics {
        self.metrics.read().clone()
    }

    pub fn set_scrubbing(&self, scrubbing: bool) {
        self.is_scrubbing.store(scrubbing, Ordering::Relaxed);
        self.metrics.write().is_scrubbing = scrubbing;
        if scrubbing {
            self.intiface.emergency_stop_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_transmit_scheduler() {
        // 1. Strict hardware cooldown (< 48ms) must always reject
        assert!(!should_transmit(Duration::from_millis(40), true, true, Some(0), true));
        assert!(!should_transmit(Duration::from_millis(40), true, false, None, false));

        // 2. Keepalive (>= 150ms) must always trigger
        assert!(should_transmit(Duration::from_millis(150), false, false, None, false));
        assert!(should_transmit(Duration::from_millis(160), false, false, None, true));

        // 3. Extrema sync enabled:
        // Priority 1: At turnaround apex with cooldown satisfied (>= 48ms) -> immediate send!
        assert!(should_transmit(Duration::from_millis(50), true, true, Some(0), true));

        // Priority 2: Imminent apex hold-off (<= 25ms away, elapsed < 85ms) -> hold off
        assert!(!should_transmit(Duration::from_millis(60), true, false, Some(18), true));

        // But past 85ms, do not hold off indefinitely
        assert!(should_transmit(Duration::from_millis(90), true, false, Some(18), true));

        // Priority 3: Normal cadence (>= 70ms with changes)
        assert!(should_transmit(Duration::from_millis(72), true, false, Some(350), true));
        assert!(!should_transmit(Duration::from_millis(60), true, false, Some(350), true));

        // 4. Extrema sync disabled: standard 70ms clock only
        assert!(!should_transmit(Duration::from_millis(50), true, true, Some(0), false));
        assert!(should_transmit(Duration::from_millis(72), true, true, Some(0), false));
    }

    #[tokio::test]
    async fn test_load_media_without_funscript() {
        let temp_dir = std::env::temp_dir().join("funsync_test_no_funscript");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);
        let mp3_path = temp_dir.join("sample_audio.mp3");
        let _ = std::fs::write(&mp3_path, b"");

        let config = Arc::new(RwLock::new(AppConfig::default()));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config.clone(), mpv, intiface);

        // Load media without a funscript
        worker.update_active_scripts_for_path(&mp3_path);

        let m = worker.get_metrics();
        assert!(!m.has_primary_script, "No funscript file on disk should mean no primary script");
        assert_eq!(m.current_video_path.as_deref(), Some(mp3_path.as_path()));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_hot_load_primary_script_if_current() {
        let temp_dir = std::env::temp_dir().join("funsync_test_hot_load");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let vid_a = temp_dir.join("video_a.mp4");
        let vid_b = temp_dir.join("video_b.mp4");
        std::fs::write(&vid_a, b"dummy").unwrap();
        std::fs::write(&vid_b, b"dummy").unwrap();

        let script_a = temp_dir.join("video_a.ai.funscript");
        let script_b = temp_dir.join("video_b.ai.funscript");
        let funscript_json = r#"{"actions":[{"at":0,"pos":0},{"at":500,"pos":100},{"at":1000,"pos":0}]}"#;
        std::fs::write(&script_a, funscript_json).unwrap();
        std::fs::write(&script_b, funscript_json).unwrap();

        let cfg = AppConfig {
            ai_scripts_dir: temp_dir.clone(),
            ..Default::default()
        };
        let config = Arc::new(RwLock::new(cfg));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config.clone(), mpv, intiface);

        // Start playing video_a before any funscript exists for it in metrics
        let vid_unscripted = temp_dir.join("unscripted.mp4");
        std::fs::write(&vid_unscripted, b"dummy").unwrap();
        worker.update_active_scripts_for_path(&vid_unscripted);
        assert!(!worker.get_metrics().has_primary_script);

        // A script finishing for a DIFFERENT video must NOT overwrite the active video
        let applied_other = worker
            .set_active_primary_script_if_current(&vid_b, &script_b)
            .unwrap();
        assert!(!applied_other);
        assert!(!worker.get_metrics().has_primary_script);

        // Now simulate script finishing for the currently playing video
        let unscripted_ai = temp_dir.join("unscripted.ai.funscript");
        std::fs::write(&unscripted_ai, funscript_json).unwrap();
        let applied_current = worker
            .set_active_primary_script_if_current(&vid_unscripted, &unscripted_ai)
            .unwrap();
        assert!(applied_current);

        let metrics = worker.get_metrics();
        assert!(metrics.has_primary_script);
        assert_eq!(metrics.current_primary_script_path.as_deref(), Some(unscripted_ai.as_path()));
        assert!(metrics.available_scripts.contains(&unscripted_ai));
        assert!(metrics.heatmap.iter().any(|&v| v > 0.0));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_edge_script_fallback_heatmap() {
        let temp_dir = std::env::temp_dir().join(format!("funsync_edge_fallback_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let vid = temp_dir.join("clip.mp4");
        std::fs::write(&vid, b"dummy").unwrap();
        let edge_script = temp_dir.join("clip.edge.funscript");
        let funscript_json = r#"{"actions":[{"at":0,"pos":0},{"at":250,"pos":100},{"at":500,"pos":0}]}"#;
        std::fs::write(&edge_script, funscript_json).unwrap();

        let cfg = AppConfig {
            ai_scripts_dir: temp_dir.join("central"),
            ..Default::default()
        };
        let config = Arc::new(RwLock::new(cfg));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config, mpv, intiface);

        worker.update_active_scripts_for_path(&vid);
        let m = worker.get_metrics();
        assert!(m.has_edge_script);
        assert!(m.heatmap.iter().any(|&v| v > 0.0));
        assert!(m.duration_ms >= 500);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_haptic_mute_zeros_output_while_playback_continues() {
        let temp_dir = std::env::temp_dir().join(format!("funsync_haptic_mute_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let vid = temp_dir.join("clip.mp4");
        std::fs::write(&vid, b"dummy").unwrap();
        let script = temp_dir.join("clip.funscript");
        let funscript_json = r#"{"actions":[{"at":0,"pos":0},{"at":500,"pos":100},{"at":1000,"pos":0}]}"#;
        std::fs::write(&script, funscript_json).unwrap();

        let cfg = AppConfig {
            ai_scripts_dir: temp_dir.join("central"),
            ..Default::default()
        };
        let config = Arc::new(RwLock::new(cfg));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config, mpv.clone(), intiface);

        worker.update_active_scripts_for_path(&vid);
        mpv.update_from_embedded(Some(vid.clone()), 0.25, 2.0, false, 1.0, false);

        // Wait briefly for 50Hz loop to evaluate nonzero haptic output
        for _ in 0..20 {
            if worker.get_metrics().edge_m1_power > 0.0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(worker.get_metrics().edge_m1_power > 0.0);

        // Mute haptics while playback continues advancing
        worker.set_haptic_muted(true);
        assert!(worker.is_haptic_muted());
        mpv.update_from_embedded(Some(vid.clone()), 0.45, 2.0, false, 1.0, false);
        tokio::time::sleep(Duration::from_millis(70)).await;

        let muted_metrics = worker.get_metrics();
        assert!(muted_metrics.is_playing);
        assert!(muted_metrics.playhead_ms >= 400);
        assert_eq!(muted_metrics.edge_m1_power, 0.0);
        assert_eq!(muted_metrics.edge_m2_power, 0.0);
        assert_eq!(muted_metrics.gush_m1_power, 0.0);

        // Unmute haptics -> output resumes
        worker.set_haptic_muted(false);
        assert!(!worker.is_haptic_muted());
        for _ in 0..20 {
            if worker.get_metrics().edge_m1_power > 0.0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(worker.get_metrics().edge_m1_power > 0.0);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_orgasm_mode_cranks_max_and_respects_mute_and_panic() {
        let config = Arc::new(RwLock::new(AppConfig::default()));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config, mpv, intiface);

        // Even while idle/paused, toggling Orgasm Mode cranks output to 1.0
        assert!(worker.toggle_orgasm_mode());
        assert!(worker.is_orgasm_mode());
        for _ in 0..20 {
            let m = worker.get_metrics();
            if (m.edge_m1_power - 1.0).abs() < 1e-4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let m = worker.get_metrics();
        assert!((m.edge_m1_power - 1.0).abs() < 1e-4);
        assert!((m.edge_m2_power - 1.0).abs() < 1e-4);
        assert!((m.gush_m1_power - 1.0).abs() < 1e-4);

        // Hold-mute overrides Orgasm Mode temporarily while held
        worker.set_haptic_muted(true);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(worker.get_metrics().edge_m1_power, 0.0);
        assert!(worker.is_orgasm_mode());

        // Releasing hold-mute restores Orgasm Mode output
        worker.set_haptic_muted(false);
        for _ in 0..20 {
            if (worker.get_metrics().edge_m1_power - 1.0).abs() < 1e-4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!((worker.get_metrics().edge_m1_power - 1.0).abs() < 1e-4);

        // Emergency Panic Stop overrides & clears Orgasm Mode
        worker.toggle_panic();
        assert!(worker.is_panic());
        assert!(!worker.is_orgasm_mode());
        tokio::time::sleep(Duration::from_millis(70)).await;
        assert_eq!(worker.get_metrics().edge_m1_power, 0.0);

        // Toggling off from clean state works
        worker.toggle_panic();
        assert!(!worker.is_panic());
        assert!(worker.toggle_orgasm_mode());
        assert!(!worker.toggle_orgasm_mode());
    }
}
