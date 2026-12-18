use crate::config::{AspectRatioMode, MpvQualityPreset};
use crate::ui::debug_console::{log as debug_log, LogLevel, LogSubsystem};
use anyhow::{Context, Result};
use glow::HasContext;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::{mpv_format, Format, Mpv};
use std::cell::Cell;
use std::ffi::{c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SCRUB_COALESCE_INTERVAL: Duration = Duration::from_millis(33);
const SCRUB_IN_FLIGHT_TIMEOUT: Duration = Duration::from_millis(180);
const OPTIMISTIC_POS_TIMEOUT: Duration = Duration::from_millis(350);
const SCRUB_COMMIT_DEDUP_WINDOW: Duration = Duration::from_millis(500);
const ASYNC_PAUSE_GUARD_TIMEOUT: Duration = Duration::from_millis(500);

const PROP_TIME_POS: u64 = 1;
const PROP_DURATION: u64 = 2;
const PROP_PAUSE: u64 = 3;
const PROP_PAUSED_FOR_CACHE: u64 = 4;
const PROP_SEEKING: u64 = 5;
const PROP_EOF_REACHED: u64 = 6;
const PROP_SPEED: u64 = 7;
const PROP_VOLUME: u64 = 8;
const PROP_AUDIO_DELAY: u64 = 9;
const PROP_SUB_DELAY: u64 = 10;
const PROP_TRACK_COUNT: u64 = 11;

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
    last_dispatched: Option<(f64, SeekPrecision, Instant)>,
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

    pub fn on_seeking_finished(&mut self) {
        if self.in_flight.is_some_and(|inf| inf.replied) {
            self.in_flight = None;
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

        if let Some((last_target, _last_prec, last_at)) = self.last_dispatched {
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
        self.last_dispatched = Some((target, precision, now));
        Some((id, target, precision))
    }

    /// Returns `true` when releasing a scrub at `seconds` with `Keyframes` precision would repeat
    /// an identical keyframe seek that was just dispatched during the active scrub.
    pub fn should_skip_scrub_commit(
        &mut self,
        seconds: f64,
        precision: SeekPrecision,
        now: Instant,
    ) -> bool {
        if precision != SeekPrecision::Keyframes {
            return false;
        }
        let target = seconds.max(0.0);
        if let Some((last_target, last_prec, last_at)) = self.last_dispatched {
            if last_prec == SeekPrecision::Keyframes
                && (target - last_target).abs() < 0.015
                && now.duration_since(last_at) < SCRUB_COMMIT_DEDUP_WINDOW
            {
                self.pending = None;
                return true;
            }
        }
        false
    }

    /// Allocates an async reply ID for an immediate committed seek, discarding queued scrub points.
    pub fn record_commit(&mut self, seconds: f64, now: Instant) -> u64 {
        self.record_commit_with_precision(seconds, SeekPrecision::Default, now)
    }

    pub fn record_commit_with_precision(
        &mut self,
        seconds: f64,
        precision: SeekPrecision,
        now: Instant,
    ) -> u64 {
        self.pending = None;
        let id = self.alloc_id();
        self.in_flight = Some(InFlightSeek {
            id,
            dispatched_at: now,
            replied: false,
        });
        self.last_dispatched = Some((seconds.max(0.0), precision, now));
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
    pub tracks: Arc<Vec<MediaTrack>>,
    pub tracks_revision: u64,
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
                    return Some(std::mem::transmute::<*mut c_void, EglGetProcAddressFn>(sym));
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
                    return Some(std::mem::transmute::<*mut c_void, GlxGetProcAddressFn>(sym));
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
    last_known_pos: Cell<f64>,
    last_known_paused: Cell<bool>,
    last_known_duration: Cell<f64>,
    observed_time_pos: Cell<Option<f64>>,
    observed_duration: Cell<Option<f64>>,
    observed_paused: Cell<bool>,
    observed_buffering: Cell<bool>,
    observed_seeking: Cell<bool>,
    observed_eof: Cell<bool>,
    observed_speed: Cell<f64>,
    observed_volume: Cell<f64>,
    observed_audio_delay: Cell<f64>,
    observed_sub_delay: Cell<f64>,
    observed_track_count: Cell<i64>,
    next_prop_reply_id: Cell<u64>,
    pending_pause_reply: Cell<Option<(u64, Instant)>>,
    pending_volume_reply: Cell<Option<(u64, Instant)>>,
    cached_tracks: std::cell::RefCell<Option<(Arc<Vec<MediaTrack>>, Instant)>>,
    tracks_revision: Cell<u64>,
    track_cache_dirty: Cell<bool>,
    user_deband: Cell<bool>,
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
        // Always respect user's explicit deband toggle instead of letting quality preset overwrite it.
        let _ = self
            .mpv
            .set_property("deband", if self.user_deband.get() { "yes" } else { "no" });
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

        // Observe telemetry properties so 60Hz snapshots & seek polling avoid blocking mpv IPC.
        let _ = mpv.observe_property("time-pos", Format::Double, PROP_TIME_POS);
        let _ = mpv.observe_property("duration", Format::Double, PROP_DURATION);
        let _ = mpv.observe_property("pause", Format::Flag, PROP_PAUSE);
        let _ = mpv.observe_property("paused-for-cache", Format::Flag, PROP_PAUSED_FOR_CACHE);
        let _ = mpv.observe_property("seeking", Format::Flag, PROP_SEEKING);
        let _ = mpv.observe_property("eof-reached", Format::Flag, PROP_EOF_REACHED);
        let _ = mpv.observe_property("speed", Format::Double, PROP_SPEED);
        let _ = mpv.observe_property("volume", Format::Double, PROP_VOLUME);
        let _ = mpv.observe_property("audio-delay", Format::Double, PROP_AUDIO_DELAY);
        let _ = mpv.observe_property("sub-delay", Format::Double, PROP_SUB_DELAY);
        let _ = mpv.observe_property("track-list/count", Format::Int64, PROP_TRACK_COUNT);

        Ok(Self {
            render_context: None,
            mpv,
            gl: None,
            wakeup_cb: None,
            current_path: None,
            last_known_pos: Cell::new(0.0),
            last_known_paused: Cell::new(false),
            last_known_duration: Cell::new(0.0),
            observed_time_pos: Cell::new(None),
            observed_duration: Cell::new(None),
            observed_paused: Cell::new(false),
            observed_buffering: Cell::new(false),
            observed_seeking: Cell::new(false),
            observed_eof: Cell::new(false),
            observed_speed: Cell::new(1.0),
            observed_volume: Cell::new(100.0),
            observed_audio_delay: Cell::new(0.0),
            observed_sub_delay: Cell::new(0.0),
            observed_track_count: Cell::new(0),
            next_prop_reply_id: Cell::new(1),
            pending_pause_reply: Cell::new(None),
            pending_volume_reply: Cell::new(None),
            cached_tracks: std::cell::RefCell::new(None),
            tracks_revision: Cell::new(0),
            track_cache_dirty: Cell::new(true),
            user_deband: Cell::new(true),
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

    fn alloc_prop_reply_id(&self) -> u64 {
        let id = self.next_prop_reply_id.get();
        self.next_prop_reply_id.set(id.wrapping_add(1).max(1));
        id
    }

    fn set_flag_async(&self, name: &str, value: bool) -> Result<u64> {
        let c_name = CString::new(name)?;
        let mut flag: libc::c_int = if value { 1 } else { 0 };
        let id = self.alloc_prop_reply_id();
        let rc = unsafe {
            libmpv2_sys::mpv_set_property_async(
                self.mpv.ctx.as_ptr(),
                id,
                c_name.as_ptr(),
                mpv_format::Flag,
                (&mut flag as *mut libc::c_int).cast(),
            )
        };
        if rc < 0 {
            anyhow::bail!("mpv_set_property_async({name}) failed with code {rc}");
        }
        Ok(id)
    }

    fn set_double_async(&self, name: &str, value: f64) -> Result<u64> {
        let c_name = CString::new(name)?;
        let mut val = value;
        let id = self.alloc_prop_reply_id();
        let rc = unsafe {
            libmpv2_sys::mpv_set_property_async(
                self.mpv.ctx.as_ptr(),
                id,
                c_name.as_ptr(),
                mpv_format::Double,
                (&mut val as *mut f64).cast(),
            )
        };
        if rc < 0 {
            anyhow::bail!("mpv_set_property_async({name}) failed with code {rc}");
        }
        Ok(id)
    }

    /// Load and start playback of a media file, optionally starting at `start_secs`.
    pub fn load_file_at(&mut self, path: &Path, start_secs: Option<f64>) -> Result<()> {
        let path_str = path.to_str().context("Invalid UTF-8 path")?;
        let start_val = match start_secs.filter(|&s| s > 0.5) {
            Some(s) => format!("+{s:.3}"),
            None => "none".to_string(),
        };
        let _ = self.mpv.set_property("start", start_val.as_str());
        self.mpv
            .command("loadfile", &[path_str, "replace"])
            .context("Failed to load file in libmpv")?;
        let _ = self.mpv.set_property("pause", false);
        let init_pos = start_secs.filter(|&s| s > 0.5).unwrap_or(0.0);
        self.last_known_paused.set(false);
        self.observed_paused.set(false);
        self.pending_pause_reply.set(None);
        self.last_known_pos.set(init_pos);
        self.observed_time_pos.set(if init_pos > 0.0 { Some(init_pos) } else { None });
        self.last_known_duration.set(0.0);
        self.observed_duration.set(None);
        self.observed_buffering.set(false);
        self.observed_seeking.set(false);
        self.observed_eof.set(false);
        self.observed_track_count.set(0);
        self.current_path = Some(path.to_path_buf());
        self.seek_coalescer.reset();
        self.optimistic_pos = None;
        self.invalidate_track_cache();
        debug_log(
            LogSubsystem::Mpv,
            LogLevel::Info,
            format!("Loaded media: {}", path.display()),
        );
        Ok(())
    }

    /// Load and start playback of a media file from the beginning.
    #[allow(dead_code)]
    pub fn load_file(&mut self, path: &Path) -> Result<()> {
        self.load_file_at(path, None)
    }

    /// Stops active playback and unloads the current media path.
    pub fn stop(&mut self) -> Result<()> {
        self.mpv
            .command("stop", &[])
            .context("Failed to stop playback in libmpv")?;
        self.current_path = None;
        self.last_known_paused.set(true);
        self.observed_paused.set(true);
        self.pending_pause_reply.set(None);
        self.last_known_pos.set(0.0);
        self.observed_time_pos.set(None);
        self.last_known_duration.set(0.0);
        self.observed_duration.set(None);
        self.observed_buffering.set(false);
        self.observed_seeking.set(false);
        self.observed_eof.set(false);
        self.observed_track_count.set(0);
        self.seek_coalescer.reset();
        self.optimistic_pos = None;
        self.invalidate_track_cache();
        Ok(())
    }

    /// Pause or resume playback asynchronously so seeking never blocks the UI thread.
    pub fn play(&mut self) -> Result<()> {
        let id = self.set_flag_async("pause", false)?;
        self.pending_pause_reply.set(Some((id, Instant::now())));
        self.observed_paused.set(false);
        self.last_known_paused.set(false);
        Ok(())
    }

    pub fn pause(&mut self) -> Result<()> {
        let id = self.set_flag_async("pause", true)?;
        self.pending_pause_reply.set(Some((id, Instant::now())));
        self.observed_paused.set(true);
        self.last_known_paused.set(true);
        Ok(())
    }

    pub fn toggle_pause(&mut self) -> Result<()> {
        let next_paused = !self.is_paused();
        let id = self.set_flag_async("pause", next_paused)?;
        self.pending_pause_reply.set(Some((id, Instant::now())));
        self.observed_paused.set(next_paused);
        self.last_known_paused.set(next_paused);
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
        let mpv_seeking = self.observed_seeking.get();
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
        let now = Instant::now();
        let id = self
            .seek_coalescer
            .record_commit_with_precision(clamped, precision, now);
        self.optimistic_pos = Some((clamped, now));
        match self.seek_async(clamped, precision, id) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.seek_coalescer.on_playback_restart();
                self.optimistic_pos = None;
                Err(e)
            }
        }
    }

    /// Commits a final scrub release seek, skipping redundant duplicate keyframe seeks if the
    /// active scrub already dispatched the same target.
    pub fn commit_scrub_seek(&mut self, seconds: f64, precision: SeekPrecision) -> Result<()> {
        let clamped = seconds.max(0.0);
        self.poll_events();
        let now = Instant::now();
        if self
            .seek_coalescer
            .should_skip_scrub_commit(clamped, precision, now)
        {
            self.optimistic_pos = Some((clamped, now));
            self.last_known_pos.set(clamped);
            return Ok(());
        }
        let id = self
            .seek_coalescer
            .record_commit_with_precision(clamped, precision, now);
        self.optimistic_pos = Some((clamped, now));
        match self.seek_async(clamped, precision, id) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.seek_coalescer.on_playback_restart();
                self.optimistic_pos = None;
                Err(e)
            }
        }
    }

    /// Drains queued `libmpv` events non-blockingly so observed properties, async seek replies,
    /// and playback restarts update state without blocking on `mpv_get_property`.
    pub fn poll_events(&mut self) {
        let ctx = self.mpv.ctx.as_ptr();
        loop {
            let ev_ptr = unsafe { libmpv2_sys::mpv_wait_event(ctx, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            let ev = unsafe { &*ev_ptr };
            if ev.event_id == libmpv2_sys::mpv_event_id_MPV_EVENT_NONE {
                break;
            }

            match ev.event_id {
                libmpv2_sys::mpv_event_id_MPV_EVENT_COMMAND_REPLY => {
                    if ev.error < 0 {
                        debug_log(
                            LogSubsystem::Mpv,
                            LogLevel::Warn,
                            format!("mpv async command error code {}", ev.error),
                        );
                        self.seek_coalescer.on_playback_restart();
                    } else {
                        self.seek_coalescer
                            .on_command_reply(ev.reply_userdata, self.observed_seeking.get());
                    }
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_SET_PROPERTY_REPLY => {
                    if let Some((pid, _)) = self.pending_pause_reply.get() {
                        if pid == ev.reply_userdata {
                            self.pending_pause_reply.set(None);
                        }
                    }
                    if let Some((vid, _)) = self.pending_volume_reply.get() {
                        if vid == ev.reply_userdata {
                            self.pending_volume_reply.set(None);
                        }
                    }
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_SEEK => {
                    self.observed_seeking.set(true);
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_PLAYBACK_RESTART => {
                    self.observed_seeking.set(false);
                    self.seek_coalescer.on_playback_restart();
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_FILE_LOADED => {
                    self.invalidate_track_cache();
                    self.seek_coalescer.reset();
                    self.observed_seeking.set(false);
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_END_FILE => {
                    self.invalidate_track_cache();
                    self.seek_coalescer.reset();
                    self.optimistic_pos = None;
                    self.observed_time_pos.set(None);
                    self.observed_seeking.set(false);
                }
                libmpv2_sys::mpv_event_id_MPV_EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
                    let prop = unsafe { &*(ev.data as *const libmpv2_sys::mpv_event_property) };
                    self.apply_observed_property(ev.reply_userdata, prop);
                }
                _ => {}
            }
        }
    }

    fn apply_observed_property(
        &mut self,
        prop_id: u64,
        prop: &libmpv2_sys::mpv_event_property,
    ) {
        let as_double = || -> Option<f64> {
            if prop.format == mpv_format::Double && !prop.data.is_null() {
                Some(unsafe { *(prop.data as *const f64) })
            } else {
                None
            }
        };
        let as_flag = || -> Option<bool> {
            if prop.format == mpv_format::Flag && !prop.data.is_null() {
                Some(unsafe { *(prop.data as *const libc::c_int) != 0 })
            } else {
                None
            }
        };
        let as_int64 = || -> Option<i64> {
            if prop.format == mpv_format::Int64 && !prop.data.is_null() {
                Some(unsafe { *(prop.data as *const i64) })
            } else {
                None
            }
        };

        match prop_id {
            PROP_TIME_POS => {
                if let Some(pos) = as_double() {
                    self.observed_time_pos.set(Some(pos));
                    self.last_known_pos.set(pos);
                } else if prop.format == mpv_format::None {
                    self.observed_time_pos.set(None);
                }
            }
            PROP_DURATION => {
                if let Some(dur) = as_double() {
                    self.observed_duration.set(Some(dur));
                    self.last_known_duration.set(dur);
                } else if prop.format == mpv_format::None {
                    self.observed_duration.set(None);
                }
            }
            PROP_PAUSE => {
                let ignore_stale = self
                    .pending_pause_reply
                    .get()
                    .is_some_and(|(_, at)| at.elapsed() < ASYNC_PAUSE_GUARD_TIMEOUT);
                if !ignore_stale {
                    self.pending_pause_reply.set(None);
                    if let Some(p) = as_flag() {
                        self.observed_paused.set(p);
                        self.last_known_paused.set(p);
                    }
                }
            }
            PROP_PAUSED_FOR_CACHE => {
                if let Some(b) = as_flag() {
                    self.observed_buffering.set(b);
                }
            }
            PROP_SEEKING => {
                if let Some(s) = as_flag() {
                    self.observed_seeking.set(s);
                    if !s {
                        self.seek_coalescer.on_seeking_finished();
                    }
                }
            }
            PROP_EOF_REACHED => {
                if let Some(e) = as_flag() {
                    self.observed_eof.set(e);
                }
            }
            PROP_SPEED => {
                if let Some(sp) = as_double() {
                    self.observed_speed.set(sp);
                }
            }
            PROP_VOLUME => {
                let ignore_stale = self
                    .pending_volume_reply
                    .get()
                    .is_some_and(|(_, at)| at.elapsed() < ASYNC_PAUSE_GUARD_TIMEOUT);
                if !ignore_stale {
                    self.pending_volume_reply.set(None);
                    if let Some(v) = as_double() {
                        self.observed_volume.set(v);
                    }
                }
            }
            PROP_AUDIO_DELAY => {
                if let Some(d) = as_double() {
                    self.observed_audio_delay.set(d);
                }
            }
            PROP_SUB_DELAY => {
                if let Some(d) = as_double() {
                    self.observed_sub_delay.set(d);
                }
            }
            PROP_TRACK_COUNT => {
                if let Some(c) = as_int64() {
                    if self.observed_track_count.replace(c) != c {
                        self.invalidate_track_cache();
                    }
                }
            }
            _ => {}
        }
    }

    pub fn is_seeking(&self) -> bool {
        self.observed_seeking.get()
    }

    /// Drains `libmpv` events, flushes any ready scrub seek, and captures a single-pass telemetry snapshot.
    pub fn poll_snapshot(&mut self) -> PlayerSnapshot {
        self.poll_events();
        self.flush_pending_seek();

        let now = Instant::now();
        let raw_pos = self.observed_time_pos.get();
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

        let (tracks, tracks_revision) = self.get_track_snapshot();

        PlayerSnapshot {
            current_file: self.current_path.clone(),
            position_secs,
            duration_secs: self.get_duration().unwrap_or(0.0),
            paused: self.is_paused(),
            buffering: self.is_paused_for_cache(),
            speed: self.get_speed(),
            volume: self.get_volume(),
            tracks,
            tracks_revision,
            audio_delay: self.get_audio_delay(),
            subtitle_delay: self.get_subtitle_delay(),
            eof_reached: self.eof_reached(),
        }
    }

    pub fn set_volume(&mut self, volume: f64) -> Result<()> {
        let clamped = volume.clamp(0.0, 100.0);
        let id = self.set_double_async("volume", clamped)?;
        self.pending_volume_reply.set(Some((id, Instant::now())));
        self.observed_volume.set(clamped);
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f64) -> Result<()> {
        let clamped = speed.clamp(0.1, 4.0);
        self.mpv.set_property("speed", clamped)?;
        self.observed_speed.set(clamped);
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
        self.user_deband.set(enabled);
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

    // Queries (backed by observed libmpv properties; zero synchronous IPC)
    pub fn get_time_pos(&self) -> Option<f64> {
        if let Some(pos) = self.observed_time_pos.get() {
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
        if let Some(dur) = self.observed_duration.get() {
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
        self.observed_paused.get()
    }

    pub fn is_paused_for_cache(&self) -> bool {
        self.observed_buffering.get()
    }

    pub fn get_speed(&self) -> f64 {
        self.observed_speed.get()
    }

    #[allow(dead_code)]
    pub fn get_demuxer_cache_time(&self) -> Option<f64> {
        self.mpv.get_property::<f64>("demuxer-cache-time").ok()
    }

    pub fn get_volume(&self) -> f64 {
        self.observed_volume.get()
    }

    pub fn get_path(&self) -> Option<PathBuf> {
        self.current_path.clone()
    }

    pub fn eof_reached(&self) -> bool {
        self.observed_eof.get()
    }

    /// Video aspect ratio from media properties
    #[allow(dead_code)]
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

    /// Returns cached `Arc<Vec<MediaTrack>>` and monotonic revision, re-reading `track-list`
    /// only when marked dirty by libmpv events or track count changes.
    pub fn get_track_snapshot(&self) -> (Arc<Vec<MediaTrack>>, u64) {
        let dirty = self.track_cache_dirty.get();
        if !dirty {
            let cached = self.cached_tracks.borrow().clone();
            if let Some((tracks, fetched_at)) = cached {
                let ttl = if tracks.is_empty() {
                    Duration::from_millis(250)
                } else {
                    Duration::from_secs(2)
                };
                if fetched_at.elapsed() < ttl {
                    return (tracks, self.tracks_revision.get());
                }
                let count = self.observed_track_count.get();
                if count >= 0 && count as usize == tracks.len() {
                    *self.cached_tracks.borrow_mut() = Some((tracks.clone(), Instant::now()));
                    return (tracks, self.tracks_revision.get());
                }
            }
        }

        let count = self.mpv.get_property::<i64>("track-list/count").unwrap_or(0);
        self.observed_track_count.set(count);
        let mut tracks = Vec::with_capacity(count.max(0) as usize);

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

        let changed = self
            .cached_tracks
            .borrow()
            .as_ref()
            .is_none_or(|(prev, _)| prev.as_slice() != tracks.as_slice());
        let arc_tracks = Arc::new(tracks);
        if changed {
            let next_rev = self.tracks_revision.get().wrapping_add(1);
            self.tracks_revision.set(next_rev);
        }
        self.track_cache_dirty.set(false);
        *self.cached_tracks.borrow_mut() = Some((arc_tracks.clone(), Instant::now()));
        (arc_tracks, self.tracks_revision.get())
    }

    #[allow(dead_code)]
    pub fn get_track_list(&self) -> Arc<Vec<MediaTrack>> {
        self.get_track_snapshot().0
    }

    /// Gets audio tracks
    #[allow(dead_code)]
    pub fn get_audio_tracks(&self) -> Vec<MediaTrack> {
        self.get_track_list()
            .iter()
            .filter(|t| t.track_type == "audio")
            .cloned()
            .collect()
    }

    /// Gets subtitle tracks
    #[allow(dead_code)]
    pub fn get_subtitle_tracks(&self) -> Vec<MediaTrack> {
        self.get_track_list()
            .iter()
            .filter(|t| t.track_type == "sub")
            .cloned()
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
        self.observed_sub_delay.get()
    }

    /// Sets the subtitle delay in seconds (e.g. +0.100s or -0.100s)
    pub fn set_subtitle_delay(&self, delay_sec: f64) -> Result<()> {
        self.mpv.set_property("sub-delay", delay_sec).context("Failed to set subtitle delay")?;
        self.observed_sub_delay.set(delay_sec);
        Ok(())
    }

    /// Gets the current audio delay in seconds
    pub fn get_audio_delay(&self) -> f64 {
        self.observed_audio_delay.get()
    }

    /// Sets the audio delay in seconds
    pub fn set_audio_delay(&self, delay_sec: f64) -> Result<()> {
        self.mpv.set_property("audio-delay", delay_sec).context("Failed to set audio delay")?;
        self.observed_audio_delay.set(delay_sec);
        Ok(())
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
        self.observed_paused.set(true);
        Ok(())
    }

    /// Pauses and steps backward by 1 frame.
    pub fn frame_step_back(&self) -> Result<()> {
        self.mpv
            .command("frame-back-step", &[])
            .context("Failed to step backward one frame")?;
        self.last_known_paused.set(true);
        self.observed_paused.set(true);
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

    #[test]
    fn test_get_track_snapshot_ttl_refresh_does_not_reborrow_refcell() {
        let player = EmbeddedPlayer::new().expect("libmpv should initialize in test");
        let (tracks1, rev1) = player.get_track_snapshot();
        assert!(tracks1.is_empty());

        // Simulate expired TTL with clean cache flag so the fast-path timestamp refresh executes.
        *player.cached_tracks.borrow_mut() =
            Some((Arc::new(Vec::new()), Instant::now() - Duration::from_secs(1)));
        player.track_cache_dirty.set(false);

        let (tracks2, rev2) = player.get_track_snapshot();
        assert!(tracks2.is_empty());
        assert_eq!(rev1, rev2);
    }

    #[test]
    fn test_seek_coalescer_dedups_identical_keyframe_scrub_commit() {
        let mut c = SeekCoalescer::default();
        let t0 = Instant::now();

        c.queue_scrub(30.0);
        let (id1, _, prec) = c.take_ready_scrub(t0, false).unwrap();
        assert_eq!(prec, SeekPrecision::Keyframes);

        // Identical keyframe target right after scrub -> skip duplicate seek
        assert!(c.should_skip_scrub_commit(30.005, SeekPrecision::Keyframes, t0 + Duration::from_millis(20)));
        // Exact precision never skipped (still refines to exact frame)
        assert!(!c.should_skip_scrub_commit(30.005, SeekPrecision::Exact, t0 + Duration::from_millis(20)));
        // Different target is not skipped
        assert!(!c.should_skip_scrub_commit(35.0, SeekPrecision::Keyframes, t0 + Duration::from_millis(20)));
        // After window expires, same target is no longer skipped
        assert!(!c.should_skip_scrub_commit(30.005, SeekPrecision::Keyframes, t0 + SCRUB_COMMIT_DEDUP_WINDOW));

        // Seeking finished clears replied in_flight immediately
        c.on_command_reply(id1, true);
        c.on_seeking_finished();
        c.queue_scrub(40.0);
        assert!(c.take_ready_scrub(t0 + Duration::from_millis(40), false).is_some());
    }
}
