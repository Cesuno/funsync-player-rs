use crate::config::MpvQualityPreset;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use anyhow::{Context, Result};
use glow::HasContext;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::Mpv;

/// Resolves OpenGL function pointers on Linux (EGL, GLX, dlsym) and Windows.
pub fn gl_get_proc_address(_ctx: &(), name: &str) -> *mut c_void {
    use std::ffi::CString;
    let c_name = match CString::new(name) {
        Ok(c) => c,
        Err(_) => return std::ptr::null_mut(),
    };

    #[cfg(target_os = "linux")]
    {
        // 1. Try EGL (Wayland / modern Linux)
        type EglGetProcAddressFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *mut c_void;
        static EGL_GPA: std::sync::OnceLock<Option<EglGetProcAddressFn>> = std::sync::OnceLock::new();
        let egl_fn = EGL_GPA.get_or_init(|| unsafe {
            let lib = libc::dlopen(c"libEGL.so.1".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if !lib.is_null() {
                let sym = libc::dlsym(lib, c"eglGetProcAddress".as_ptr());
                if !sym.is_null() {
                    return Some(std::mem::transmute(sym));
                }
            }
            None
        });
        if let Some(egl_gpa) = egl_fn {
            let ptr = unsafe { egl_gpa(c_name.as_ptr()) };
            if !ptr.is_null() {
                return ptr;
            }
        }

        // 2. Try GLX (X11 / legacy desktop)
        type GlxGetProcAddressFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *mut c_void;
        static GLX_GPA: std::sync::OnceLock<Option<GlxGetProcAddressFn>> = std::sync::OnceLock::new();
        let glx_fn = GLX_GPA.get_or_init(|| unsafe {
            let lib = libc::dlopen(c"libGL.so.1".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if !lib.is_null() {
                let sym = libc::dlsym(lib, c"glXGetProcAddressARB".as_ptr());
                if !sym.is_null() {
                    return Some(std::mem::transmute(sym));
                }
            }
            None
        });
        if let Some(glx_gpa) = glx_fn {
            let ptr = unsafe { glx_gpa(c_name.as_ptr()) };
            if !ptr.is_null() {
                return ptr;
            }
        }
    }

    // Fallback: search open shared libraries via dlsym RTLD_DEFAULT
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, c_name.as_ptr()) }
}

/// OpenGL Framebuffer Object with backing color texture
pub struct GlFramebuffer {
    pub fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub width: u32,
    pub height: u32,
}

impl GlFramebuffer {
    pub fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        unsafe {
            let texture = gl.create_texture().map_err(|e| anyhow::anyhow!("{e}"))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::SRGB8_ALPHA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                None,
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );

            let fbo = gl.create_framebuffer().map_err(|e| anyhow::anyhow!("{e}"))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );

            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                anyhow::bail!("OpenGL Framebuffer is incomplete: status 0x{status:x}");
            }

            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);

            Ok(Self {
                fbo,
                texture,
                width,
                height,
            })
        }
    }

    pub fn resize(&mut self, gl: &glow::Context, new_width: u32, new_height: u32) -> Result<()> {
        if self.width == new_width && self.height == new_height {
            return Ok(());
        }
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::SRGB8_ALPHA8 as i32,
                new_width as i32,
                new_height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                None,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            self.width = new_width;
            self.height = new_height;
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

/// Embedded player powered by libmpv and rendered via OpenGL FBO texture
pub struct EmbeddedPlayer {
    mpv: Box<Mpv>,
    render_context: RenderContext<'static>,
    pub framebuffer: GlFramebuffer,
    pub egui_texture_id: Option<egui::TextureId>,
    current_path: Option<PathBuf>,
    last_known_pos: std::cell::Cell<f64>,
    last_known_paused: std::cell::Cell<bool>,
    last_known_duration: std::cell::Cell<f64>,
    cached_tracks: std::cell::RefCell<Option<(Vec<MediaTrack>, Instant)>>,
    track_cache_dirty: std::cell::Cell<bool>,
}

impl EmbeddedPlayer {
    pub fn configure_mpv_quality(mpv: &Mpv, preset: MpvQualityPreset) {
        match preset {
            MpvQualityPreset::Performance => {
                let _ = mpv.set_property("profile", "fast");
                let _ = mpv.set_property("scale", "bilinear");
                let _ = mpv.set_property("cscale", "bilinear");
                let _ = mpv.set_property("dscale", "bilinear");
                let _ = mpv.set_property("deband", "no");
                let _ = mpv.set_property("sigmoid-upscaling", "no");
                let _ = mpv.set_property("linear-downscaling", "no");
                let _ = mpv.set_property("correct-downscaling", "no");
                let _ = mpv.set_property("hdr-compute-peak", "no");
            }
            MpvQualityPreset::Balanced => {
                let _ = mpv.set_property("profile", "default");
                let _ = mpv.set_property("scale", "spline36");
                let _ = mpv.set_property("cscale", "bilinear");
                let _ = mpv.set_property("dscale", "mitchell");
                let _ = mpv.set_property("deband", "yes");
                let _ = mpv.set_property("deband-iterations", 2);
                let _ = mpv.set_property("sigmoid-upscaling", "no");
                let _ = mpv.set_property("linear-downscaling", "yes");
                let _ = mpv.set_property("correct-downscaling", "yes");
                let _ = mpv.set_property("hdr-compute-peak", "no");
            }
            MpvQualityPreset::HighQuality => {
                let _ = mpv.set_property("profile", "high-quality");
                let _ = mpv.set_property("scale", "ewa_lanczossharp");
                let _ = mpv.set_property("cscale", "ewa_lanczossharp");
                let _ = mpv.set_property("dscale", "mitchell");
                let _ = mpv.set_property("deband", "yes");
                let _ = mpv.set_property("deband-iterations", 4);
                let _ = mpv.set_property("deband-threshold", 48);
                let _ = mpv.set_property("deband-range", 16);
                let _ = mpv.set_property("deband-grain", 32);
                let _ = mpv.set_property("sigmoid-upscaling", "yes");
                let _ = mpv.set_property("linear-downscaling", "yes");
                let _ = mpv.set_property("correct-downscaling", "yes");
                let _ = mpv.set_property("hdr-compute-peak", "yes");
            }
        }
    }

    pub fn apply_quality_preset(&self, preset: MpvQualityPreset) {
        Self::configure_mpv_quality(&self.mpv, preset);
    }

    pub fn new(gl: &glow::Context, initial_width: u32, initial_height: u32) -> Result<Self> {
        let width = initial_width.max(128);
        let height = initial_height.max(128);

        // 1. Initialize MPV instance with hardware acceleration options
        let mpv = Box::new(Mpv::new().context("Failed to initialize libmpv")?);

        let _ = mpv.set_property("vo", "libmpv");
        let _ = mpv.set_property("hwdec", "auto-safe");
        let _ = mpv.set_property("video-output-levels", "full");
        let _ = mpv.set_property("target-trc", "srgb");
        let _ = mpv.set_property("dither-depth", 8);
        let _ = mpv.set_property("dither", "fruit");
        let _ = mpv.set_property("tone-mapping", "bt.2390");
        Self::configure_mpv_quality(&mpv, MpvQualityPreset::Balanced);
        let _ = mpv.set_property("keep-open", "yes");
        let _ = mpv.set_property("terminal", "no");
        let _ = mpv.set_property("msg-level", "all=warn,ffmpeg=error");
        let _ = mpv.set_property("osc", "no");
        let _ = mpv.set_property("osd-level", 0);
        let _ = mpv.set_property("video-timing-offset", 0.0);

        // 2. Setup OpenGL Render Context
        let init_params = OpenGLInitParams {
            get_proc_address: gl_get_proc_address,
            ctx: (),
        };

        let render_params = [
            RenderParam::ApiType(RenderParamApiType::OpenGl),
            RenderParam::InitParams(init_params),
        ];

        let render_context = mpv
            .create_render_context(render_params)
            .context("Failed to create libmpv OpenGL render context")?;

        // Transmute lifetime: Mpv is pinned in Box and dropped after RenderContext
        let render_context: RenderContext<'static> = unsafe { std::mem::transmute(render_context) };

        // 3. Create OpenGL Framebuffer
        let framebuffer = GlFramebuffer::new(gl, width, height)?;

        Ok(Self {
            mpv,
            render_context,
            framebuffer,
            egui_texture_id: None,
            current_path: None,
            last_known_pos: std::cell::Cell::new(0.0),
            last_known_paused: std::cell::Cell::new(false),
            last_known_duration: std::cell::Cell::new(0.0),
            cached_tracks: std::cell::RefCell::new(None),
            track_cache_dirty: std::cell::Cell::new(true),
        })
    }

    /// Set repaint wakeup callback for egui
    pub fn set_wakeup_callback(&mut self, ctx: egui::Context) {
        self.render_context.set_update_callback(move || {
            ctx.request_repaint();
        });
    }

    /// Load and start playback of a media file
    pub fn load_file(&mut self, path: &Path) -> Result<()> {
        let path_str = path.to_str().context("Invalid UTF-8 path")?;
        self.mpv
            .command("loadfile", &[path_str, "replace"])
            .context("Failed to load file in libmpv")?;
        let _ = self.mpv.set_property("pause", false);
        self.last_known_paused.set(false);
        self.last_known_pos.set(0.0);
        self.current_path = Some(path.to_path_buf());
        self.invalidate_track_cache();
        Ok(())
    }

    /// Pause or resume playback
    #[allow(dead_code)]
    pub fn play(&mut self) -> Result<()> {
        self.mpv.set_property("pause", false)?;
        self.last_known_paused.set(false);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn pause(&mut self) -> Result<()> {
        self.mpv.set_property("pause", true)?;
        self.last_known_paused.set(true);
        Ok(())
    }

    pub fn toggle_pause(&mut self) -> Result<()> {
        let paused = self.is_paused();
        self.mpv.set_property("pause", !paused)?;
        self.last_known_paused.set(!paused);
        Ok(())
    }

    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        let sec_str = format!("{seconds:.3}");
        self.mpv.command("seek", &[&sec_str, "absolute"])?;
        self.last_known_pos.set(seconds);
        Ok(())
    }

    pub fn seek_keyframes(&mut self, seconds: f64) -> Result<()> {
        let sec_str = format!("{seconds:.3}");
        self.mpv.command("seek", &[&sec_str, "absolute+keyframes"])?;
        self.last_known_pos.set(seconds);
        Ok(())
    }

    pub fn seek_exact(&mut self, seconds: f64) -> Result<()> {
        let sec_str = format!("{seconds:.3}");
        self.mpv.command("seek", &[&sec_str, "absolute+exact"])?;
        self.last_known_pos.set(seconds);
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f64) -> Result<()> {
        self.mpv.set_property("volume", volume.clamp(0.0, 100.0))?;
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f64) -> Result<()> {
        self.mpv.set_property("speed", speed.clamp(0.1, 4.0))?;
        Ok(())
    }

    pub fn set_brightness(&self, val: f64) {
        let _ = self.mpv.set_property("brightness", val.clamp(-100.0, 100.0));
    }

    pub fn set_contrast(&self, val: f64) {
        let _ = self.mpv.set_property("contrast", val.clamp(-100.0, 100.0));
    }

    pub fn set_gamma(&self, val: f64) {
        let _ = self.mpv.set_property("gamma", val.clamp(-100.0, 100.0));
    }

    pub fn set_saturation(&self, val: f64) {
        let _ = self.mpv.set_property("saturation", val.clamp(-100.0, 100.0));
    }

    pub fn set_deband(&self, enabled: bool) {
        let _ = self.mpv.set_property("deband", if enabled { "yes" } else { "no" });
    }

    // Queries
    pub fn get_time_pos(&self) -> Option<f64> {
        if let Ok(pos) = self.mpv.get_property::<f64>("time-pos") {
            self.last_known_pos.set(pos);
            Some(pos)
        } else {
            let last = self.last_known_pos.get();
            if last > 0.0 {
                Some(last)
            } else {
                None
            }
        }
    }

    pub fn get_duration(&self) -> Option<f64> {
        if let Ok(dur) = self.mpv.get_property::<f64>("duration") {
            self.last_known_duration.set(dur);
            Some(dur)
        } else {
            let last = self.last_known_duration.get();
            if last > 0.0 {
                Some(last)
            } else {
                None
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        if let Ok(p) = self.mpv.get_property::<bool>("pause") {
            self.last_known_paused.set(p);
            p
        } else {
            self.last_known_paused.get()
        }
    }

    pub fn is_paused_for_cache(&self) -> bool {
        self.mpv.get_property::<bool>("paused-for-cache").unwrap_or(false)
    }

    pub fn get_speed(&self) -> f64 {
        self.mpv.get_property::<f64>("speed").unwrap_or(1.0)
    }

    pub fn get_demuxer_cache_time(&self) -> Option<f64> {
        self.mpv.get_property::<f64>("demuxer-cache-time").ok()
    }

    #[allow(dead_code)]
    pub fn get_volume(&self) -> f64 {
        self.mpv.get_property::<f64>("volume").unwrap_or(100.0)
    }

    pub fn get_path(&self) -> Option<PathBuf> {
        self.current_path.clone()
    }

    pub fn eof_reached(&self) -> bool {
        self.mpv.get_property::<bool>("eof-reached").unwrap_or(false)
    }

    /// Video aspect ratio from media properties
    pub fn video_aspect_ratio(&self) -> f32 {
        let w = self.mpv.get_property::<i64>("video-params/w").unwrap_or(16);
        let h = self.mpv.get_property::<i64>("video-params/h").unwrap_or(9);
        if h > 0 {
            w as f32 / h as f32
        } else {
            16.0 / 9.0
        }
    }

    /// Render video frame to the OpenGL FBO texture.
    /// Resizes FBO if requested dimensions have changed.
    pub fn render_frame(
        &mut self,
        gl: &glow::Context,
        target_width: u32,
        target_height: u32,
    ) -> Result<()> {
        let target_width = target_width.max(128);
        let target_height = target_height.max(128);

        // Check if resize is required
        if self.framebuffer.width != target_width || self.framebuffer.height != target_height {
            self.framebuffer.resize(gl, target_width, target_height)?;
        }

        // Render decoded frame directly into our OpenGL FBO
        // flip = true because OpenGL textures have positive Y upwards
        let fbo_id = unsafe {
            // glow::Framebuffer is a non-zero u32 wrapper or raw u32
            std::mem::transmute::<glow::Framebuffer, u32>(self.framebuffer.fbo)
        };

        let _ = self.render_context.render::<()>(
            fbo_id as i32,
            target_width as i32,
            target_height as i32,
            true,
        );
        self.render_context.report_swap();

        Ok(())
    }

    #[allow(dead_code)]
    pub fn destroy(&mut self, gl: &glow::Context) {
        self.framebuffer.destroy(gl);
    }

    pub fn invalidate_track_cache(&self) {
        self.track_cache_dirty.set(true);
    }

    /// Returns all tracks parsed from libmpv's track-list property, cached for up to 1s
    /// to avoid per-frame FFI queries across every track.
    pub fn get_track_list(&self) -> Vec<MediaTrack> {
        if !self.track_cache_dirty.get() {
            if let Some((ref tracks, fetched_at)) = *self.cached_tracks.borrow() {
                let ttl = if tracks.is_empty() {
                    Duration::from_millis(250)
                } else {
                    Duration::from_secs(1)
                };
                if fetched_at.elapsed() < ttl {
                    return tracks.clone();
                }
            }
        }

        let count = self.mpv.get_property::<i64>("track-list/count").unwrap_or(0);
        let mut tracks = Vec::with_capacity(count as usize);

        for i in 0..count {
            let track_type = self
                .mpv
                .get_property::<String>(&format!("track-list/{}/type", i))
                .unwrap_or_default();
            let id = self
                .mpv
                .get_property::<i64>(&format!("track-list/{}/id", i))
                .unwrap_or(0);
            let title = self
                .mpv
                .get_property::<String>(&format!("track-list/{}/title", i))
                .unwrap_or_default();
            let lang = self
                .mpv
                .get_property::<String>(&format!("track-list/{}/lang", i))
                .unwrap_or_default();
            let is_selected = self
                .mpv
                .get_property::<bool>(&format!("track-list/{}/selected", i))
                .unwrap_or(false);
            let is_external = self
                .mpv
                .get_property::<bool>(&format!("track-list/{}/external", i))
                .unwrap_or(false);

            tracks.push(MediaTrack {
                id,
                track_type,
                title,
                lang,
                is_selected,
                is_external,
            });
        }

        self.track_cache_dirty.set(false);
        *self.cached_tracks.borrow_mut() = Some((tracks.clone(), Instant::now()));
        tracks
    }

    /// Gets audio tracks
    pub fn get_audio_tracks(&self) -> Vec<MediaTrack> {
        self.get_track_list()
            .into_iter()
            .filter(|t| t.track_type == "audio")
            .collect()
    }

    /// Gets subtitle tracks
    pub fn get_subtitle_tracks(&self) -> Vec<MediaTrack> {
        self.get_track_list()
            .into_iter()
            .filter(|t| t.track_type == "sub")
            .collect()
    }

    /// Sets the active audio track ID (or 0 for disable)
    pub fn set_audio_track(&self, id: i64) -> Result<()> {
        self.invalidate_track_cache();
        if id <= 0 {
            self.mpv.set_property("aid", "no").context("Failed to disable audio track")
        } else {
            self.mpv.set_property("aid", id).context("Failed to set audio track")
        }
    }

    /// Sets the active subtitle track ID (or 0 for disable)
    pub fn set_subtitle_track(&self, id: i64) -> Result<()> {
        self.invalidate_track_cache();
        if id <= 0 {
            self.mpv.set_property("sid", "no").context("Failed to disable subtitle track")
        } else {
            self.mpv.set_property("sid", id).context("Failed to set subtitle track")
        }
    }

    /// Gets the current subtitle delay in seconds
    pub fn get_subtitle_delay(&self) -> f64 {
        self.mpv.get_property::<f64>("sub-delay").unwrap_or(0.0)
    }

    /// Sets the subtitle delay in seconds (e.g. +0.100s or -0.100s)
    pub fn set_subtitle_delay(&self, delay_sec: f64) -> Result<()> {
        self.mpv.set_property("sub-delay", delay_sec).context("Failed to set subtitle delay")
    }

    /// Gets the current audio delay in seconds
    pub fn get_audio_delay(&self) -> f64 {
        self.mpv.get_property::<f64>("audio-delay").unwrap_or(0.0)
    }

    /// Sets the audio delay in seconds
    pub fn set_audio_delay(&self, delay_sec: f64) -> Result<()> {
        self.mpv.set_property("audio-delay", delay_sec).context("Failed to set audio delay")
    }

    /// Loads an external subtitle file and selects it immediately.
    pub fn add_external_subtitle(&self, path: &Path) -> Result<()> {
        let path_str = path.to_str().context("Invalid UTF-8 subtitle path")?;
        self.mpv
            .command("sub-add", &[path_str, "select"])
            .context("Failed to load external subtitle")?;
        self.invalidate_track_cache();
        Ok(())
    }

    /// Pauses and advances forward by 1 frame.
    pub fn frame_step_forward(&self) -> Result<()> {
        self.mpv
            .command("frame-step", &[])
            .context("Failed to step forward one frame")?;
        self.last_known_paused.set(true);
        Ok(())
    }

    /// Pauses and steps backward by 1 frame.
    pub fn frame_step_back(&self) -> Result<()> {
        self.mpv
            .command("frame-back-step", &[])
            .context("Failed to step backward one frame")?;
        self.last_known_paused.set(true);
        Ok(())
    }

    /// Captures the current video frame (with subtitles) to an image file.
    pub fn screenshot_to_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let path_str = path.to_str().context("Invalid UTF-8 screenshot path")?;
        self.mpv
            .command("screenshot-to-file", &[path_str, "subtitles"])
            .context("Failed to capture screenshot")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTrack {
    pub id: i64,
    pub track_type: String, // "audio", "sub", "video"
    pub title: String,
    pub lang: String,
    pub is_selected: bool,
    pub is_external: bool,
}

impl MediaTrack {
    pub fn display_name(&self) -> String {
        let mut parts = Vec::new();
        if !self.title.is_empty() {
            parts.push(self.title.clone());
        }
        if !self.lang.is_empty() {
            parts.push(format!("[{}]", self.lang.to_uppercase()));
        }
        if parts.is_empty() {
            format!("Track #{}", self.id)
        } else {
            parts.join(" ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_track_display_name() {
        let t1 = MediaTrack {
            id: 1,
            track_type: "audio".into(),
            title: "English 5.1".into(),
            lang: "eng".into(),
            is_selected: true,
            is_external: false,
        };
        assert_eq!(t1.display_name(), "English 5.1 [ENG]");

        let t2 = MediaTrack {
            id: 2,
            track_type: "sub".into(),
            title: "".into(),
            lang: "jpn".into(),
            is_selected: false,
            is_external: true,
        };
        assert_eq!(t2.display_name(), "[JPN]");

        let t3 = MediaTrack {
            id: 3,
            track_type: "audio".into(),
            title: "".into(),
            lang: "".into(),
            is_selected: false,
            is_external: false,
        };
        assert_eq!(t3.display_name(), "Track #3");
    }
}
