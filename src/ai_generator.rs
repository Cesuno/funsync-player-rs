use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiStylePreset {
    Balanced,
    Energetic,
    Smooth,
    Custom,
}

impl Default for AiStylePreset {
    fn default() -> Self {
        Self::Balanced
    }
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
        }
    }
}

pub fn canonical_video_hash(video_path: &Path) -> String {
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
    pub elapsed_secs: f32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum AiJobState {
    Idle,
    Running {
        video_path: PathBuf,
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

impl Default for AiJobState {
    fn default() -> Self {
        Self::Idle
    }
}

pub struct AiGenerator {
    state: Arc<RwLock<AiJobState>>,
    job_counter: Arc<AtomicU64>,
    active_pgid: Arc<Mutex<Option<i32>>>,
}

impl AiGenerator {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(AiJobState::Idle)),
            job_counter: Arc::new(AtomicU64::new(0)),
            active_pgid: Arc::new(Mutex::new(None)),
        }
    }

    pub fn get_state(&self) -> AiJobState {
        self.state.read().clone()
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
        self.get_running_video()
            .as_deref()
            .map_or(false, |p| p == video_path)
    }

    pub fn reset_state(&self) {
        *self.state.write() = AiJobState::Idle;
    }

    /// Cancels any active AI generation job and terminates its subprocess group.
    pub fn cancel_current(&self) {
        self.job_counter.fetch_add(1, Ordering::SeqCst);
        if let Some(pgid) = self.active_pgid.lock().take() {
            #[cfg(unix)]
            unsafe {
                // Negative pgid kills the entire nix-shell/python3/ffmpeg process group
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        *self.state.write() = AiJobState::Idle;
    }

    pub fn start_generation<F>(
        &self,
        params: AiJobParams,
        ai_dir: PathBuf,
        replace_running: bool,
        on_complete: F,
    ) -> Result<(), String>
    where
        F: Fn(Result<AiJobResult, (PathBuf, String)>) + Send + Sync + 'static,
    {
        if self.is_running() {
            if replace_running {
                self.cancel_current();
            } else {
                return Err("An AI funscript generation job is already in progress.".to_string());
            }
        }

        let infer_py = ai_dir.join("infer.py");
        if !infer_py.exists() {
            return Err(format!(
                "AI generator script infer.py not found at {}",
                infer_py.display()
            ));
        }

        let shell_nix = ai_dir.join("shell.nix");
        let state_clone = self.state.clone();
        let job_counter_clone = self.job_counter.clone();
        let active_pgid_clone = self.active_pgid.clone();
        let my_job_id = self.job_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let video_path = params.video_path.clone();
        let output_path = params.output_path.clone();
        let tmp_output_path = PathBuf::from(format!("{}.tmp", output_path.to_string_lossy()));

        if let Some(parent) = output_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        *self.state.write() = AiJobState::Running {
            video_path: video_path.clone(),
            output_path: output_path.clone(),
            started_at: Instant::now(),
            status_msg: "Extracting audio track & tracking beat onsets...".to_string(),
        };

        std::thread::spawn(move || {
            let start = Instant::now();

            // Detect if direct python3 or python already has required libraries (avoids nix-shell overhead if available)
            let direct_python = ["python3", "python"]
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
                .copied();

            let mut cmd = if let Some(py_bin) = direct_python {
                let mut c = Command::new(py_bin);
                c.arg(&infer_py);
                c.arg("--input");
                c.arg(&video_path);
                c.arg("--output");
                c.arg(&tmp_output_path);
                c.arg("--silence_thresh");
                c.arg(params.silence_thresh.to_string());
                c.arg("--min_stroke");
                c.arg(params.min_stroke.to_string());
                c.arg("--curve_power");
                c.arg(params.curve_power.to_string());
                c.arg("--max_speed");
                c.arg(params.max_speed.to_string());
                c.arg("--min_interval");
                c.arg(params.min_interval_ms.to_string());
                if !params.allow_bounce {
                    c.arg("--no_bounce");
                }
                c
            } else {
                let mut c = Command::new("nix-shell");
                if shell_nix.exists() {
                    c.arg(&shell_nix);
                }
                c.arg("--run");

                // Pass file paths via environment variables to avoid shell quoting/escaping issues
                c.env("FS_INFER", &infer_py);
                c.env("FS_INPUT", &video_path);
                c.env("FS_OUTPUT", &tmp_output_path);

                let mut run_str = format!(
                    "python3 \"$FS_INFER\" --input \"$FS_INPUT\" --output \"$FS_OUTPUT\" --silence_thresh {} --min_stroke {} --curve_power {} --max_speed {} --min_interval {}",
                    params.silence_thresh,
                    params.min_stroke,
                    params.curve_power,
                    params.max_speed,
                    params.min_interval_ms,
                );

                if !params.allow_bounce {
                    run_str.push_str(" --no_bounce");
                }

                c.arg(&run_str);
                c
            };

            cmd.current_dir(&ai_dir);
            cmd.stdin(Stdio::null());
            cmd.stdout(Stdio::piped());
            cmd.stderr(Stdio::piped());

            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }

            println!("🚀 [AiGenerator] Executing: {:?}", cmd);

            let spawn_res = cmd.spawn();
            let output_res = match spawn_res {
                Ok(child) => {
                    let pid = child.id() as i32;
                    // If already cancelled before storing pid, kill immediately
                    if job_counter_clone.load(Ordering::SeqCst) != my_job_id {
                        #[cfg(unix)]
                        unsafe {
                            libc::kill(-pid, libc::SIGKILL);
                        }
                        let _ = std::fs::remove_file(&tmp_output_path);
                        return;
                    }
                    *active_pgid_clone.lock() = Some(pid);
                    let res = child.wait_with_output();
                    if job_counter_clone.load(Ordering::SeqCst) == my_job_id {
                        *active_pgid_clone.lock() = None;
                    }
                    res
                }
                Err(e) => Err(e),
            };

            // Abort silently if this job was cancelled/superseded
            if job_counter_clone.load(Ordering::SeqCst) != my_job_id {
                let _ = std::fs::remove_file(&tmp_output_path);
                return;
            }

            match output_res {
                Ok(output) => {
                    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

                    if !output.status.success() {
                        let _ = std::fs::remove_file(&tmp_output_path);
                        let err_text = if !stderr.is_empty() {
                            stderr.lines().take(5).collect::<Vec<_>>().join("\n")
                        } else {
                            stdout.lines().take(5).collect::<Vec<_>>().join("\n")
                        };
                        eprintln!("❌ [AiGenerator] Failed: {}", err_text);
                        let err_msg = format!("Process returned error code {}: {}", output.status, err_text);
                        *state_clone.write() = AiJobState::Error {
                            video_path: video_path.clone(),
                            message: err_msg.clone(),
                        };
                        on_complete(Err((video_path, err_msg)));
                    } else if let Err(rename_err) = std::fs::rename(&tmp_output_path, &output_path) {
                        let _ = std::fs::remove_file(&tmp_output_path);
                        let err_msg = format!("Failed to finalize output funscript: {}", rename_err);
                        *state_clone.write() = AiJobState::Error {
                            video_path: video_path.clone(),
                            message: err_msg.clone(),
                        };
                        on_complete(Err((video_path, err_msg)));
                    } else {
                        // Parse output metrics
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
                        println!(
                            "✅ [AiGenerator] Success! Generated {} in {:.1}s ({} keyframes, {:.1} BPM)",
                            output_path.display(),
                            elapsed,
                            keyframes,
                            bpm
                        );

                        let res = AiJobResult {
                            video_path: video_path.clone(),
                            output_path: output_path.clone(),
                            bpm,
                            keyframes,
                            elapsed_secs: elapsed,
                        };

                        *state_clone.write() = AiJobState::Success {
                            video_path,
                            output_path,
                            bpm,
                            keyframes,
                            elapsed_secs: elapsed,
                        };

                        on_complete(Ok(res));
                    }
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp_output_path);
                    eprintln!("❌ [AiGenerator] Failed to spawn nix-shell: {}", err);
                    let err_msg = format!("Failed to spawn nix-shell process: {}", err);
                    *state_clone.write() = AiJobState::Error {
                        video_path: video_path.clone(),
                        message: err_msg.clone(),
                    };
                    on_complete(Err((video_path, err_msg)));
                }
            }
        });

        Ok(())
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

        // Test that different paths with same filename produce distinct hashes
        let video_alt = Path::new("/other/dance_party.mp4");
        let hash_alt = canonical_video_hash(video_alt);
        assert_ne!(hash, hash_alt);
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

        gen.cancel_current();
        assert!(!gen.is_running());
        assert_eq!(gen.get_running_video(), None);
        assert!(matches!(gen.get_state(), AiJobState::Idle));
    }

    #[test]
    fn test_ai_generation_execution_finishes_successfully() {
        let sample_vid = PathBuf::from("/home/user/tmp/badboy.mp4");
        if !sample_vid.exists() {
            return;
        }

        let ai_dir = PathBuf::from("/tmp/audio-funscript-ai");
        if !ai_dir.join("infer.py").exists() {
            return;
        }

        let temp_dir = std::env::temp_dir().join("funsync_test_ai_run");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let params = AiJobParams::new_for_video(&sample_vid, &temp_dir, "ai");
        let gen = AiGenerator::new();

        let (tx, rx) = std::sync::mpsc::channel();
        let res = gen.start_generation(params.clone(), ai_dir, true, move |result| {
            let _ = tx.send(result);
        });
        assert!(res.is_ok(), "start_generation failed: {:?}", res);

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
