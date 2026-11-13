use crate::config::AppConfig;
use crate::funscript::Funscript;
use crate::intiface::IntifaceClient;
use crate::mpv_controller::MpvController;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    pub available_scripts: Vec<PathBuf>,
    pub is_scrubbing: bool,
    pub a_b_loop: Option<(f64, f64)>,
    pub playback_speed: f64,
    pub axis_positions: HashMap<String, f32>,
}

pub struct SyncWorker {
    metrics: Arc<RwLock<LivePlaybackMetrics>>,
    config: Arc<RwLock<AppConfig>>,
    intiface: Arc<IntifaceClient>,
    primary_script: Arc<RwLock<Option<Funscript>>>,
    edge_script: Arc<RwLock<Option<Funscript>>>,
    gush_script: Arc<RwLock<Option<Funscript>>>,
    axis_scripts: Arc<RwLock<HashMap<String, Funscript>>>,
    emergency_panic: Arc<AtomicBool>,
    is_running: Arc<AtomicBool>,
    is_scrubbing: Arc<AtomicBool>,
    a_b_loop: Arc<RwLock<Option<(f64, f64)>>>,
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
    axis_scripts: &Arc<RwLock<HashMap<String, Funscript>>>,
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
    let mut loaded_axes = HashMap::new();
    let recognized_axes = ["surge", "sway", "pitch", "roll", "twist", "yaw", "suction", "pump"];
    for axis in &recognized_axes {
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
                loaded_axes.insert(axis.to_string(), fs);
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
        (Arc::new(vec![0.0; 400]), Arc::new(vec![0.0; 400]))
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
        m.available_scripts = available;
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
        let saved_loop = config.read().a_b_loop;
        let init_metrics = LivePlaybackMetrics {
            a_b_loop: saved_loop,
            ..Default::default()
        };
        let metrics = Arc::new(RwLock::new(init_metrics));
        let primary_script = Arc::new(RwLock::new(None));
        let edge_script = Arc::new(RwLock::new(None));
        let gush_script = Arc::new(RwLock::new(None));
        let axis_scripts = Arc::new(RwLock::new(HashMap::new()));
        let emergency_panic = Arc::new(AtomicBool::new(false));
        let is_running = Arc::new(AtomicBool::new(true));
        let is_scrubbing = Arc::new(AtomicBool::new(false));
        let a_b_loop = Arc::new(RwLock::new(saved_loop));
        let worker = Arc::new(Self {
            metrics: metrics.clone(),
            config: config.clone(),
            intiface: intiface.clone(),
            primary_script: primary_script.clone(),
            edge_script: edge_script.clone(),
            gush_script: gush_script.clone(),
            axis_scripts: axis_scripts.clone(),
            emergency_panic: emergency_panic.clone(),
            is_running: is_running.clone(),
            is_scrubbing: is_scrubbing.clone(),
            a_b_loop: a_b_loop.clone(),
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
            let mut last_ab_seek = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_linear_targets: HashMap<u32, (u64, u32, u32)> = HashMap::new();
            let mut last_aux_axis_send = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
            let mut last_rotate_val: HashMap<u32, f32> = HashMap::new();
            let mut was_active_or_playing = false;
            let mut inactive_ticks: u32 = 0;

            while is_running.load(Ordering::Relaxed) {
                let mpv_stat = mpv.get_status();
                let intiface_stat = intiface.get_state();
                let is_panic = emergency_panic.load(Ordering::Relaxed);

                if is_panic {
                    if was_active_or_playing {
                        intiface.emergency_stop_all();
                        was_active_or_playing = false;
                    }
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                    inactive_ticks = 2;
                    let mut m = metrics.write();
                    m.edge_m1_power = 0.0;
                    m.edge_m2_power = 0.0;
                    m.gush_m1_power = 0.0;
                    m.extrema_locked = false;
                    last_edge_m1 = 0.0;
                    last_edge_m2 = 0.0;
                    last_gush_m1 = 0.0;
                    last_linear_targets.clear();
                    last_rotate_val.clear();
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }

                let is_scrub = is_scrubbing.load(Ordering::Relaxed);
                if is_scrub {
                    if was_active_or_playing || last_edge_m1 > 0.0 || last_edge_m2 > 0.0 || last_gush_m1 > 0.0 {
                        intiface.emergency_stop_all();
                        was_active_or_playing = false;
                        last_edge_m1 = 0.0;
                        last_edge_m2 = 0.0;
                        last_gush_m1 = 0.0;
                    }
                    last_linear_targets.clear();
                    last_rotate_val.clear();
                    edge_m1_smoother.reset();
                    edge_m2_smoother.reset();
                    gush_m1_smoother.reset();
                    let mut m = metrics.write();
                    m.is_scrubbing = true;
                    m.edge_m1_power = 0.0;
                    m.edge_m2_power = 0.0;
                    m.gush_m1_power = 0.0;
                    std::thread::sleep(Duration::from_millis(25));
                    continue;
                } else {
                    metrics.write().is_scrubbing = false;
                }

                if mpv_stat.is_active && !mpv_stat.paused && !mpv_stat.paused_for_cache {
                    was_active_or_playing = true;
                    inactive_ticks = 0;

                    // Auto-load scripts if track changed in MPV
                    if let Some(ref cf) = mpv_stat.current_file {
                        let need_reload = {
                            let m = metrics.read();
                            m.current_video_path.as_ref() != Some(cf)
                        };
                        if need_reload {
                            load_scripts_for_video(
                                cf,
                                &primary_script,
                                &edge_script,
                                &gush_script,
                                &axis_scripts,
                                &metrics,
                                &config,
                            );
                        }
                    }

                    let cfg = config.read();
                    let playhead_ms = (mpv_stat.position_secs * 1000.0) as i64 + cfg.global_offset_ms;
                    let duration_ms = (mpv_stat.duration_secs * 1000.0) as i64;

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

                    // Pre-evaluate per-device LinearCmd targets with individual device offsets (H1)
                    // and multi-axis linear vectors for OSR2/SR6-class hardware (H2).
                    let mut linear_dispatches: Vec<(u32, u64, u32, Vec<(u32, u32, f64)>)> = Vec::new();
                    {
                        let axis_guard = axis_scripts.read();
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
                                if dev.linear_actuators_count > 1 {
                                    // Map T-Code multi-axis companion scripts onto extra LinearCmd actuators
                                    let aux_mapping = [
                                        (1u32, "surge"),
                                        (2u32, "sway"),
                                        (3u32, "roll"),
                                        (4u32, "pitch"),
                                    ];
                                    for (vec_idx, axis_name) in aux_mapping {
                                        if vec_idx < dev.linear_actuators_count {
                                            if let Some(ax_script) = axis_guard.get(axis_name) {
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
                    }

                    // Evaluate secondary multi-axis funscripts (F-21 / H2)
                    let evaluated_axes = {
                        let guard = axis_scripts.read();
                        let mut map = HashMap::new();
                        for (axis_name, script) in guard.iter() {
                            let (pos, _vel, _rev, _up) = script.evaluate_at(playhead_ms);
                            map.insert(axis_name.clone(), (pos / 100.0).clamp(0.0, 1.0));
                        }
                        map
                    };

                    drop(cfg);
                    drop(p_guard);
                    drop(e_guard);
                    drop(g_guard);

                    let now = Instant::now();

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

                    // Transmit multi-axis companion channels to RotateCmd and typed ScalarCmd actuators (H2)
                    if !evaluated_axes.is_empty() && last_aux_axis_send.elapsed() >= Duration::from_millis(70) {
                        let mut sent_any_aux = false;
                        for dev in &intiface_stat.devices {
                            if !dev.enabled {
                                continue;
                            }
                            if dev.supports_rotate {
                                if let Some(&twist_val) = evaluated_axes
                                    .get("twist")
                                    .or_else(|| evaluated_axes.get("roll"))
                                    .or_else(|| evaluated_axes.get("yaw"))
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
                            if let Some(&suction_val) = evaluated_axes
                                .get("suction")
                                .or_else(|| evaluated_axes.get("pump"))
                            {
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Constrict", suction_val);
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Inflate", suction_val);
                            }
                            if let Some(&osc_val) = evaluated_axes
                                .get("twist")
                                .or_else(|| evaluated_axes.get("surge"))
                            {
                                sent_any_aux |= intiface.send_scalar_actuator(dev.index, "Oscillate", osc_val);
                            }
                        }
                        if sent_any_aux {
                            last_aux_axis_send = now;
                        }
                    }

                    // A/B loop enforcement with 200ms seek hysteresis cooldown (H4)
                    if let Some((start_sec, end_sec)) = *a_b_loop.read() {
                        if mpv_stat.position_secs >= end_sec
                            && end_sec > start_sec
                            && last_ab_seek.elapsed() >= Duration::from_millis(200)
                        {
                            let _ = mpv.seek(start_sec);
                            last_ab_seek = now;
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
                        m.a_b_loop = *a_b_loop.read();
                        m.axis_positions = evaluated_axes;
                    }
                } else {
                    inactive_ticks += 1;
                    // Require at least 2 consecutive inactive ticks (40ms) before treating as full pause,
                    // protecting against transient 1-tick MPV property read glitches!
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

                        let mut m = metrics.write();
                        m.is_playing = false;
                        m.edge_m1_power = 0.0;
                        m.edge_m2_power = 0.0;
                        m.gush_m1_power = 0.0;
                        m.extrema_locked = false;
                        m.axis_positions.clear();
                    }
                }

                std::thread::sleep(Duration::from_millis(20)); // 50Hz evaluation loop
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

        // Always persist preference in config
        let central_scripts_dir = {
            let mut cfg = self.config.write();
            cfg.selected_scripts.insert(video_path.to_path_buf(), script_path.to_path_buf());
            let _ = cfg.save();
            cfg.ai_scripts_dir.clone()
        };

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
            m.available_scripts = available;
            if duration_ms > 0 && m.duration_ms == 0 {
                m.duration_ms = duration_ms;
            }
        }

        println!("🎯 [SyncWorker] Switched active primary script to: {}", script_path.display());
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
        self.axis_scripts.write().clear();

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
        m.available_scripts.clear();
        m.axis_positions.clear();
    }

    pub fn toggle_panic(&self) {
        let current = self.emergency_panic.load(Ordering::Relaxed);
        self.emergency_panic.store(!current, Ordering::Relaxed);
    }

    pub fn is_panic(&self) -> bool {
        self.emergency_panic.load(Ordering::Relaxed)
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
            println!("⚡ [Test Pulse] Sending test vibration to device #{}, motor #{}", idx, motor_idx);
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

                if dev_type == 0 {
                    intiface.send_vibrate_dual(idx, 0.0, 0.0);
                } else {
                    intiface.send_vibrate_single(idx, motor_idx, 0.0);
                }
            });
        } else {
            eprintln!("⚠ [Test Pulse] No device connected in Intiface! Please scan and connect a device.");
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

    fn apply_a_b_loop(&self, new_loop: Option<(f64, f64)>) {
        *self.a_b_loop.write() = new_loop;
        self.metrics.write().a_b_loop = new_loop;
        let mut cfg = self.config.write();
        cfg.a_b_loop = new_loop;
        let _ = cfg.save();
    }

    pub fn set_loop_a(&self, pos_sec: f64) {
        let new_loop = match *self.a_b_loop.read() {
            Some((_, b)) if b > pos_sec => Some((pos_sec, b)),
            _ => Some((pos_sec, pos_sec + 10.0)),
        };
        self.apply_a_b_loop(new_loop);
    }

    pub fn set_loop_b(&self, pos_sec: f64) {
        let new_loop = match *self.a_b_loop.read() {
            Some((a, _)) if pos_sec > a => Some((a, pos_sec)),
            _ => Some((0.0, pos_sec)),
        };
        self.apply_a_b_loop(new_loop);
    }

    pub fn clear_loop(&self) {
        self.apply_a_b_loop(None);
    }

    #[allow(dead_code)]
    pub fn toggle_loop_at(&self, pos_sec: f64) {
        let next = match *self.a_b_loop.read() {
            None => Some((pos_sec, pos_sec + 10.0)),
            Some((a, _)) if pos_sec > a => Some((a, pos_sec)),
            _ => None,
        };
        self.apply_a_b_loop(next);
    }

    #[allow(dead_code)]
    pub fn get_a_b_loop(&self) -> Option<(f64, f64)> {
        *self.a_b_loop.read()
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
        let mp3_path = std::path::Path::new("/tmp/sample_audio.mp3");
        if !mp3_path.exists() {
            return;
        }

        let config = Arc::new(RwLock::new(AppConfig::default()));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config.clone(), mpv, intiface);

        // Load media without a funscript
        worker.update_active_scripts_for_path(mp3_path);

        let m = worker.get_metrics();
        assert!(!m.has_primary_script, "No funscript file on disk should mean no primary script");
        assert_eq!(m.current_video_path.as_deref(), Some(mp3_path));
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
    async fn test_a_b_loop_persists_to_config_and_restores() {
        let cfg = AppConfig {
            a_b_loop: Some((12.0, 24.0)),
            ..Default::default()
        };
        let config = Arc::new(RwLock::new(cfg));
        let mpv = MpvController::new();
        let (intiface, _jh) = IntifaceClient::new("ws://127.0.0.1:12345".to_string());
        let worker = SyncWorker::new(config.clone(), mpv, intiface);

        assert_eq!(worker.get_a_b_loop(), Some((12.0, 24.0)));
        assert_eq!(worker.get_metrics().a_b_loop, Some((12.0, 24.0)));

        worker.set_loop_a(5.0);
        assert_eq!(config.read().a_b_loop, Some((5.0, 24.0)));

        worker.set_loop_b(15.0);
        assert_eq!(config.read().a_b_loop, Some((5.0, 15.0)));

        worker.clear_loop();
        assert_eq!(config.read().a_b_loop, None);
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
}
