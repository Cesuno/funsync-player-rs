use crate::config::{AspectRatioMode, MpvQualityPreset};
use anyhow::{Context, Result};
use glow::HasContext;
use libmpv2::events::Event;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::Mpv;
use std::ffi::{c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SCRUB_COALESCE_INTERVAL: Duration = Duration::from_millis(33);
const SCRUB_IN_FLIGHT_TIMEOUT: Duration = Duration::from_millis(180);
const OPTIMISTIC_POS_TIMEOUT: Duration = Duration::from_millis(350);

/// Precision mode for absolute seeks sent to `libmpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekPrecision {
    Default,
    Keyframes,
    Exact,
}

impl SeekPrecision {
    pub fn mpv_flag(self) -> &'static str {
        match self {
            Self::Default => "absolute",
            Self::Keyframes => "absolute+keyframes",
            Self::Exact => "absolute+exact",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct InFlightSeek {
    id: u64,
    dispatched_at: Instant,
    replied: bool,
}

/// Latest-wins async seek scheduler that throttles drag-scrub seeks and avoids `libmpv` queue buildup.
#[derive(Debug)]
pub struct SeekCoalescer {
    next_id: u64,
    in_flight: Option<InFlightSeek>,
    pending: Option<(f64, SeekPrecision)>,
    last_dispatched: Option<(f64, Instant)>,
    min_scrub_interval: Duration,
    in_flight_timeout: Duration,
}

impl Default for SeekCoalescer {
    fn default() -> Self {
        Self::new(SCRUB_COALESCE_INTERVAL, SCRUB_IN_FLIGHT_TIMEOUT)
    }
}

impl SeekCoalescer {
    pub fn new(min_scrub_interval: Duration, in_flight_timeout: Duration) -> Self {
        Self {
            next_id: 1,
            in_flight: None,
            pending: None,
            last_dispatched: None,
            min_scrub_interval,
            in_flight_timeout,
        }
    }

    /// Stores the latest scrub target, overwriting any older un-dispatched target.
    pub fn queue_scrub(&mut self, seconds: f64) {
        self.pending = Some((seconds.max(0.0), SeekPrecision::Keyframes));
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn on_command_reply(&mut self, reply_id: u64, mpv_seeking: bool) {
        if let Some(ref mut inf) = self.in_flight {
            if inf.id == reply_id {
                inf.replied = true;
                if !mpv_seeking {
                    self.in_flight = None;
                }
            }
        }
    }

    pub fn on_playback_restart(&mut self) {
        self.in_flight = None;
    }

    pub fn reset(&mut self) {
        self.in_flight = None;
        self.pending = None;
        self.last_dispatched = None;
    }

    /// Returns `(reply_id, target_secs, precision)` if the latest pending scrub seek should dispatch now.
    pub fn take_ready_scrub(
        &mut self,
        now: Instant,
        mpv_seeking: bool,
    ) -> Option<(u64, f64, SeekPrecision)> {
        let (target, precision) = self.pending?;

        if let Some(inf) = self.in_flight {
            let expired = now.duration_since(inf.dispatched_at) >= self.in_flight_timeout;
            let settled = inf.replied && !mpv_seeking;
            if expired || settled {
                self.in_flight = None;
            } else {
                return None;
            }
        }

        if let Some((last_target, last_at)) = self.last_dispatched {
            if (target - last_target).abs() < 0.015 {
                self.pending = None;
                return None;
            }
            if now.duration_since(last_at) < self.min_scrub_interval {
                return None;
            }
        }

        self.pending = None;
        let id = self.alloc_id();
        self.in_flight = Some(InFlightSeek {
            id,
            dispatched_at: now,
            replied: false,
        });
        self.last_dispatched = Some((target, now));
        Some((id, target, precision))
    }

    /// Allocates an async reply ID for an immediate committed seek, discarding queued scrub points.
    pub fn record_commit(&mut self, seconds: f64, now: Instant) -> u64 {
        self.pending = None;
        let id = self.alloc_id();
        self.in_flight = Some(InFlightSeek {
            id,
            dispatched_at: now,
            replied: false,
        });
        self.last_dispatched = Some((seconds.max(0.0), now));
        id
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }
}

/// Consolidated per-tick telemetry snapshot read once per frame from [`EmbeddedPlayer`].
#[derive(Debug, Clone)]
pub struct PlayerSnapshot {
    pub current_file: Option<PathBuf>,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub paused: bool,
    pub buffering: bool,
    pub speed: f64,
    pub volume: f64,
    pub tracks: Vec<MediaTrack>,
    pub audio_delay: f64,
    pub subtitle_delay: f64,
    pub eof_reached: bool,
}

/// Resolves OpenGL function pointers on Linux (EGL, GLX, dlsym) and Windows.
pub fn gl_get_proc_address(_ctx: &(), name: &str) -> *mut c_void {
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

type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Embedded player powered by libmpv and rendered into a GTK4 GLArea framebuffer.
pub struct EmbeddedPlayer {
    // Declared before `mpv` so RenderContext is always dropped first even without Drop.
    render_context: Option<RenderContext<'static>>,
    mpv: Box<Mpv>,
    gl: Option<glow::Context>,
    wakeup_cb: Option<WakeupCallback>,
    current_path: Option<PathBuf>,
    last_known_pos: std::cell::Cell<f64>,
    last_known_paused: std::cell::Cell<bool>,
    last_known_duration: std::cell::Cell<f64>,
    cached_tracks: std::cell::RefCell<Option<(Vec<MediaTrack>, Instant)>>,
    track_cache_dirty: std::cell::Cell<bool>,
    seek_coalescer: SeekCoalescer,
    optimistic_pos: Option<(f64, Instant)>,
}

impl Drop for EmbeddedPlayer {
    fn drop(&mut self) {
        self.deinit_gl();
    }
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

    /// Creates the libmpv backend without requiring an active OpenGL context yet.
    /// Call [`Self::init_gl`] once the host `GtkGLArea` realizes its GL context.
    pub fn new() -> Result<Self> {
        // GTK initialization configures locale from the environment (LANG/LC_ALL),
        // whereas libmpv requires LC_NUMERIC="C" for locale-independent number parsing.
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        }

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
        // Enable seekable RAM demuxer cache and framedrop for instant local backward/forward seeks.
        let _ = mpv.set_property("cache", "yes");
        let _ = mpv.set_property("demuxer-seekable-cache", "yes");
        let _ = mpv.set_property("demuxer-max-bytes", 134_217_728_i64);
        let _ = mpv.set_property("demuxer-max-back-bytes", 67_108_864_i64);
        let _ = mpv.set_property("hr-seek-framedrop", "yes");

        Ok(Self {
            render_context: None,
            mpv,
            gl: None,
            wakeup_cb: None,
            current_path: None,
            last_known_pos: std::cell::Cell::new(0.0),
            last_known_paused: std::cell::Cell::new(false),
            last_known_duration: std::cell::Cell::new(0.0),
            cached_tracks: std::cell::RefCell::new(None),
            track_cache_dirty: std::cell::Cell::new(true),
            seek_coalescer: SeekCoalescer::default(),
            optimistic_pos: None,
        })
    }

    /// Initializes the libmpv OpenGL render context on an active GTK GLArea context.
    pub fn init_gl(&mut self) -> Result<()> {
        if self.render_context.is_some() {
            return Ok(());
        }

        let gl = unsafe {
            glow::Context::from_loader_function(|s| gl_get_proc_address(&(), s) as *const _)
        };

        let init_params = OpenGLInitParams {
            get_proc_address: gl_get_proc_address,
            ctx: (),
        };
        let render_params = [
            RenderParam::ApiType(RenderParamApiType::OpenGl),
            RenderParam::InitParams(init_params),
        ];

        let render_context = self
            .mpv
            .create_render_context(render_params)
            .context("Failed to create libmpv OpenGL render context")?;

        // Transmute lifetime: Mpv is pinned in Box and RenderContext is always dropped first.
        let mut render_context: RenderContext<'static> =
            unsafe { std::mem::transmute(render_context) };
        if let Some(cb) = self.wakeup_cb.clone() {
            render_context.set_update_callback(move || cb());
        }

        self.render_context = Some(render_context);
        self.gl = Some(gl);
        Ok(())
    }

    /// Destroys the OpenGL render context cleanly before GLArea unrealizes.
    pub fn deinit_gl(&mut self) {
        self.render_context = None;
        self.gl = None;
    }

    #[allow(dead_code)]
    pub fn is_gl_initialized(&self) -> bool {
        self.render_context.is_some()
    }

    /// Registers a wakeup callback invoked by libmpv whenever a new video frame is available.
    pub fn set_wakeup_callback<F>(&mut self, cb: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let cb: WakeupCallback = Arc::new(cb);
        self.wakeup_cb = Some(cb.clone());
        if let Some(rc) = &mut self.render_context {
            rc.set_update_callback(move || cb());
        }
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
        self.last_known_duration.set(0.0);
        self.current_path = Some(path.to_path_buf());
        self.seek_coalescer.reset();
        self.optimistic_pos = None;
        self.invalidate_track_cache();
        Ok(())
    }

    /// Stops active playback and unloads the current media path.
    pub fn stop(&mut self) -> Result<()> {
        self.mpv
            .command("stop", &[])
            .context("Failed to stop playback in libmpv")?;
        self.current_path = None;
        self.last_known_paused.set(true);
        self.last_known_pos.set(0.0);
        self.last_known_duration.set(0.0);
        self.seek_coalescer.reset();
        self.optimistic_pos = None;
        self.invalidate_track_cache();
        Ok(())
    }

    /// Pause or resume playback
    pub fn play(&mut self) -> Result<()> {
        self.mpv.set_property("pause", false)?;
        self.last_known_paused.set(false);
        Ok(())
    }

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
        self.commit_seek(seconds, SeekPrecision::Default)
    }

    fn seek_async(&self, seconds: f64, precision: SeekPrecision, reply_userdata: u64) -> Result<()> {
        let clamped = seconds.max(0.0);
        let sec_str = format!("{clamped:.3}");
        let c_cmd = CString::new("seek")?;
        let c_sec = CString::new(sec_str)?;
        let c_flag = CString::new(precision.mpv_flag())?;
        let mut ptrs = [c_cmd.as_ptr(), c_sec.as_ptr(), c_flag.as_ptr(), std::ptr::null()];

        let rc = unsafe {
            libmpv2_sys::mpv_command_async(self.mpv.ctx.as_ptr(), reply_userdata, ptrs.as_mut_ptr())
        };
        if rc < 0 {
            anyhow::bail!("mpv_command_async(seek) failed with code {rc}");
        }
        self.last_known_pos.set(clamped);
        Ok(())
    }

    /// Queues a drag-scrub keyframe seek using latest-wins coalescing without blocking the UI thread.
    pub fn request_scrub_seek(&mut self, seconds: f64) {
        let clamped = seconds.max(0.0);
        self.optimistic_pos = Some((clamped, Instant::now()));
        self.last_known_pos.set(clamped);
        self.seek_coalescer.queue_scrub(clamped);
        self.poll_events();
        self.flush_pending_seek();
    }

    /// Dispatches any pending coalesced scrub seek once `libmpv` and the cooldown window are ready.
    pub fn flush_pending_seek(&mut self) {
        if !self.seek_coalescer.has_pending() {
            return;
        }
        let mpv_seeking = self.is_seeking();
        if let Some((id, target, precision)) =
            self.seek_coalescer.take_ready_scrub(Instant::now(), mpv_seeking)
        {
            if let Err(e) = self.seek_async(target, precision, id) {
                self.seek_coalescer.on_playback_restart();
                eprintln!("[Seek] async scrub seek error: {e}");
            }
        }
    }

    pub fn cancel_pending_scrub_seek(&mut self) {
        self.seek_coalescer.cancel_pending();
        self.optimistic_pos = None;
    }

    /// Cancels any pending intermediate scrub targets and submits an immediate async seek to `seconds`.
    pub fn commit_seek(&mut self, seconds: f64, precision: SeekPrecision) -> Result<()> {
        let clamped = seconds.max(0.0);
        self.poll_events();
        let id = self.seek_coalescer.record_commit(clamped, Instant::now());
        self.optimistic_pos = Some((clamped, Instant::now()));
        match self.seek_async(clamped, precision, id) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.seek_coalescer.on_playback_restart();
                self.optimistic_pos = None;
                Err(e)
            }
        }
    }

    /// Drains queued `libmpv` events non-blockingly so async seek replies and restarts update state.
    pub fn poll_events(&mut self) {
        enum MpvPollAction {
            CommandReply(u64),
            PlaybackRestart,
            ResetSeekState { clear_optimistic: bool },
            None,
        }

        loop {
            let action = match self.mpv.wait_event(0.0) {
                None => break,
                Some(Ok(Event::CommandReply(id))) => MpvPollAction::CommandReply(id),
                Some(Ok(Event::PlaybackRestart)) => MpvPollAction::PlaybackRestart,
                Some(Ok(Event::FileLoaded)) => {
                    MpvPollAction::ResetSeekState { clear_optimistic: false }
                }
                Some(Ok(Event::EndFile(_))) => {
                    MpvPollAction::ResetSeekState { clear_optimistic: true }
                }
                Some(Ok(_)) => MpvPollAction::None,
                Some(Err(_)) => MpvPollAction::PlaybackRestart,
            };

            match action {
                MpvPollAction::CommandReply(id) => {
                    let seeking = self.is_seeking();
                    self.seek_coalescer.on_command_reply(id, seeking);
                }
                MpvPollAction::PlaybackRestart => {
                    self.seek_coalescer.on_playback_restart();
                }
                MpvPollAction::ResetSeekState { clear_optimistic } => {
                    self.seek_coalescer.reset();
                    if clear_optimistic {
                        self.optimistic_pos = None;
                    }
                }
                MpvPollAction::None => {}
            }
        }
    }

    pub fn is_seeking(&self) -> bool {
        self.mpv.get_property::<bool>("seeking").unwrap_or(false)
    }

    /// Drains `libmpv` events, flushes any ready scrub seek, and captures a single-pass telemetry snapshot.
    pub fn poll_snapshot(&mut self) -> PlayerSnapshot {
        self.poll_events();
        self.flush_pending_seek();

        let now = Instant::now();
        let raw_pos = self.mpv.get_property::<f64>("time-pos").ok();
        let (resolved_pos, keep_optimistic) =
            resolve_optimistic_pos(raw_pos, self.optimistic_pos, now);
        if !keep_optimistic {
            self.optimistic_pos = None;
        }
        let position_secs = match resolved_pos {
            Some(pos) => {
                self.last_known_pos.set(pos);
                pos
            }
            None => self.last_known_pos.get().max(0.0),
        };

        PlayerSnapshot {
            current_file: self.current_path.clone(),
            position_secs,
            duration_secs: self.get_duration().unwrap_or(0.0),
            paused: self.is_paused(),
            buffering: self.is_paused_for_cache(),
            speed: self.get_speed(),
            volume: self.get_volume(),
            tracks: self.get_track_list(),
            audio_delay: self.get_audio_delay(),
            subtitle_delay: self.get_subtitle_delay(),
            eof_reached: self.eof_reached(),
        }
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

    pub fn set_aspect_mode(&self, mode: AspectRatioMode) {
        match mode {
            AspectRatioMode::Auto => {
                let _ = self.mpv.set_property("video-aspect-override", "no");
                let _ = self.mpv.set_property("panscan", 0.0_f64);
            }
            AspectRatioMode::Ratio16x9 => {
                let _ = self.mpv.set_property("video-aspect-override", "16:9");
                let _ = self.mpv.set_property("panscan", 0.0_f64);
            }
            AspectRatioMode::Ratio4x3 => {
                let _ = self.mpv.set_property("video-aspect-override", "4:3");
                let _ = self.mpv.set_property("panscan", 0.0_f64);
            }
            AspectRatioMode::Ratio21x9 => {
                let _ = self.mpv.set_property("video-aspect-override", "21:9");
                let _ = self.mpv.set_property("panscan", 0.0_f64);
            }
            AspectRatioMode::FillCrop => {
                let _ = self.mpv.set_property("video-aspect-override", "no");
                let _ = self.mpv.set_property("panscan", 1.0_f64);
            }
        }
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

    /// Renders the current video frame directly into whichever OpenGL framebuffer is currently bound
    /// (such as `GtkGLArea`'s internal FBO).
    pub fn render_into_current_fbo(&mut self, target_width: i32, target_height: i32) -> Result<()> {
        let Some(rc) = &self.render_context else {
            return Ok(());
        };
        let Some(gl) = &self.gl else {
            return Ok(());
        };
        let target_width = target_width.max(1);
        let target_height = target_height.max(1);

        let fbo_id = unsafe { gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
        rc.render::<()>(fbo_id, target_width, target_height, true)?;
        rc.report_swap();
        unsafe {
            if let Some(nz) = std::num::NonZeroU32::new(fbo_id as u32) {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(glow::NativeFramebuffer(nz)));
            }
        }

        Ok(())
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

fn resolve_optimistic_pos(
    raw_pos: Option<f64>,
    optimistic: Option<(f64, Instant)>,
    now: Instant,
) -> (Option<f64>, bool) {
    let Some((target, set_at)) = optimistic else {
        return (raw_pos, false);
    };
    if now.duration_since(set_at) >= OPTIMISTIC_POS_TIMEOUT {
        return (raw_pos, false);
    }
    if let Some(pos) = raw_pos {
        if (pos - target).abs() <= 0.15 {
            return (Some(pos), false);
        }
    }
    (Some(target), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_seek_coalescer_latest_wins_and_cooldown() {
        let mut c = SeekCoalescer::new(Duration::from_millis(33), Duration::from_millis(180));
        let t0 = Instant::now();

        c.queue_scrub(10.0);
        c.queue_scrub(12.5);
        let (id1, target1, prec1) = c.take_ready_scrub(t0, false).expect("first seek ready");
        assert_eq!(id1, 1);
        assert_eq!(target1, 12.5);
        assert_eq!(prec1, SeekPrecision::Keyframes);

        // Reply received while mpv is still seeking -> blocks next dispatch until restart
        c.on_command_reply(id1, true);
        c.queue_scrub(18.0);
        c.queue_scrub(24.0);
        assert!(c.take_ready_scrub(t0 + Duration::from_millis(10), true).is_none());

        // PlaybackRestart clears in_flight, but cooldown (33ms) still gates dispatch
        c.on_playback_restart();
        assert!(c.take_ready_scrub(t0 + Duration::from_millis(20), false).is_none());

        // Once 33ms elapses, only the latest target (24.0) is dispatched
        let (id2, target2, _) = c
            .take_ready_scrub(t0 + Duration::from_millis(34), false)
            .expect("latest coalesced target should dispatch");
        assert_eq!(id2, 2);
        assert_eq!(target2, 24.0);
    }

    #[test]
    fn test_seek_coalescer_timeout_recovery_and_dedup() {
        let mut c = SeekCoalescer::new(Duration::from_millis(33), Duration::from_millis(180));
        let t0 = Instant::now();

        c.queue_scrub(50.0);
        let (id1, _, _) = c.take_ready_scrub(t0, false).unwrap();

        // Near-identical target (< 0.015s) after timeout is dropped as redundant
        c.queue_scrub(50.005);
        assert!(c.take_ready_scrub(t0 + Duration::from_millis(200), false).is_none());
        assert!(!c.has_pending());

        // Meaningful jump after in_flight timeout recovers cleanly even without PlaybackRestart
        c.queue_scrub(75.0);
        let (id2, target2, _) = c
            .take_ready_scrub(t0 + Duration::from_millis(210), true)
            .expect("timeout should allow recovery dispatch");
        assert!(id2 > id1);
        assert_eq!(target2, 75.0);
    }

    #[test]
    fn test_seek_coalescer_commit_clears_pending_scrub() {
        let mut c = SeekCoalescer::default();
        let t0 = Instant::now();

        c.queue_scrub(42.0);
        assert!(c.has_pending());

        let commit_id = c.record_commit(43.25, t0);
        assert_eq!(commit_id, 1);
        assert!(!c.has_pending());

        // CommandReply when mpv is not seeking clears in_flight immediately
        c.on_command_reply(commit_id, false);
        c.queue_scrub(60.0);
        let (id2, target2, _) = c
            .take_ready_scrub(t0 + Duration::from_millis(40), false)
            .unwrap();
        assert_eq!(id2, 2);
        assert_eq!(target2, 60.0);
    }

    #[test]
    fn test_resolve_optimistic_pos_convergence_and_timeout() {
        let t0 = Instant::now();
        // While mpv still reports stale pre-seek position, hold optimistic target
        let (pos, keep) = resolve_optimistic_pos(Some(5.0), Some((45.0, t0)), t0 + Duration::from_millis(50));
        assert_eq!(pos, Some(45.0));
        assert!(keep);

        // Once mpv converges within 0.15s of target, release optimistic lock
        let (pos, keep) = resolve_optimistic_pos(Some(45.08), Some((45.0, t0)), t0 + Duration::from_millis(80));
        assert_eq!(pos, Some(45.08));
        assert!(!keep);

        // After timeout expires, fall back to raw mpv pos
        let (pos, keep) = resolve_optimistic_pos(Some(42.0), Some((45.0, t0)), t0 + OPTIMISTIC_POS_TIMEOUT);
        assert_eq!(pos, Some(42.0));
        assert!(!keep);
    }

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
