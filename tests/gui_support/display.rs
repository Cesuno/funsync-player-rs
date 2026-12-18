use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub struct HeadlessDisplayGuard {
    xvfb: Option<Child>,
    openbox: Option<Child>,
    pub display_env: Option<String>,
    pub has_xdotool: bool,
}

impl HeadlessDisplayGuard {
    pub fn start() -> Self {
        let use_active = std::env::var_os("FUNSYNC_TEST_USE_ACTIVE_DISPLAY").is_some();
        let has_xvfb = tool_exists("Xvfb");
        let has_openbox = tool_exists("openbox");
        let has_xdotool = tool_exists("xdotool");

        if use_active || !has_xvfb || !has_openbox {
            return Self {
                xvfb: None,
                openbox: None,
                display_env: std::env::var("DISPLAY").ok(),
                has_xdotool,
            };
        }

        let display_num = find_free_display().expect("find free X display number");
        let display_str = format!(":{display_num}");

        let xvfb = Command::new("Xvfb")
            .args([
                &display_str,
                "-screen",
                "0",
                "1440x900x24",
                "+extension",
                "GLX",
                "-nolisten",
                "tcp",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Xvfb");

        let socket_path = format!("/tmp/.X11-unix/X{display_num}");
        let start = Instant::now();
        while !Path::new(&socket_path).exists() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "Timed out waiting for Xvfb socket {socket_path}"
            );
            thread::sleep(Duration::from_millis(25));
        }

        // Direct GTK4/GDK to our isolated Xvfb display with Mesa llvmpipe GLX
        std::env::set_var("DISPLAY", &display_str);
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::set_var("GDK_BACKEND", "x11");
        std::env::set_var("GSK_RENDERER", "gl");
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");

        let openbox = Command::new("openbox")
            .env("DISPLAY", &display_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn openbox");

        // Give openbox a moment to claim EWMH root properties
        thread::sleep(Duration::from_millis(250));

        Self {
            xvfb: Some(xvfb),
            openbox: Some(openbox),
            display_env: Some(display_str),
            has_xdotool,
        }
    }

    pub fn is_headless_x11(&self) -> bool {
        self.xvfb.is_some()
    }

    pub fn find_window_id(&self, title_substr: &str) -> Option<String> {
        if !self.has_xdotool {
            return None;
        }
        let out = self
            .xdotool_cmd()
            .args(["search", "--onlyvisible", "--name", title_substr])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let txt = String::from_utf8_lossy(&out.stdout);
        txt.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(ToOwned::to_owned)
    }

    pub fn focus_window(&self, wid: &str) {
        if !self.has_xdotool {
            return;
        }
        let _ = self
            .xdotool_cmd()
            .args(["windowactivate", "--sync", wid])
            .status();
        let _ = self
            .xdotool_cmd()
            .args(["windowfocus", "--sync", wid])
            .status();
    }

    pub fn move_pointer(&self, wid: &str, x: i32, y: i32) {
        assert!(self.has_xdotool, "xdotool required for pointer simulation");
        let status = self
            .xdotool_cmd()
            .args([
                "mousemove",
                "--sync",
                "--window",
                wid,
                &x.to_string(),
                &y.to_string(),
            ])
            .status()
            .expect("run xdotool mousemove");
        assert!(status.success(), "xdotool mousemove failed");
    }

    pub fn click_at(&self, wid: &str, x: i32, y: i32, button: u8) {
        self.move_pointer(wid, x, y);
        let status = self
            .xdotool_cmd()
            .args(["click", &button.to_string()])
            .status()
            .expect("run xdotool click");
        assert!(status.success(), "xdotool click failed");
    }

    pub fn double_click_at(&self, wid: &str, x: i32, y: i32) {
        self.move_pointer(wid, x, y);
        let status = self
            .xdotool_cmd()
            .args(["click", "--repeat", "2", "--delay", "45", "1"])
            .status()
            .expect("run xdotool double click");
        assert!(status.success(), "xdotool double click failed");
    }

    pub fn drag_between(&self, wid: &str, x1: i32, y1: i32, x2: i32, y2: i32) {
        self.move_pointer(wid, x1, y1);
        let st_down = self
            .xdotool_cmd()
            .args(["mousedown", "1"])
            .status()
            .expect("run xdotool mousedown");
        assert!(st_down.success(), "xdotool mousedown failed");

        let steps = 8;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let xi = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
            let yi = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
            self.move_pointer(wid, xi, yi);
            thread::sleep(Duration::from_millis(12));
        }

        let st_up = self
            .xdotool_cmd()
            .args(["mouseup", "1"])
            .status()
            .expect("run xdotool mouseup");
        assert!(st_up.success(), "xdotool mouseup failed");
    }

    pub fn scroll_at(&self, wid: &str, x: i32, y: i32, button: u8, repeat: u32) {
        self.move_pointer(wid, x, y);
        let status = self
            .xdotool_cmd()
            .args([
                "click",
                "--repeat",
                &repeat.to_string(),
                "--delay",
                "20",
                &button.to_string(),
            ])
            .status()
            .expect("run xdotool scroll");
        assert!(status.success(), "xdotool scroll failed");
    }

    pub fn send_key(&self, _wid: &str, keysym: &str) {
        assert!(self.has_xdotool, "xdotool required for key simulation");
        let status = self
            .xdotool_cmd()
            .args(["key", "--clearmodifiers", keysym])
            .status()
            .expect("run xdotool key");
        assert!(status.success(), "xdotool key {keysym} failed");
    }

    pub fn key_down(&self, _wid: &str, keysym: &str) {
        assert!(self.has_xdotool, "xdotool required for key simulation");
        let status = self
            .xdotool_cmd()
            .args(["keydown", "--clearmodifiers", keysym])
            .status()
            .expect("run xdotool keydown");
        assert!(status.success(), "xdotool keydown {keysym} failed");
    }

    pub fn key_up(&self, _wid: &str, keysym: &str) {
        assert!(self.has_xdotool, "xdotool required for key simulation");
        let status = self
            .xdotool_cmd()
            .args(["keyup", "--clearmodifiers", keysym])
            .status()
            .expect("run xdotool keyup");
        assert!(status.success(), "xdotool keyup {keysym} failed");
    }

    fn xdotool_cmd(&self) -> Command {
        let mut cmd = Command::new("xdotool");
        if let Some(ref disp) = self.display_env {
            cmd.env("DISPLAY", disp);
        }
        cmd
    }
}

impl Drop for HeadlessDisplayGuard {
    fn drop(&mut self) {
        if let Some(mut ob) = self.openbox.take() {
            let _ = ob.kill();
            let _ = ob.wait();
        }
        if let Some(mut x) = self.xvfb.take() {
            let _ = x.kill();
            let _ = x.wait();
        }
    }
}

fn tool_exists(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn find_free_display() -> Option<u32> {
    (90..=140).find(|n| {
        !Path::new(&format!("/tmp/.X{n}-lock")).exists()
            && !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
    })
}
