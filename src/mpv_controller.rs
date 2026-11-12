use parking_lot::RwLock;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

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

pub struct MpvController {
    status: Arc<RwLock<MpvStatus>>,
    ipc_path: PathBuf,
    mpv_process: Arc<RwLock<Option<Child>>>,
    is_shutting_down: Arc<AtomicBool>,
    eof_reached: Arc<AtomicBool>,
    file_changed: Arc<RwLock<Option<PathBuf>>>,
    is_embedded: Arc<AtomicBool>,
}

impl MpvController {
    pub fn new() -> Arc<Self> {
        let pid = std::process::id();
        let ipc_path = std::env::temp_dir().join(format!("funsync-mpv-{}.sock", pid));

        let status = Arc::new(RwLock::new(MpvStatus {
            is_active: false,
            current_file: None,
            position_secs: 0.0,
            duration_secs: 0.0,
            paused: false,
            speed: 1.0,
            paused_for_cache: false,
        }));

        let eof_reached = Arc::new(AtomicBool::new(false));
        let file_changed = Arc::new(RwLock::new(None));
        let is_embedded = Arc::new(AtomicBool::new(false));

        let controller = Arc::new(Self {
            status: status.clone(),
            ipc_path: ipc_path.clone(),
            mpv_process: Arc::new(RwLock::new(None)),
            is_shutting_down: Arc::new(AtomicBool::new(false)),
            eof_reached: eof_reached.clone(),
            file_changed: file_changed.clone(),
            is_embedded: is_embedded.clone(),
        });

        // Background IPC poller & event reader thread
        let ipc_clone = ipc_path.clone();
        let status_clone = status.clone();
        let shutdown_clone = controller.is_shutting_down.clone();
        let eof_clone = eof_reached.clone();
        let file_changed_clone = file_changed.clone();
        let is_embedded_clone = is_embedded.clone();

        std::thread::spawn(move || {
            while !shutdown_clone.load(Ordering::Relaxed) {
                if is_embedded_clone.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                if ipc_clone.exists() {
                    if let Ok(stream) = UnixStream::connect(&ipc_clone) {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
                        let mut write_stream = stream.try_clone().unwrap();
                        let mut reader = BufReader::new(stream);

                        // 1. Setup property observation
                        let observe_cmds = [
                            json!({"command": ["observe_property", 1, "time-pos"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 2, "duration"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 3, "pause"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 4, "speed"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 5, "eof-reached"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 6, "path"]}).to_string() + "\n",
                            json!({"command": ["observe_property", 7, "paused-for-cache"]}).to_string() + "\n",
                        ];
                        for cmd in &observe_cmds {
                            let _ = write_stream.write_all(cmd.as_bytes());
                        }

                        {
                            let mut s = status_clone.write();
                            s.is_active = true;
                        }

                        let mut line = String::new();
                        let mut poll_timer = std::time::Instant::now();

                        while !shutdown_clone.load(Ordering::Relaxed) {
                            // Regularly poll time-pos and pause as fallback in case property observation drops
                            if poll_timer.elapsed() >= Duration::from_millis(40) {
                                poll_timer = std::time::Instant::now();
                                let req = json!({"command": ["get_property", "time-pos"], "request_id": 101}).to_string() + "\n";
                                let _ = write_stream.write_all(req.as_bytes());

                                let req_pause = json!({"command": ["get_property", "pause"], "request_id": 103}).to_string() + "\n";
                                let _ = write_stream.write_all(req_pause.as_bytes());

                                let req_dur = json!({"command": ["get_property", "duration"], "request_id": 102}).to_string() + "\n";
                                let _ = write_stream.write_all(req_dur.as_bytes());

                                let req_path = json!({"command": ["get_property", "path"], "request_id": 104}).to_string() + "\n";
                                let _ = write_stream.write_all(req_path.as_bytes());
                            }

                            // Read incoming lines
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(n) if n > 0 => {
                                    if let Ok(val) = serde_json::from_str::<Value>(&line) {
                                        let mut s = status_clone.write();
                                        s.is_active = true;

                                        // Handle events
                                        if let Some(event) = val.get("event").and_then(|e| e.as_str()) {
                                            if event == "end-file" {
                                                if let Some(reason) = val.get("reason").and_then(|r| r.as_str()) {
                                                    if reason == "eof" {
                                                        eof_clone.store(true, Ordering::Relaxed);
                                                    }
                                                }
                                            } else if event == "property-change" {
                                                if let Some(name) = val.get("name").and_then(|n| n.as_str()) {
                                                    if let Some(data) = val.get("data") {
                                                        match name {
                                                            "time-pos" => {
                                                                if let Some(pos) = data.as_f64() {
                                                                    s.position_secs = pos;
                                                                    if s.duration_secs > 5.0 && pos >= s.duration_secs - 0.25 {
                                                                        eof_clone.store(true, Ordering::Relaxed);
                                                                    }
                                                                }
                                                            }
                                                            "duration" => {
                                                                if let Some(dur) = data.as_f64() {
                                                                    s.duration_secs = dur;
                                                                }
                                                            }
                                                            "pause" => {
                                                                if let Some(p) = data.as_bool() {
                                                                    s.paused = p;
                                                                }
                                                            }
                                                            "paused-for-cache" => {
                                                                if let Some(p) = data.as_bool() {
                                                                    s.paused_for_cache = p;
                                                                }
                                                            }
                                                            "speed" => {
                                                                if let Some(spd) = data.as_f64() {
                                                                    s.speed = spd;
                                                                }
                                                            }
                                                            "eof-reached" => {
                                                                if let Some(eof) = data.as_bool() {
                                                                    if eof {
                                                                        eof_clone.store(true, Ordering::Relaxed);
                                                                    }
                                                                }
                                                            }
                                                            "path" => {
                                                                if let Some(path_str) = data.as_str() {
                                                                    if !path_str.is_empty() {
                                                                        let new_path = PathBuf::from(path_str);
                                                                        if s.current_file.as_ref() != Some(&new_path) {
                                                                            s.current_file = Some(new_path.clone());
                                                                            *file_changed_clone.write() = Some(new_path);
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // Handle direct request_id replies
                                        if let Some(req_id) = val.get("request_id").and_then(|r| r.as_u64()) {
                                            if let Some(data) = val.get("data") {
                                                match req_id {
                                                    101 => {
                                                        if let Some(pos) = data.as_f64() {
                                                            s.position_secs = pos;
                                                        }
                                                    }
                                                    102 => {
                                                        if let Some(dur) = data.as_f64() {
                                                            s.duration_secs = dur;
                                                        }
                                                    }
                                                    103 => {
                                                        if let Some(p) = data.as_bool() {
                                                            s.paused = p;
                                                        }
                                                    }
                                                    104 => {
                                                        if let Some(path_str) = data.as_str() {
                                                            if !path_str.is_empty() {
                                                                let new_path = PathBuf::from(path_str);
                                                                if s.current_file.as_ref() != Some(&new_path) {
                                                                    s.current_file = Some(new_path.clone());
                                                                    *file_changed_clone.write() = Some(new_path);
                                                                }
                                                            }
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(_) => {
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut || e.kind() == std::io::ErrorKind::WouldBlock => {
                                }
                                Err(_) => {
                                    break;
                                }
                            }
                        }
                    }
                }

                if !is_embedded_clone.load(Ordering::Relaxed) {
                    let mut s = status_clone.write();
                    s.is_active = false;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });

        controller
    }

    fn write_input_conf() -> PathBuf {
        let conf_path = std::env::temp_dir().join("funsync-mpv-input.conf");
        let content = "n playlist-next\np playlist-prev\nENTER playlist-next\n> playlist-next\n< playlist-prev\nMBTN_FORWARD playlist-next\nMBTN_BACK playlist-prev\n";
        let _ = std::fs::write(&conf_path, content);
        conf_path
    }

    fn write_playlist_file(items: &[PathBuf]) -> PathBuf {
        let pl_path = std::env::temp_dir().join("funsync-current-playlist.m3u");
        let mut content = String::new();
        for item in items {
            content.push_str(&item.to_string_lossy());
            content.push('\n');
        }
        let _ = std::fs::write(&pl_path, content);
        pl_path
    }

    pub fn play_playlist(&self, items: &[PathBuf], start_index: usize) -> anyhow::Result<()> {
        if items.is_empty() {
            return Ok(());
        }

        self.eof_reached.store(false, Ordering::Relaxed);
        *self.file_changed.write() = None;

        let pl_path = Self::write_playlist_file(items);
        let conf_path = Self::write_input_conf();
        let target_video = items.get(start_index).unwrap_or(&items[0]);

        // If MPV is already running, send loadlist & play index
        if self.ipc_path.exists() {
            if let Ok(mut stream) = UnixStream::connect(&self.ipc_path) {
                let cmd1 = json!({
                    "command": ["loadlist", pl_path.to_string_lossy().to_string(), "replace"]
                }).to_string() + "\n";
                let cmd2 = json!({
                    "command": ["playlist-play-index", start_index.to_string()]
                }).to_string() + "\n";

                let _ = stream.write_all(cmd1.as_bytes());
                let _ = stream.write_all(cmd2.as_bytes());

                let mut s = self.status.write();
                s.current_file = Some(target_video.clone());
                s.is_active = true;
                s.position_secs = 0.0;
                return Ok(());
            }
        }

        // Clean stale socket
        if self.ipc_path.exists() {
            let _ = std::fs::remove_file(&self.ipc_path);
        }

        // Launch MPV with full playlist and custom input configuration
        let child = Command::new("mpv")
            .arg(format!("--input-ipc-server={}", self.ipc_path.to_string_lossy()))
            .arg("--hwdec=auto-safe")
            .arg("--profile=high-quality")
            .arg("--video-output-levels=full")
            .arg("--deband=yes")
            .arg("--deband-iterations=4")
            .arg("--deband-threshold=48")
            .arg("--deband-range=16")
            .arg("--deband-grain=32")
            .arg("--dither-depth=auto")
            .arg("--keep-open=yes")
            .arg("--force-window=yes")
            .arg("--title=FunSync Video Player")
            .arg(format!("--input-conf={}", conf_path.to_string_lossy()))
            .arg(format!("--playlist={}", pl_path.to_string_lossy()))
            .arg(format!("--playlist-start={}", start_index))
            .spawn()?;

        *self.mpv_process.write() = Some(child);
        {
            let mut s = self.status.write();
            s.current_file = Some(target_video.clone());
            s.is_active = true;
            s.position_secs = 0.0;
        }

        Ok(())
    }

    #[allow(dead_code)]
    pub fn play_file(&self, path: &Path) -> anyhow::Result<()> {
        self.play_playlist(&[path.to_path_buf()], 0)
    }

    #[allow(dead_code)]
    pub fn playlist_next(&self) {
        self.send_command(&["playlist-next"]);
    }

    #[allow(dead_code)]
    pub fn playlist_prev(&self) {
        self.send_command(&["playlist-prev"]);
    }

    #[allow(dead_code)]
    pub fn toggle_pause(&self) {
        self.send_command(&["cycle", "pause"]);
    }

    #[allow(dead_code)]
    pub fn pause(&self) {
        self.send_command(&["set", "pause", "yes"]);
    }

    pub fn seek(&self, relative_secs: f64) {
        self.send_command(&["seek", &relative_secs.to_string(), "relative"]);
    }

    #[allow(dead_code)]
    pub fn seek_absolute(&self, abs_secs: f64) {
        self.send_command(&["seek", &abs_secs.to_string(), "absolute"]);
    }

    #[allow(dead_code)]
    pub fn set_speed(&self, speed: f64) {
        self.send_command(&["set", "speed", &speed.to_string()]);
    }

    pub fn set_volume(&self, volume: i64) {
        self.send_command(&["set", "volume", &volume.to_string()]);
    }

    pub fn get_status(&self) -> MpvStatus {
        self.status.read().clone()
    }

    #[allow(dead_code)]
    pub fn take_eof(&self) -> bool {
        self.eof_reached.swap(false, Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn take_file_changed(&self) -> Option<PathBuf> {
        self.file_changed.write().take()
    }

    pub fn update_from_embedded(
        &self,
        file: Option<PathBuf>,
        pos: f64,
        dur: f64,
        paused: bool,
        speed: f64,
        paused_for_cache: bool,
    ) {
        self.is_embedded.store(true, Ordering::Relaxed);
        let mut s = self.status.write();
        s.is_active = file.is_some();
        s.current_file = file;
        s.position_secs = pos;
        s.duration_secs = dur;
        s.paused = paused;
        s.speed = speed;
        s.paused_for_cache = paused_for_cache;
    }

    pub fn stop_external(&self) {
        if let Some(mut child) = self.mpv_process.write().take() {
            let _ = child.kill();
        }
        if self.ipc_path.exists() {
            let _ = std::fs::remove_file(&self.ipc_path);
        }
    }

    fn send_command(&self, args: &[&str]) {
        if self.ipc_path.exists() {
            if let Ok(mut stream) = UnixStream::connect(&self.ipc_path) {
                let cmd = json!({ "command": args }).to_string() + "\n";
                let _ = stream.write_all(cmd.as_bytes());
            }
        }
    }
}

impl Drop for MpvController {
    fn drop(&mut self) {
        self.is_shutting_down.store(true, Ordering::Relaxed);
        if let Some(mut child) = self.mpv_process.write().take() {
            let _ = child.kill();
        }
        if self.ipc_path.exists() {
            let _ = std::fs::remove_file(&self.ipc_path);
        }
    }
}
