use crate::config::AiInferStyle;
use crate::ui::debug_console::{log as debug_log, LogLevel, LogSubsystem};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

const MAX_VIDEO_STATES: usize = 256;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiStylePreset {
    #[default]
    Balanced,
    Energetic,
    Smooth,
    Custom,
}

impl AiStylePreset {
    pub const ALL: [Self; 4] = [
        Self::Balanced,
        Self::Energetic,
        Self::Smooth,
        Self::Custom,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Balanced => "Balanced (Recommended)",
            Self::Energetic => "Energetic / EDM (Fast & Bouncy)",
            Self::Smooth => "Smooth / Chill (Gentle & Steady)",
            Self::Custom => "Custom Parameters",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Balanced => "Adaptive volume scaling with natural 16th-note bounce on high-energy peaks.",
            Self::Energetic => "Tighter beat response with higher speed (550 u/s) and rapid cadence for dance/techno.",
            Self::Smooth => "Wider stroke interval, higher silence gating, and no rapid subdivisions for a relaxed vibe.",
            Self::Custom => "Fine-tune silence threshold, response curve, cadence, and maximum motor velocity.",
        }
    }

    pub fn apply_to_params(&self, params: &mut AiJobParams) {
        match self {
            Self::Balanced => {
                params.preset = Self::Balanced;
                params.silence_thresh = 0.035;
                params.min_stroke = 0.08;
                params.curve_power = 1.8;
                params.max_speed = 450.0;
                params.min_interval_ms = 130;
                params.allow_bounce = true;
            }
            Self::Energetic => {
                params.preset = Self::Energetic;
                params.silence_thresh = 0.025;
                params.min_stroke = 0.10;
                params.curve_power = 1.5;
                params.max_speed = 550.0;
                params.min_interval_ms = 100;
                params.allow_bounce = true;
            }
            Self::Smooth => {
                params.preset = Self::Smooth;
                params.silence_thresh = 0.045;
                params.min_stroke = 0.06;
                params.curve_power = 2.2;
                params.max_speed = 350.0;
                params.min_interval_ms = 180;
                params.allow_bounce = false;
            }
            Self::Custom => {
                params.preset = Self::Custom;
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiJobParams {
    pub video_path: PathBuf,
    pub output_path: PathBuf,
    pub preset: AiStylePreset,
    pub silence_thresh: f32,
    pub min_stroke: f32,
    pub curve_power: f32,
    pub max_speed: f32,
    pub min_interval_ms: u32,
    pub allow_bounce: bool,
    pub infer_style: AiInferStyle,
    pub kick_sensitivity: f32,
    pub kick_boost: f32,
    pub dsp_only: bool,
    pub bpm_hint: Option<f32>,
    pub window_sec: f32,
    pub latency_ms: f32,
}

impl Default for AiJobParams {
    fn default() -> Self {
        Self {
            video_path: PathBuf::new(),
            output_path: PathBuf::new(),
            preset: AiStylePreset::Balanced,
            silence_thresh: 0.035,
            min_stroke: 0.08,
            curve_power: 1.8,
            max_speed: 450.0,
            min_interval_ms: 130,
            allow_bounce: true,
            infer_style: AiInferStyle::Music,
            kick_sensitivity: 1.0,
            kick_boost: 1.35,
            dsp_only: false,
            bpm_hint: None,
            window_sec: 15.0,
            latency_ms: 0.0,
        }
    }
}

/// Deterministic 32-bit FNV-1a hash folded from 64-bit so script filenames stay identical across Rust versions.
pub fn canonical_video_hash(video_path: &Path) -> String {
    let canonical = std::fs::canonicalize(video_path).unwrap_or_else(|_| video_path.to_path_buf());
    let path_str = canonical.to_string_lossy();
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in path_str.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", (hash ^ (hash >> 32)) as u32)
}

/// Legacy `DefaultHasher`-based hash preserved as a read-only discovery fallback for older generated scripts.
pub fn legacy_default_video_hash(video_path: &Path) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let canonical = std::fs::canonicalize(video_path).unwrap_or_else(|_| video_path.to_path_buf());
    let path_str = canonical.to_string_lossy();
    let mut hasher = DefaultHasher::new();
    path_str.hash(&mut hasher);
    let h = hasher.finish();
    format!("{:08x}", (h ^ (h >> 32)) as u32)
}

impl AiJobParams {
    pub fn new_for_video(video_path: &Path, output_dir: &Path, output_variant: &str) -> Self {
        let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
        let hash = canonical_video_hash(video_path);

        let output_filename = if output_variant.is_empty() || output_variant == "ai" {
            format!("{}_{}.ai.funscript", stem, hash)
        } else if output_variant == "primary" || output_variant == "default" {
            format!("{}_{}.funscript", stem, hash)
        } else {
            format!("{}_{}.{}.funscript", stem, hash, output_variant)
        };

        let output_path = output_dir.join(output_filename);

        Self {
            video_path: video_path.to_path_buf(),
            output_path,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiJobResult {
    pub video_path: PathBuf,
    pub output_path: PathBuf,
    pub bpm: f32,
    pub keyframes: usize,
    #[allow(dead_code)]
    pub elapsed_secs: f32,
}

#[derive(Debug, Default, Clone)]
pub enum AiJobState {
    #[default]
    Idle,
    Queued {
        video_path: PathBuf,
        #[allow(dead_code)]
        output_path: PathBuf,
    },
    Running {
        video_path: PathBuf,
        #[allow(dead_code)]
        output_path: PathBuf,
        started_at: Instant,
        status_msg: String,
    },
    Success {
        video_path: PathBuf,
        output_path: PathBuf,
        bpm: f32,
        keyframes: usize,
        elapsed_secs: f32,
    },
    Error {
        video_path: PathBuf,
        message: String,
    },
}

type AiCompletionCallback = Arc<dyn Fn(Result<AiJobResult, (PathBuf, String)>) + Send + Sync>;

#[derive(Clone)]
struct QueuedAiJob {
    params: AiJobParams,
    ai_dir: PathBuf,
    on_complete: AiCompletionCallback,
}

fn detect_direct_python() -> Option<&'static str> {
    static PYTHON_BIN: OnceLock<Option<&'static str>> = OnceLock::new();
    *PYTHON_BIN.get_or_init(|| {
        ["python3", "python"]
            .iter()
            .find(|cmd_name| {
                Command::new(cmd_name)
                    .arg("-c")
                    .arg("import numpy, librosa")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            })
            .copied()
    })
}

pub fn build_infer_args(params: &AiJobParams) -> Vec<String> {
    let mut args = vec![
        "--style".to_string(),
        params.infer_style.cli_arg().to_string(),
        "--silence_thresh".to_string(),
        params.silence_thresh.to_string(),
        "--min_stroke".to_string(),
        params.min_stroke.to_string(),
        "--curve_power".to_string(),
        params.curve_power.to_string(),
        "--max_speed".to_string(),
        params.max_speed.to_string(),
        "--min_interval".to_string(),
        params.min_interval_ms.to_string(),
        "--kick_sensitivity".to_string(),
        params.kick_sensitivity.to_string(),
        "--kick_boost".to_string(),
        params.kick_boost.to_string(),
        "--window_sec".to_string(),
        params.window_sec.to_string(),
        "--latency_ms".to_string(),
        params.latency_ms.to_string(),
    ];
    if !params.allow_bounce {
        args.push("--no_bounce".to_string());
    }
    if params.dsp_only {
        args.push("--dsp_only".to_string());
    }
    if let Some(bpm) = params.bpm_hint.filter(|&b| b > 0.0) {
        args.push("--bpm".to_string());
        args.push(format!("{:.1}", bpm));
    }
    args
}

fn shell_quote(arg: &str) -> String {
    let escaped = arg.replace('\'', "'\\''");
    format!("'{escaped}'")
}

fn build_infer_command(params: &AiJobParams, ai_dir: &Path, tmp_output_path: &Path) -> Command {
    let infer_py = ai_dir.join("infer.py");
    let shell_nix = ai_dir.join("shell.nix");
    let extra_args = build_infer_args(params);

    let mut cmd = if let Some(py_bin) = detect_direct_python() {
        let mut c = Command::new(py_bin);
        c.arg(&infer_py);
        c.arg("--input");
        c.arg(&params.video_path);
        c.arg("--output");
        c.arg(tmp_output_path);
        c.args(&extra_args);
        c
    } else {
        let mut c = Command::new("nix-shell");
        if shell_nix.exists() {
            c.arg(&shell_nix);
        }
        c.arg("--run");
        c.env("FS_INFER", &infer_py);
        c.env("FS_INPUT", &params.video_path);
        c.env("FS_OUTPUT", tmp_output_path);
        let quoted_extra: Vec<String> = extra_args.iter().map(|a| shell_quote(a)).collect();
        let run_str = format!(
            "python3 \"$FS_INFER\" --input \"$FS_INPUT\" --output \"$FS_OUTPUT\" {}",
            quoted_extra.join(" ")
        );
        c.arg(run_str);
        c
    };

    cmd.current_dir(ai_dir);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

pub struct AiGenerator {
    state: Arc<RwLock<AiJobState>>,
    per_video_states: Arc<RwLock<HashMap<PathBuf, AiJobState>>>,
    queue: Arc<Mutex<VecDeque<QueuedAiJob>>>,
    job_counter: Arc<AtomicU64>,
    active_pgid: Arc<Mutex<Option<i32>>>,
}

impl AiGenerator {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(AiJobState::Idle)),
            per_video_states: Arc::new(RwLock::new(HashMap::new())),
            queue: Arc::new(Mutex::new(VecDeque::new())),
            job_counter: Arc::new(AtomicU64::new(0)),
            active_pgid: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn get_state(&self) -> AiJobState {
        self.state.read().clone()
    }

    pub fn get_state_for(&self, video_path: &Path) -> AiJobState {
        if let Some(st) = self.per_video_states.read().get(video_path) {
            return st.clone();
        }
        let global = self.state.read();
        match &*global {
            AiJobState::Running { video_path: p, .. }
            | AiJobState::Success { video_path: p, .. }
            | AiJobState::Error { video_path: p, .. }
            | AiJobState::Queued { video_path: p, .. }
                if p == video_path =>
            {
                global.clone()
            }
            _ => AiJobState::Idle,
        }
    }

    #[allow(dead_code)]
    pub fn queue_len(&self) -> usize {
        self.queue.lock().len()
    }

    pub fn is_running(&self) -> bool {
        matches!(*self.state.read(), AiJobState::Running { .. })
    }

    pub fn get_running_video(&self) -> Option<PathBuf> {
        match &*self.state.read() {
            AiJobState::Running { video_path, .. } => Some(video_path.clone()),
            _ => None,
        }
    }

    pub fn is_running_for(&self, video_path: &Path) -> bool {
        self.get_running_video().as_deref() == Some(video_path)
    }

    pub fn is_busy_or_queued_for(&self, video_path: &Path) -> bool {
        if self.is_running_for(video_path) {
            return true;
        }
        self.queue
            .lock()
            .iter()
            .any(|j| j.params.video_path == video_path)
    }

    #[allow(dead_code)]
    pub fn reset_state_for(&self, video_path: &Path) {
        self.per_video_states.write().remove(video_path);
        let mut st = self.state.write();
        match &*st {
            AiJobState::Success { video_path: p, .. } | AiJobState::Error { video_path: p, .. }
                if p == video_path =>
            {
                *st = AiJobState::Idle;
            }
            _ => {}
        }
    }

    #[allow(dead_code)]
    pub fn clear_queue(&self) {
        let mut q = self.queue.lock();
        let mut pvs = self.per_video_states.write();
        for job in q.drain(..) {
            if matches!(pvs.get(&job.params.video_path), Some(AiJobState::Queued { .. })) {
                pvs.remove(&job.params.video_path);
            }
        }
    }

    fn insert_video_state(
        per_video_states: &Arc<RwLock<HashMap<PathBuf, AiJobState>>>,
        video_path: PathBuf,
        st: AiJobState,
    ) {
        let mut pvs = per_video_states.write();
        if pvs.len() >= MAX_VIDEO_STATES && !pvs.contains_key(&video_path) {
            let stale_keys: Vec<PathBuf> = pvs
                .iter()
                .filter_map(|(k, v)| match v {
                    AiJobState::Success { .. } | AiJobState::Error { .. } | AiJobState::Idle => {
                        Some(k.clone())
                    }
                    AiJobState::Running { .. } | AiJobState::Queued { .. } => None,
                })
                .take((pvs.len() + 1).saturating_sub(MAX_VIDEO_STATES))
                .collect();
            for k in stale_keys {
                pvs.remove(&k);
            }
        }
        pvs.insert(video_path, st);
    }

    /// Cancels either the active job (if running `video_path`) or removes it from the queue
    /// without disturbing an unrelated running job.
    pub fn cancel_job_for(&self, video_path: &Path) -> bool {
        if self.is_running_for(video_path) {
            self.cancel_current();
            return true;
        }
        let removed = {
            let mut q = self.queue.lock();
            let before = q.len();
            q.retain(|j| j.params.video_path != video_path);
            q.len() < before
        };
        if removed {
            let mut pvs = self.per_video_states.write();
            if matches!(pvs.get(video_path), Some(AiJobState::Queued { .. })) {
                pvs.remove(video_path);
            }
        }
        removed
    }

    /// Cancels the active AI generation job (and leaves queued items only if not cleared).
    pub fn cancel_current(&self) {
        self.job_counter.fetch_add(1, Ordering::SeqCst);
        let cancelled_vid = self.get_running_video();
        if let Some(pgid) = self.active_pgid.lock().take() {
            #[cfg(unix)]
            unsafe {
                // Negative pgid kills the entire nix-shell/python3/ffmpeg process group
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        *self.state.write() = AiJobState::Idle;
        if let Some(v) = cancelled_vid {
            self.per_video_states.write().remove(&v);
        }
        // Advance queue if any remaining jobs are waiting
        Self::try_start_next(
            self.state.clone(),
            self.per_video_states.clone(),
            self.queue.clone(),
            self.job_counter.clone(),
            self.active_pgid.clone(),
        );
    }

    /// Enqueues a video for AI script generation without killing an active background job.
    /// Returns `Ok(true)` if started/queued, `Ok(false)` if already active or queued.
    pub fn enqueue_generation<F>(
        &self,
        params: AiJobParams,
        ai_dir: PathBuf,
        prioritize: bool,
        on_complete: F,
    ) -> Result<bool, String>
    where
        F: Fn(Result<AiJobResult, (PathBuf, String)>) + Send + Sync + 'static,
    {
        let infer_py = ai_dir.join("infer.py");
        if !infer_py.exists() {
            return Err(format!(
                "AI generator script infer.py not found at {}",
                infer_py.display()
            ));
        }

        if self.is_busy_or_queued_for(&params.video_path) {
            return Ok(false);
        }

        let job = QueuedAiJob {
            params,
            ai_dir,
            on_complete: Arc::new(on_complete),
        };
        {
            self.per_video_states.write().insert(
                job.params.video_path.clone(),
                AiJobState::Queued {
                    video_path: job.params.video_path.clone(),
                    output_path: job.params.output_path.clone(),
                },
            );
            let mut q = self.queue.lock();
            if prioritize {
                q.push_front(job);
            } else {
                q.push_back(job);
            }
        }

        if !self.is_running() {
            Self::try_start_next(
                self.state.clone(),
                self.per_video_states.clone(),
                self.queue.clone(),
                self.job_counter.clone(),
                self.active_pgid.clone(),
            );
        }
        Ok(true)
    }

    /// Enqueues multiple AI generation jobs (FIFO), skipping items already active/queued.
    pub fn enqueue_batch<F>(
        &self,
        jobs: Vec<AiJobParams>,
        ai_dir: PathBuf,
        on_complete: F,
    ) -> Result<usize, String>
    where
        F: Fn(Result<AiJobResult, (PathBuf, String)>) + Send + Sync + 'static,
    {
        let infer_py = ai_dir.join("infer.py");
        if !infer_py.exists() {
            return Err(format!(
                "AI generator script infer.py not found at {}",
                infer_py.display()
            ));
        }
        let cb: AiCompletionCallback = Arc::new(on_complete);
        let mut added = 0usize;
        {
            let mut q = self.queue.lock();
            let mut pvs = self.per_video_states.write();
            for params in jobs {
                let is_active = self.is_running_for(&params.video_path)
                    || q.iter().any(|j| j.params.video_path == params.video_path);
                if is_active {
                    continue;
                }
                pvs.insert(
                    params.video_path.clone(),
                    AiJobState::Queued {
                        video_path: params.video_path.clone(),
                        output_path: params.output_path.clone(),
                    },
                );
                q.push_back(QueuedAiJob {
                    params,
                    ai_dir: ai_dir.clone(),
                    on_complete: cb.clone(),
                });
                added += 1;
            }
        }
        if added > 0 && !self.is_running() {
            Self::try_start_next(
                self.state.clone(),
                self.per_video_states.clone(),
                self.queue.clone(),
                self.job_counter.clone(),
                self.active_pgid.clone(),
            );
        }
        Ok(added)
    }

    fn try_start_next(
        state: Arc<RwLock<AiJobState>>,
        per_video_states: Arc<RwLock<HashMap<PathBuf, AiJobState>>>,
        queue: Arc<Mutex<VecDeque<QueuedAiJob>>>,
        job_counter: Arc<AtomicU64>,
        active_pgid: Arc<Mutex<Option<i32>>>,
    ) {
        if matches!(*state.read(), AiJobState::Running { .. }) {
            return;
        }
        let next_job = queue.lock().pop_front();
        if let Some(job) = next_job {
            Self::spawn_job(
                job,
                state,
                per_video_states,
                queue,
                job_counter,
                active_pgid,
            );
        }
    }

    fn spawn_job(
        job: QueuedAiJob,
        state_clone: Arc<RwLock<AiJobState>>,
        per_video_states: Arc<RwLock<HashMap<PathBuf, AiJobState>>>,
        queue_clone: Arc<Mutex<VecDeque<QueuedAiJob>>>,
        job_counter_clone: Arc<AtomicU64>,
        active_pgid_clone: Arc<Mutex<Option<i32>>>,
    ) {
        let my_job_id = job_counter_clone.fetch_add(1, Ordering::SeqCst) + 1;
        let params = job.params;
        let ai_dir = job.ai_dir;
        let on_complete = job.on_complete;
        let video_path = params.video_path.clone();
        let output_path = params.output_path.clone();
        let tmp_output_path = PathBuf::from(format!("{}.tmp", output_path.to_string_lossy()));

        if let Some(parent) = output_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let running_state = AiJobState::Running {
            video_path: video_path.clone(),
            output_path: output_path.clone(),
            started_at: Instant::now(),
            status_msg: "Extracting audio track & tracking beat onsets...".to_string(),
        };
        *state_clone.write() = running_state.clone();
        Self::insert_video_state(&per_video_states, video_path.clone(), running_state);

        std::thread::spawn(move || {
            let start = Instant::now();
            let mut cmd = build_infer_command(&params, &ai_dir, &tmp_output_path);
            debug_log(
                LogSubsystem::General,
                LogLevel::Info,
                format!("AI job started for {}", video_path.display()),
            );

            let spawn_res = cmd.spawn();
            let exec_res = match spawn_res {
                Ok(mut child) => {
                    let pid = child.id() as i32;
                    if job_counter_clone.load(Ordering::SeqCst) != my_job_id {
                        #[cfg(unix)]
                        unsafe {
                            libc::kill(-pid, libc::SIGKILL);
                        }
                        let _ = std::fs::remove_file(&tmp_output_path);
                        return;
                    }
                    *active_pgid_clone.lock() = Some(pid);

                    let stdout_pipe = child.stdout.take();
                    let stderr_pipe = child.stderr.take();

                    let stderr_thread = std::thread::spawn(move || {
                        let mut err_lines = Vec::new();
                        if let Some(pipe) = stderr_pipe {
                            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                                if err_lines.len() < 40 {
                                    err_lines.push(line);
                                }
                            }
                        }
                        err_lines.join("\n")
                    });

                    let mut stdout_lines = Vec::new();
                    if let Some(pipe) = stdout_pipe {
                        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                            let trimmed = line.trim().to_string();
                            if !trimmed.is_empty()
                                && job_counter_clone.load(Ordering::SeqCst) == my_job_id
                            {
                                let summary = if trimmed.len() > 110 {
                                    let mut end = 107;
                                    while !trimmed.is_char_boundary(end) {
                                        end = end.saturating_sub(1);
                                    }
                                    format!("{}...", &trimmed[..end])
                                } else {
                                    trimmed.clone()
                                };
                                let updated = AiJobState::Running {
                                    video_path: video_path.clone(),
                                    output_path: output_path.clone(),
                                    started_at: start,
                                    status_msg: summary,
                                };
                                *state_clone.write() = updated.clone();
                                Self::insert_video_state(
                                    &per_video_states,
                                    video_path.clone(),
                                    updated,
                                );
                            }
                            stdout_lines.push(line);
                        }
                    }

                    let wait_res = child.wait();
                    let stderr = stderr_thread.join().unwrap_or_default();
                    if job_counter_clone.load(Ordering::SeqCst) == my_job_id {
                        *active_pgid_clone.lock() = None;
                    }
                    wait_res.map(|status| (status, stdout_lines.join("\n"), stderr))
                }
                Err(e) => Err(e),
            };

            if job_counter_clone.load(Ordering::SeqCst) != my_job_id {
                let _ = std::fs::remove_file(&tmp_output_path);
                return;
            }

            match exec_res {
                Ok((status, stdout, stderr)) => {
                    if !status.success() {
                        let _ = std::fs::remove_file(&tmp_output_path);
                        let err_text = if !stderr.is_empty() {
                            stderr.lines().take(5).collect::<Vec<_>>().join("\n")
                        } else {
                            stdout.lines().take(5).collect::<Vec<_>>().join("\n")
                        };
                        let err_msg = format!("Process returned error code {}: {}", status, err_text);
                        debug_log(LogSubsystem::General, LogLevel::Error, err_msg.clone());
                        let err_state = AiJobState::Error {
                            video_path: video_path.clone(),
                            message: err_msg.clone(),
                        };
                        *state_clone.write() = err_state.clone();
                        Self::insert_video_state(&per_video_states, video_path.clone(), err_state);
                        on_complete(Err((video_path, err_msg)));
                    } else if let Err(rename_err) = std::fs::rename(&tmp_output_path, &output_path) {
                        let _ = std::fs::remove_file(&tmp_output_path);
                        let err_msg = format!("Failed to finalize output funscript: {}", rename_err);
                        debug_log(LogSubsystem::General, LogLevel::Error, err_msg.clone());
                        let err_state = AiJobState::Error {
                            video_path: video_path.clone(),
                            message: err_msg.clone(),
                        };
                        *state_clone.write() = err_state.clone();
                        Self::insert_video_state(&per_video_states, video_path.clone(), err_state);
                        on_complete(Err((video_path, err_msg)));
                    } else {
                        let mut bpm = 0.0f32;
                        let mut keyframes = 0usize;

                        for line in stdout.lines() {
                            if line.contains("Detected Tempo:") {
                                if let Some(bpm_str) = line.split("Detected Tempo:").nth(1) {
                                    if let Some(num) = bpm_str.split_whitespace().next() {
                                        bpm = num.parse().unwrap_or(0.0);
                                    }
                                }
                            }
                            if line.contains("Total Keyframes:") {
                                if let Some(kf_str) = line.split("Total Keyframes:").nth(1) {
                                    if let Some(num) = kf_str.split_whitespace().next() {
                                        keyframes = num.parse().unwrap_or(0);
                                    }
                                }
                            }
                        }

                        let elapsed = start.elapsed().as_secs_f32();
                        debug_log(
                            LogSubsystem::General,
                            LogLevel::Info,
                            format!(
                                "AI script ready: {} ({:.1}s, {} keyframes, {:.1} BPM)",
                                output_path.display(),
                                elapsed,
                                keyframes,
                                bpm
                            ),
                        );

                        let res = AiJobResult {
                            video_path: video_path.clone(),
                            output_path: output_path.clone(),
                            bpm,
                            keyframes,
                            elapsed_secs: elapsed,
                        };

                        let ok_state = AiJobState::Success {
                            video_path: video_path.clone(),
                            output_path,
                            bpm,
                            keyframes,
                            elapsed_secs: elapsed,
                        };
                        *state_clone.write() = ok_state.clone();
                        Self::insert_video_state(&per_video_states, video_path, ok_state);
                        on_complete(Ok(res));
                    }
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp_output_path);
                    let err_msg = format!("Failed to spawn process: {}", err);
                    debug_log(LogSubsystem::General, LogLevel::Error, err_msg.clone());
                    let err_state = AiJobState::Error {
                        video_path: video_path.clone(),
                        message: err_msg.clone(),
                    };
                    *state_clone.write() = err_state.clone();
                    Self::insert_video_state(&per_video_states, video_path.clone(), err_state);
                    on_complete(Err((video_path, err_msg)));
                }
            }

            Self::try_start_next(
                state_clone,
                per_video_states,
                queue_clone,
                job_counter_clone,
                active_pgid_clone,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ai_style_presets() {
        let mut params = AiJobParams::default();
        AiStylePreset::Energetic.apply_to_params(&mut params);
        assert_eq!(params.preset, AiStylePreset::Energetic);
        assert_eq!(params.max_speed, 550.0);
        assert_eq!(params.min_interval_ms, 100);
        assert!(params.allow_bounce);

        AiStylePreset::Smooth.apply_to_params(&mut params);
        assert_eq!(params.preset, AiStylePreset::Smooth);
        assert_eq!(params.max_speed, 350.0);
        assert!(!params.allow_bounce);
    }

    #[test]
    fn test_output_path_generation() {
        let video = Path::new("/videos/dance_party.mp4");
        let central_dir = Path::new("/home/user/.local/share/funsync/scripts");
        let hash = canonical_video_hash(video);

        let params_ai = AiJobParams::new_for_video(video, central_dir, "ai");
        let expected_ai = central_dir.join(format!("dance_party_{}.ai.funscript", hash));
        assert_eq!(params_ai.output_path, expected_ai);

        let params_primary = AiJobParams::new_for_video(video, central_dir, "primary");
        let expected_primary = central_dir.join(format!("dance_party_{}.funscript", hash));
        assert_eq!(params_primary.output_path, expected_primary);

        let params_custom = AiJobParams::new_for_video(video, central_dir, "soft");
        let expected_custom = central_dir.join(format!("dance_party_{}.soft.funscript", hash));
        assert_eq!(params_custom.output_path, expected_custom);

        let video_alt = Path::new("/other/dance_party.mp4");
        let hash_alt = canonical_video_hash(video_alt);
        assert_ne!(hash, hash_alt);
    }

    #[test]
    fn test_build_infer_args_includes_advanced_flags() {
        let params = AiJobParams {
            infer_style: AiInferStyle::CockHero,
            kick_sensitivity: 1.75,
            kick_boost: 1.9,
            dsp_only: true,
            bpm_hint: Some(128.0),
            allow_bounce: false,
            window_sec: 20.0,
            latency_ms: 35.0,
            ..Default::default()
        };

        let args = build_infer_args(&params);
        assert!(args.windows(2).any(|w| w == ["--style", "cock_hero"]));
        assert!(args.windows(2).any(|w| w == ["--kick_sensitivity", "1.75"]));
        assert!(args.windows(2).any(|w| w == ["--kick_boost", "1.9"]));
        assert!(args.windows(2).any(|w| w == ["--bpm", "128.0"]));
        assert!(args.windows(2).any(|w| w == ["--window_sec", "20"]));
        assert!(args.windows(2).any(|w| w == ["--latency_ms", "35"]));
        assert!(args.contains(&"--dsp_only".to_string()));
        assert!(args.contains(&"--no_bounce".to_string()));
    }

    #[test]
    fn test_ai_generator_running_state_and_cancel() {
        let gen = AiGenerator::new();
        let vid_a = PathBuf::from("/videos/a.mp4");
        let vid_b = PathBuf::from("/videos/b.mp4");

        assert!(!gen.is_running());
        assert!(!gen.is_running_for(&vid_a));
        assert_eq!(gen.get_running_video(), None);

        *gen.state.write() = AiJobState::Running {
            video_path: vid_a.clone(),
            output_path: PathBuf::from("/scripts/a.ai.funscript"),
            started_at: Instant::now(),
            status_msg: "Running".to_string(),
        };

        assert!(gen.is_running());
        assert!(gen.is_running_for(&vid_a));
        assert!(!gen.is_running_for(&vid_b));
        assert_eq!(gen.get_running_video(), Some(vid_a));
        assert!(matches!(gen.get_state_for(&vid_b), AiJobState::Idle));

        gen.cancel_current();
        assert!(!gen.is_running());
        assert_eq!(gen.get_running_video(), None);
        assert!(matches!(gen.get_state(), AiJobState::Idle));
    }

    #[test]
    fn test_enqueue_generation_while_busy_queues_without_killing() {
        let gen = AiGenerator::new();
        let temp_dir = std::env::temp_dir().join(format!("funsync_ai_queue_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        std::fs::write(temp_dir.join("infer.py"), b"# stub").unwrap();

        let vid_a = PathBuf::from("/videos/a.mp4");
        let vid_b = PathBuf::from("/videos/b.mp4");
        *gen.state.write() = AiJobState::Running {
            video_path: vid_a.clone(),
            output_path: temp_dir.join("a.ai.funscript"),
            started_at: Instant::now(),
            status_msg: "Running".to_string(),
        };

        let params_b = AiJobParams::new_for_video(&vid_b, &temp_dir, "ai");
        let enqueued = gen.enqueue_generation(params_b, temp_dir.clone(), false, |_| {}).unwrap();
        assert!(enqueued);
        assert_eq!(gen.queue_len(), 1);
        assert!(gen.is_busy_or_queued_for(&vid_b));
        assert!(matches!(gen.get_state_for(&vid_b), AiJobState::Queued { .. }));

        // Duplicate enqueue for vid_b is deduplicated
        let params_b2 = AiJobParams::new_for_video(&vid_b, &temp_dir, "ai");
        assert!(!gen.enqueue_generation(params_b2, temp_dir.clone(), false, |_| {}).unwrap());
        assert_eq!(gen.queue_len(), 1);

        // cancel_job_for(&vid_b) unqueues vid_b without canceling running vid_a
        assert!(gen.cancel_job_for(&vid_b));
        assert_eq!(gen.queue_len(), 0);
        assert!(gen.is_running_for(&vid_a));

        gen.clear_queue();
        assert_eq!(gen.queue_len(), 0);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_ai_generation_execution_finishes_successfully() {
        let Some(sample_vid) = std::env::var_os("FUNSYNC_TEST_VIDEO").map(PathBuf::from) else {
            return;
        };
        if !sample_vid.exists() {
            return;
        }

        let Some(ai_dir) = std::env::var_os("FUNSYNC_TEST_AI_DIR").map(PathBuf::from) else {
            return;
        };
        if !ai_dir.join("infer.py").exists() {
            return;
        }

        let temp_dir = std::env::temp_dir().join("funsync_test_ai_run");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let params = AiJobParams::new_for_video(&sample_vid, &temp_dir, "ai");
        let gen = AiGenerator::new();

        let (tx, rx) = std::sync::mpsc::channel();
        let res = gen.enqueue_generation(params.clone(), ai_dir, true, move |result| {
            let _ = tx.send(result);
        });
        assert!(res.is_ok(), "enqueue_generation failed: {:?}", res);

        let completion = rx.recv_timeout(std::time::Duration::from_secs(20));
        assert!(completion.is_ok(), "Generation timed out without finishing!");

        let job_result = completion.unwrap().expect("Job returned error");
        assert_eq!(job_result.video_path, sample_vid);
        assert!(job_result.output_path.exists(), "Output funscript was not created!");
        assert!(job_result.keyframes > 0, "No keyframes generated!");
        assert!(job_result.bpm > 0.0, "Invalid BPM!");

        let content = std::fs::read_to_string(&job_result.output_path).unwrap();
        assert!(content.contains("\"actions\""), "Output does not contain funscript actions!");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
