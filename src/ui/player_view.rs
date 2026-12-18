use crate::config::{AppConfig, AspectRatioMode};
use crate::embedded_player::{EmbeddedPlayer, MediaTrack, PlayerSnapshot};
use crate::intiface::IntifaceState;
use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use crate::ui::calibration_drawer::{CalibrationInspector, RightDrawerTab};
use crate::ui::debug_console::{log, LogLevel, LogSubsystem};
use crate::ui::osd::OsdController;
use crate::ui::timeline::{format_time, TimelineAction, TimelineWidget};
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

thread_local! {
    static WAKE_GL_AREA: RefCell<Option<glib::WeakRef<gtk4::GLArea>>> = const { RefCell::new(None) };
}

/// Actions emitted by [`PlayerView`] to the central window controller.
#[derive(Debug, Clone)]
pub enum PlayerEvent {
    BackToLibrary,
    TogglePause,
    PrevTrack,
    NextTrack,
    SeekRelative(f64),
    ScrubStarted(f64),
    ScrubMoved(f64),
    ScrubEnded(f64),
    ScrubCancelled,
    SetVolume(f64),
    ToggleMute,
    SetSpeed(f64),
    ToggleFullscreen,
    CycleAspectRatio,
    SetAspectRatio(AspectRatioMode),
    SelectAudioTrack(i64),
    SelectSubtitleTrack(i64),
    DisableSubtitles,
    SetAudioDelay(f64),
    SetSubtitleDelay(f64),
    LoadExternalSubtitle,
    FrameStepForward,
    FrameStepBack,
    TakeScreenshot,
    CycleRepeatMode,
    ToggleShuffle,
    OpenAiDialog,
    OpenCommandPalette,
    OpenSettings,
    TogglePanic,
    ToggleOrgasm,
}

type PlayerCallback = Rc<RefCell<Option<Box<dyn Fn(PlayerEvent)>>>>;

/// Minimal Floating OSD + Full-Bleed Cinema Stage + Slide-Over Inspector (`AdwOverlaySplitView`).
pub struct PlayerView {
    split_view: adw::OverlaySplitView,
    stage_overlay: gtk4::Overlay,
    gl_area: gtk4::GLArea,
    gl_error_banner: adw::Banner,
    buffering_spinner: adw::Spinner,
    hud_revealer: gtk4::Revealer,
    hud_label: gtk4::Label,

    // Top Auto-Hiding Bar
    top_revealer: gtk4::Revealer,
    top_motion: gtk4::EventControllerMotion,
    title_label: gtk4::Label,
    script_pill: gtk4::Box,
    intiface_dot: gtk4::Label,
    orgasm_btn: gtk4::ToggleButton,
    panic_chip_btn: gtk4::Button,
    orgasm_chip_btn: gtk4::Button,
    haptic_mute_chip: gtk4::Box,

    // Bottom Auto-Hiding OSD Capsule
    bottom_revealer: gtk4::Revealer,
    bottom_motion: gtk4::EventControllerMotion,
    timeline: Rc<TimelineWidget>,
    play_btn: gtk4::Button,
    time_label: gtk4::Label,
    mute_btn: gtk4::Button,
    volume_scale: gtk4::Scale,
    speed_btn: gtk4::MenuButton,
    tracks_btn: gtk4::MenuButton,
    tracks_popover: RefCell<Option<gtk4::Popover>>,
    fullscreen_btn: gtk4::Button,

    // Inside Playback & Tracks Popover
    audio_tracks_box: gtk4::Box,
    sub_tracks_box: gtk4::Box,
    audio_delay_label: gtk4::Label,
    sub_delay_label: gtk4::Label,
    repeat_item_btn: gtk4::Button,
    shuffle_item_btn: gtk4::ToggleButton,

    inspector: Rc<CalibrationInspector>,
    osd: RefCell<OsdController>,
    context_menu_open: Rc<Cell<bool>>,
    sync_guard: Rc<Cell<bool>>,
    on_event: PlayerCallback,

    current_pos_secs: Cell<f64>,
    current_dur_secs: Cell<f64>,
    last_tracks_rev: Cell<Option<u64>>,
    last_delays: Cell<(f64, f64)>,
    last_cursor_hidden: Cell<bool>,
    last_title: RefCell<String>,
    last_script_sig: RefCell<(bool, Option<String>)>,
    last_panic: Cell<Option<bool>>,
    last_orgasm: Cell<Option<bool>>,
    last_haptic_muted: Cell<Option<bool>>,
    last_intiface_sig: Cell<Option<(bool, usize)>>,
    last_paused: Cell<Option<bool>>,
    last_time_secs: Cell<Option<(u64, u64)>>,
    last_mute_icon: Cell<&'static str>,
    last_speed_q: Cell<Option<i64>>,
    last_fullscreen: Cell<Option<bool>>,
    last_repeat_text: Cell<&'static str>,
    last_buffering: Cell<Option<bool>>,
}

impl PlayerView {
    pub fn new(
        initial_cfg: &AppConfig,
        embedded_player: Rc<RefCell<Option<EmbeddedPlayer>>>,
        thumbnails: Arc<ThumbnailManager>,
        inspector: Rc<CalibrationInspector>,
    ) -> Rc<Self> {
        let sync_guard = Rc::new(Cell::new(false));
        let on_event: PlayerCallback = Rc::new(RefCell::new(None));
        let fbo_size = Rc::new(Cell::new((1280, 720)));
        let has_resized = Rc::new(Cell::new(false));
        let context_menu_open = Rc::new(Cell::new(false));

        // ===== FULL-BLEED OPENGL STAGE =====
        let stage_overlay = gtk4::Overlay::new();
        stage_overlay.add_css_class("video-stage");
        stage_overlay.set_hexpand(true);
        stage_overlay.set_vexpand(true);

        let gl_area = gtk4::GLArea::builder()
            .hexpand(true)
            .vexpand(true)
            .auto_render(true)
            .build();
        gl_area.set_allowed_apis(gdk::GLAPI::GL | gdk::GLAPI::GLES);

        WAKE_GL_AREA.with(|cell| {
            *cell.borrow_mut() = Some(gl_area.downgrade());
        });

        let gl_error_banner = adw::Banner::builder()
            .title("OpenGL video output error")
            .button_label("Diagnostics")
            .revealed(false)
            .build();
        let banner_weak = gl_error_banner.downgrade();

        {
            let emp = embedded_player.clone();
            let sz = fbo_size.clone();
            let resized = has_resized.clone();
            let bw = banner_weak.clone();
            gl_area.connect_realize(move |area| {
                area.make_current();
                if let Some(err) = area.error() {
                    let msg = format!("GtkGLArea realize error: {err}");
                    eprintln!("{msg}");
                    log(LogSubsystem::Mpv, LogLevel::Error, msg.clone());
                    if let Some(b) = bw.upgrade() {
                        b.set_title(&msg);
                        b.set_revealed(true);
                    }
                    return;
                }
                if !resized.get() && area.width() > 0 && area.height() > 0 {
                    let scale = area.scale_factor().max(1);
                    sz.set((
                        (area.width() * scale).max(1),
                        (area.height() * scale).max(1),
                    ));
                }

                if let Some(ref mut player) = *emp.borrow_mut() {
                    if let Err(e) = player.init_gl() {
                        let msg = format!("Failed to initialize libmpv OpenGL context: {e}");
                        eprintln!("{msg}");
                        log(LogSubsystem::Mpv, LogLevel::Error, msg.clone());
                        if let Some(b) = bw.upgrade() {
                            b.set_title(&msg);
                            b.set_revealed(true);
                        }
                        return;
                    }
                    if let Some(b) = bw.upgrade() {
                        b.set_revealed(false);
                    }
                    let queued = Arc::new(AtomicBool::new(false));
                    player.set_wakeup_callback(move || {
                        if !queued.swap(true, Ordering::AcqRel) {
                            let q_in = queued.clone();
                            glib::MainContext::default().invoke(move || {
                                q_in.store(false, Ordering::Release);
                                WAKE_GL_AREA.with(|cell| {
                                    if let Some(w) = &*cell.borrow() {
                                        if let Some(gl_w) = w.upgrade() {
                                            gl_w.queue_render();
                                        }
                                    }
                                });
                            });
                        }
                    });
                    area.queue_render();
                }
            });
        }

        {
            let sz = fbo_size.clone();
            let resized = has_resized.clone();
            gl_area.connect_resize(move |_, w, h| {
                resized.set(true);
                sz.set((w.max(1), h.max(1)));
            });
        }

        {
            let emp = embedded_player.clone();
            let sz = fbo_size.clone();
            let resized = has_resized.clone();
            let logged_render_err = Cell::new(false);
            let bw = banner_weak;
            gl_area.connect_render(move |area, _gl_ctx| {
                if let Ok(mut guard) = emp.try_borrow_mut() {
                    if let Some(ref mut player) = *guard {
                        let (w, h) = if resized.get() {
                            sz.get()
                        } else {
                            let scale = area.scale_factor().max(1);
                            ((area.width() * scale).max(1), (area.height() * scale).max(1))
                        };
                        if let Err(e) = player.render_into_current_fbo(w, h) {
                            if !logged_render_err.replace(true) {
                                let msg = format!("libmpv OpenGL render failed: {e}");
                                eprintln!("{msg}");
                                log(LogSubsystem::Mpv, LogLevel::Error, msg.clone());
                                if let Some(b) = bw.upgrade() {
                                    b.set_title(&msg);
                                    b.set_revealed(true);
                                }
                            }
                        } else if logged_render_err.replace(false) {
                            if let Some(b) = bw.upgrade() {
                                b.set_revealed(false);
                            }
                        }
                    }
                }
                glib::Propagation::Stop
            });
        }

        {
            let emp = embedded_player.clone();
            gl_area.connect_unrealize(move |area| {
                area.make_current();
                if let Some(ref mut player) = *emp.borrow_mut() {
                    player.deinit_gl();
                }
            });
        }

        stage_overlay.set_child(Some(&gl_area));

        let banner_wrap = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Start)
            .margin_top(58)
            .build();
        banner_wrap.append(&gl_error_banner);
        stage_overlay.add_overlay(&banner_wrap);

        // Center Buffering Spinner
        let buffering_spinner = adw::Spinner::builder()
            .width_request(44)
            .height_request(44)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .visible(false)
            .can_target(false)
            .build();
        stage_overlay.add_overlay(&buffering_spinner);

        // Top-Center Transient HUD Pill
        let hud_label = gtk4::Label::builder().label("").build();
        hud_label.add_css_class("osd-hud-pill");
        hud_label.add_css_class("numeric-tabular");
        let hud_revealer = gtk4::Revealer::builder()
            .child(&hud_label)
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .transition_duration(150)
            .reveal_child(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Start)
            .margin_top(68)
            .can_target(false)
            .build();
        stage_overlay.add_overlay(&hud_revealer);

        // ===== TOP FLOATING TRANSLUCENT BAR =====
        let top_bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .hexpand(true)
            .build();
        top_bar.add_css_class("osd-top-bar");

        let back_btn = gtk4::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Back to Library (Esc)")
            .build();
        back_btn.add_css_class("circular");
        back_btn.add_css_class("flat");

        let title_label = gtk4::Label::builder()
            .label("No Media Loaded")
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .hexpand(false)
            .build();
        title_label.add_css_class("title-4");

        let script_pill = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        script_pill.add_css_class("badge-pill");
        script_pill.add_css_class("badge-script");
        script_pill.append(&gtk4::Image::from_icon_name("funsync-script-symbolic"));
        script_pill.append(&gtk4::Label::new(Some("SYNC")));

        let spacer = gtk4::Box::builder().hexpand(true).build();

        let panic_chip_btn =
            crate::ui::theme::icon_label_button("funsync-panic-symbolic", "PANIC ACTIVE");
        panic_chip_btn.set_tooltip_text(Some("Click or Shift+Esc / X to resume"));
        panic_chip_btn.set_visible(false);
        panic_chip_btn.set_halign(gtk4::Align::End);
        panic_chip_btn.set_valign(gtk4::Align::Start);
        panic_chip_btn.set_margin_top(78);
        panic_chip_btn.set_margin_end(22);
        panic_chip_btn.add_css_class("panic-active-button");

        let orgasm_chip_btn =
            crate::ui::theme::icon_label_button("funsync-haptic-symbolic", "ORGASM MAX");
        orgasm_chip_btn.set_tooltip_text(Some("Orgasm Mode active — click to stop"));
        orgasm_chip_btn.set_visible(false);
        orgasm_chip_btn.set_halign(gtk4::Align::End);
        orgasm_chip_btn.set_valign(gtk4::Align::Start);
        orgasm_chip_btn.set_margin_top(78);
        orgasm_chip_btn.set_margin_end(22);
        orgasm_chip_btn.add_css_class("orgasm-active-button");

        let haptic_mute_chip = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .margin_top(78)
            .margin_end(22)
            .visible(false)
            .can_target(false)
            .build();
        haptic_mute_chip.add_css_class("haptic-mute-pill");
        haptic_mute_chip.append(&gtk4::Image::from_icon_name("audio-volume-muted-symbolic"));
        haptic_mute_chip.append(&gtk4::Label::new(Some("HAPTICS MUTED")));

        let intiface_dot = gtk4::Label::builder()
            .label("• Offline")
            .valign(gtk4::Align::Center)
            .margin_end(4)
            .build();
        intiface_dot.add_css_class("dim-caption");

        let orgasm_btn = gtk4::ToggleButton::builder()
            .valign(gtk4::Align::Center)
            .tooltip_text("Orgasm Mode — Crank all haptics to max")
            .build();
        let orgasm_btn_inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(5)
            .build();
        orgasm_btn_inner.append(&gtk4::Image::from_icon_name("funsync-haptic-symbolic"));
        orgasm_btn_inner.append(&gtk4::Label::new(Some("Orgasm")));
        orgasm_btn.set_child(Some(&orgasm_btn_inner));
        orgasm_btn.add_css_class("orgasm-osd-btn");

        let haptics_btn = gtk4::Button::builder()
            .icon_name("funsync-haptic-symbolic")
            .tooltip_text("Haptics Inspector")
            .build();
        haptics_btn.add_css_class("flat");
        haptics_btn.add_css_class("circular");

        let picture_btn = gtk4::Button::builder()
            .icon_name("preferences-color-symbolic")
            .tooltip_text("Picture & Shaders")
            .build();
        picture_btn.add_css_class("flat");
        picture_btn.add_css_class("circular");

        let queue_btn = gtk4::Button::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text("Playlist Queue (Q)")
            .build();
        queue_btn.add_css_class("flat");
        queue_btn.add_css_class("circular");

        let ai_btn = gtk4::Button::builder()
            .icon_name("funsync-ai-symbolic")
            .tooltip_text("AI Funscript Generator")
            .build();
        ai_btn.add_css_class("flat");
        ai_btn.add_css_class("circular");

        let palette_btn = gtk4::Button::builder()
            .icon_name("edit-find-symbolic")
            .tooltip_text("Command Palette (Ctrl+K)")
            .build();
        palette_btn.add_css_class("flat");
        palette_btn.add_css_class("circular");

        let settings_btn = gtk4::Button::builder()
            .icon_name("preferences-system-symbolic")
            .tooltip_text("Preferences (Ctrl+,)")
            .build();
        settings_btn.add_css_class("flat");
        settings_btn.add_css_class("circular");

        top_bar.append(&back_btn);
        top_bar.append(&title_label);
        top_bar.append(&script_pill);
        top_bar.append(&spacer);
        top_bar.append(&intiface_dot);
        top_bar.append(&orgasm_btn);
        top_bar.append(&haptics_btn);
        top_bar.append(&picture_btn);
        top_bar.append(&queue_btn);
        top_bar.append(&ai_btn);
        top_bar.append(&palette_btn);
        top_bar.append(&settings_btn);

        let top_revealer = gtk4::Revealer::builder()
            .child(&top_bar)
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .transition_duration(200)
            .reveal_child(true)
            .valign(gtk4::Align::Start)
            .hexpand(true)
            .build();
        let top_motion = gtk4::EventControllerMotion::new();
        top_bar.add_controller(top_motion.clone());
        stage_overlay.add_overlay(&top_revealer);
        // Keep Emergency Panic, Orgasm Mode & Haptic Mute pills permanently visible above stage even when top OSD hides
        stage_overlay.add_overlay(&panic_chip_btn);
        stage_overlay.add_overlay(&orgasm_chip_btn);
        stage_overlay.add_overlay(&haptic_mute_chip);

        // ===== BOTTOM FLOATING OSD CAPSULE =====
        let capsule = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .build();
        capsule.add_css_class("osd-capsule");

        let timeline = TimelineWidget::new(thumbnails);
        capsule.append(timeline.widget());

        let controls_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();

        let prev_btn = gtk4::Button::builder()
            .icon_name("media-skip-backward-symbolic")
            .tooltip_text("Previous Track (P / Mouse Back)")
            .build();
        prev_btn.add_css_class("flat");
        prev_btn.add_css_class("circular");

        let play_btn = gtk4::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Play / Pause (Space)")
            .build();
        play_btn.add_css_class("circular");
        play_btn.add_css_class("suggested-action");

        let next_btn = gtk4::Button::builder()
            .icon_name("media-skip-forward-symbolic")
            .tooltip_text("Next Track (N / Mouse Forward)")
            .build();
        next_btn.add_css_class("flat");
        next_btn.add_css_class("circular");

        let time_label = gtk4::Label::builder()
            .label("0:00 / 0:00")
            .margin_start(6)
            .build();
        time_label.add_css_class("numeric-tabular");
        time_label.add_css_class("caption-heading");

        let bottom_spacer = gtk4::Box::builder().hexpand(true).build();

        let mute_btn = gtk4::Button::builder()
            .icon_name("audio-volume-high-symbolic")
            .tooltip_text("Mute (M)")
            .build();
        mute_btn.add_css_class("flat");
        mute_btn.add_css_class("circular");

        let volume_scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 2.0);
        volume_scale.set_value(initial_cfg.volume);
        volume_scale.set_width_request(92);
        volume_scale.set_draw_value(false);
        volume_scale.set_tooltip_text(Some("Volume"));

        // Speed Popover MenuButton
        let speed_btn = gtk4::MenuButton::builder()
            .label("1.0×")
            .tooltip_text("Playback Speed")
            .build();
        speed_btn.add_css_class("flat");
        speed_btn.add_css_class("numeric-tabular");

        // Unified Playback & Tracks Popover MenuButton
        let tracks_btn = gtk4::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Playback, Audio, Subtitles & Tools")
            .build();
        tracks_btn.add_css_class("flat");
        tracks_btn.add_css_class("circular");

        let fullscreen_btn = gtk4::Button::builder()
            .icon_name("view-fullscreen-symbolic")
            .tooltip_text("Toggle Fullscreen (F)")
            .build();
        fullscreen_btn.add_css_class("flat");
        fullscreen_btn.add_css_class("circular");

        let inspector_toggle_btn = gtk4::Button::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("Toggle Haptics / Picture / Queue Inspector")
            .build();
        inspector_toggle_btn.add_css_class("flat");
        inspector_toggle_btn.add_css_class("circular");

        controls_row.append(&prev_btn);
        controls_row.append(&play_btn);
        controls_row.append(&next_btn);
        controls_row.append(&time_label);
        controls_row.append(&bottom_spacer);
        controls_row.append(&mute_btn);
        controls_row.append(&volume_scale);
        controls_row.append(&speed_btn);
        controls_row.append(&tracks_btn);
        controls_row.append(&fullscreen_btn);
        controls_row.append(&inspector_toggle_btn);
        capsule.append(&controls_row);

        let bottom_revealer = gtk4::Revealer::builder()
            .child(&capsule)
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .transition_duration(200)
            .reveal_child(true)
            .valign(gtk4::Align::End)
            .halign(gtk4::Align::Fill)
            .margin_start(22)
            .margin_end(22)
            .margin_bottom(18)
            .build();
        let bottom_motion = gtk4::EventControllerMotion::new();
        capsule.add_controller(bottom_motion.clone());
        stage_overlay.add_overlay(&bottom_revealer);

        // ===== OVERLAY SPLIT VIEW (STAGE + SLIDE-OVER INSPECTOR) =====
        let split_view = adw::OverlaySplitView::builder()
            .content(&stage_overlay)
            .sidebar(inspector.widget())
            .sidebar_position(gtk4::PackType::End)
            .collapsed(true)
            .show_sidebar(false)
            .enable_show_gesture(false)
            .enable_hide_gesture(true)
            .max_sidebar_width(390.0)
            .min_sidebar_width(340.0)
            .build();

        // Playback & Tracks Popover containers
        let audio_tracks_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .build();
        let sub_tracks_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .build();
        let audio_delay_label = gtk4::Label::builder().label("0 ms").build();
        audio_delay_label.add_css_class("numeric-tabular");
        let sub_delay_label = gtk4::Label::builder().label("0 ms").build();
        sub_delay_label.add_css_class("numeric-tabular");
        let repeat_item_btn = gtk4::Button::builder().label("Repeat: All").build();
        repeat_item_btn.add_css_class("flat");
        let shuffle_item_btn = gtk4::ToggleButton::builder().label("Shuffle").build();

        let view = Rc::new(Self {
            split_view,
            stage_overlay,
            gl_area,
            gl_error_banner,
            buffering_spinner,
            hud_revealer,
            hud_label,
            top_revealer,
            top_motion,
            title_label,
            script_pill,
            intiface_dot,
            orgasm_btn,
            panic_chip_btn,
            orgasm_chip_btn,
            haptic_mute_chip,
            bottom_revealer,
            bottom_motion,
            timeline,
            play_btn,
            time_label,
            mute_btn,
            volume_scale,
            speed_btn,
            tracks_btn,
            tracks_popover: RefCell::new(None),
            fullscreen_btn,
            audio_tracks_box,
            sub_tracks_box,
            audio_delay_label,
            sub_delay_label,
            repeat_item_btn,
            shuffle_item_btn,
            inspector,
            osd: RefCell::new(
                OsdController::new().with_auto_hide(initial_cfg.osd_auto_hide_secs),
            ),
            context_menu_open,
            sync_guard,
            on_event,
            current_pos_secs: Cell::new(0.0),
            current_dur_secs: Cell::new(0.0),
            last_tracks_rev: Cell::new(None),
            last_delays: Cell::new((0.0, 0.0)),
            last_cursor_hidden: Cell::new(false),
            last_title: RefCell::new(String::new()),
            last_script_sig: RefCell::new((false, None)),
            last_panic: Cell::new(None),
            last_orgasm: Cell::new(None),
            last_haptic_muted: Cell::new(None),
            last_intiface_sig: Cell::new(None),
            last_paused: Cell::new(None),
            last_time_secs: Cell::new(None),
            last_mute_icon: Cell::new(""),
            last_speed_q: Cell::new(None),
            last_fullscreen: Cell::new(None),
            last_repeat_text: Cell::new(""),
            last_buffering: Cell::new(None),
        });

        view.setup_speed_popover();
        view.setup_tracks_popover();
        view.wire_signals(
            back_btn,
            prev_btn,
            next_btn,
            haptics_btn,
            picture_btn,
            queue_btn,
            ai_btn,
            palette_btn,
            settings_btn,
            inspector_toggle_btn,
        );
        view.setup_stage_gestures();
        let w_unmap = Rc::downgrade(&view);
        view.split_view.connect_unmap(move |_| {
            if let Some(this) = w_unmap.upgrade() {
                this.reset_pointer_state();
            }
        });
        view
    }

    pub fn refresh_timeline_hover(&self, thumbnails: &ThumbnailManager) {
        self.timeline.refresh_hover_preview(thumbnails);
    }

    pub fn widget(&self) -> &adw::OverlaySplitView {
        &self.split_view
    }

    pub fn connect_event<F>(&self, cb: F)
    where
        F: Fn(PlayerEvent) + 'static,
    {
        *self.on_event.borrow_mut() = Some(Box::new(cb));
    }

    pub fn show_hud(&self, message: impl Into<String>) {
        let msg = message.into();
        self.osd.borrow_mut().show_hud(msg.clone());
        self.hud_label.set_text(&msg);
        self.hud_revealer.set_reveal_child(true);
    }

    pub fn record_activity(&self) {
        self.osd.borrow_mut().record_activity();
    }

    pub fn reset_pointer_state(&self) {
        self.osd.borrow_mut().reset_pointer_state();
        self.context_menu_open.set(false);
        if self.last_cursor_hidden.replace(false) {
            self.stage_overlay.set_cursor_from_name(None);
            self.gl_area.set_cursor_from_name(None);
        }
    }

    pub fn open_inspector_tab(&self, tab: RightDrawerTab) {
        if self.split_view.shows_sidebar() && self.inspector.active_tab() == tab {
            self.split_view.set_show_sidebar(false);
        } else {
            self.inspector.set_tab(tab);
            self.split_view.set_show_sidebar(true);
        }
    }

    pub fn close_inspector(&self) {
        self.split_view.set_show_sidebar(false);
    }

    pub fn is_inspector_open(&self) -> bool {
        self.split_view.shows_sidebar()
    }

    pub fn queue_gl_render(&self) {
        self.gl_area.queue_render();
    }

    pub fn gl_area(&self) -> &gtk4::GLArea {
        &self.gl_area
    }

    pub fn gl_error_banner_revealed(&self) -> bool {
        self.gl_error_banner.is_revealed()
    }

    pub fn title_text(&self) -> String {
        self.title_label.text().to_string()
    }

    pub fn time_text(&self) -> String {
        self.time_label.text().to_string()
    }

    pub fn script_pill_visible(&self) -> bool {
        self.script_pill.is_visible()
    }

    pub fn intiface_dot_text(&self) -> String {
        self.intiface_dot.text().to_string()
    }

    pub fn panic_chip_btn(&self) -> &gtk4::Button {
        &self.panic_chip_btn
    }

    pub fn panic_chip_visible(&self) -> bool {
        self.panic_chip_btn.is_visible()
    }

    pub fn haptic_mute_chip_visible(&self) -> bool {
        self.haptic_mute_chip.is_visible()
    }

    pub fn orgasm_btn(&self) -> &gtk4::ToggleButton {
        &self.orgasm_btn
    }

    pub fn orgasm_chip_visible(&self) -> bool {
        self.orgasm_chip_btn.is_visible()
    }

    pub fn hud_text(&self) -> String {
        self.hud_label.text().to_string()
    }

    pub fn hud_revealed(&self) -> bool {
        self.hud_revealer.reveals_child()
    }

    pub fn top_osd_revealed(&self) -> bool {
        self.top_revealer.reveals_child()
    }

    pub fn bottom_osd_revealed(&self) -> bool {
        self.bottom_revealer.reveals_child()
    }

    pub fn play_btn(&self) -> &gtk4::Button {
        &self.play_btn
    }

    pub fn fullscreen_btn(&self) -> &gtk4::Button {
        &self.fullscreen_btn
    }

    pub fn mute_btn(&self) -> &gtk4::Button {
        &self.mute_btn
    }

    pub fn volume_scale(&self) -> &gtk4::Scale {
        &self.volume_scale
    }

    pub fn speed_btn(&self) -> &gtk4::MenuButton {
        &self.speed_btn
    }

    pub fn tracks_btn(&self) -> &gtk4::MenuButton {
        &self.tracks_btn
    }

    pub fn timeline(&self) -> &Rc<TimelineWidget> {
        &self.timeline
    }

    pub fn audio_delay_text(&self) -> String {
        self.audio_delay_label.text().to_string()
    }

    pub fn sub_delay_text(&self) -> String {
        self.sub_delay_label.text().to_string()
    }

    pub fn repeat_item_btn(&self) -> &gtk4::Button {
        &self.repeat_item_btn
    }

    pub fn shuffle_item_btn(&self) -> &gtk4::ToggleButton {
        &self.shuffle_item_btn
    }

    pub fn audio_tracks_box(&self) -> &gtk4::Box {
        &self.audio_tracks_box
    }

    pub fn sub_tracks_box(&self) -> &gtk4::Box {
        &self.sub_tracks_box
    }

    fn emit(&self, ev: PlayerEvent) {
        if self.sync_guard.get() {
            return;
        }
        if let Some(ref cb) = *self.on_event.borrow() {
            cb(ev);
        }
    }

    fn setup_speed_popover(self: &Rc<Self>) {
        let vbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(4)
            .margin_start(8)
            .margin_end(8)
            .margin_top(8)
            .margin_bottom(8)
            .build();
        let pop = gtk4::Popover::builder().child(&vbox).build();
        for spd in [0.5_f64, 0.75, 1.0, 1.25, 1.5, 2.0] {
            let label = if (spd - 1.0).abs() < 0.01 {
                "1.00× (Reset)".to_string()
            } else {
                format!("{spd:.2}×")
            };
            let btn = gtk4::Button::builder().label(label).build();
            btn.add_css_class("flat");
            let p = pop.clone();
            let weak = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = weak.upgrade() {
                    this.emit(PlayerEvent::SetSpeed(spd));
                }
            });
            vbox.append(&btn);
        }
        let weak = Rc::downgrade(self);
        pop.connect_visible_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.record_activity();
            }
        });
        self.speed_btn.set_popover(Some(&pop));
    }

    fn setup_tracks_popover(self: &Rc<Self>) {
        let scroll = gtk4::ScrolledWindow::builder()
            .max_content_height(460)
            .min_content_width(290)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        let vbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(10)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();

        // Quick playback tools row (Frame Step, Screenshot, Repeat, Shuffle)
        let tools_lbl = gtk4::Label::builder()
            .label("PLAYBACK TOOLS")
            .halign(gtk4::Align::Start)
            .build();
        tools_lbl.add_css_class("dim-caption");
        tools_lbl.add_css_class("caption-heading");
        vbox.append(&tools_lbl);

        let step_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let step_back_btn = gtk4::Button::builder().label("-1 Frame (,)").hexpand(true).build();
        let step_fwd_btn = gtk4::Button::builder().label("+1 Frame (.)").hexpand(true).build();
        let shot_btn = gtk4::Button::builder()
            .icon_name("camera-photo-symbolic")
            .tooltip_text("Capture Screenshot (S)")
            .build();
        step_row.append(&step_back_btn);
        step_row.append(&step_fwd_btn);
        step_row.append(&shot_btn);
        vbox.append(&step_row);

        let mode_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        self.repeat_item_btn.set_hexpand(true);
        self.shuffle_item_btn.set_hexpand(true);
        mode_row.append(&self.repeat_item_btn);
        mode_row.append(&self.shuffle_item_btn);
        vbox.append(&mode_row);

        vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // Audio Delay
        let a_lbl = gtk4::Label::builder()
            .label("AUDIO TRACKS & SYNC")
            .halign(gtk4::Align::Start)
            .build();
        a_lbl.add_css_class("dim-caption");
        a_lbl.add_css_class("caption-heading");
        vbox.append(&a_lbl);
        vbox.append(&self.audio_tracks_box);

        let a_delay_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .build();
        a_delay_row.append(&gtk4::Label::builder().label("Audio Delay").hexpand(true).halign(gtk4::Align::Start).build());
        let a_minus = gtk4::Button::with_label("-50ms");
        a_minus.add_css_class("flat");
        let a_reset = gtk4::Button::builder()
            .child(&self.audio_delay_label)
            .tooltip_text("Click to reset audio delay to 0 ms")
            .build();
        a_reset.add_css_class("flat");
        let a_plus = gtk4::Button::with_label("+50ms");
        a_plus.add_css_class("flat");
        a_delay_row.append(&a_minus);
        a_delay_row.append(&a_reset);
        a_delay_row.append(&a_plus);
        vbox.append(&a_delay_row);

        vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // Subtitles & Delay
        let s_hdr = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let s_lbl = gtk4::Label::builder()
            .label("SUBTITLES")
            .halign(gtk4::Align::Start)
            .hexpand(true)
            .build();
        s_lbl.add_css_class("dim-caption");
        s_lbl.add_css_class("caption-heading");
        let load_sub_btn = gtk4::Button::builder().label("Load .srt…").build();
        load_sub_btn.add_css_class("flat");
        s_hdr.append(&s_lbl);
        s_hdr.append(&load_sub_btn);
        vbox.append(&s_hdr);
        vbox.append(&self.sub_tracks_box);

        let s_delay_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .build();
        s_delay_row.append(&gtk4::Label::builder().label("Subtitle Delay").hexpand(true).halign(gtk4::Align::Start).build());
        let s_minus = gtk4::Button::with_label("-100ms");
        s_minus.add_css_class("flat");
        let s_reset = gtk4::Button::builder()
            .child(&self.sub_delay_label)
            .tooltip_text("Click to reset subtitle delay to 0 ms")
            .build();
        s_reset.add_css_class("flat");
        let s_plus = gtk4::Button::with_label("+100ms");
        s_plus.add_css_class("flat");
        s_delay_row.append(&s_minus);
        s_delay_row.append(&s_reset);
        s_delay_row.append(&s_plus);
        vbox.append(&s_delay_row);

        scroll.set_child(Some(&vbox));
        let pop = gtk4::Popover::builder().child(&scroll).build();

        let weak = Rc::downgrade(self);
        pop.connect_visible_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.record_activity();
            }
        });
        self.tracks_btn.set_popover(Some(&pop));
        *self.tracks_popover.borrow_mut() = Some(pop);

        let bind_click = |btn: &gtk4::Button, ev: PlayerEvent| {
            let w = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(this) = w.upgrade() {
                    this.emit(ev.clone());
                }
            });
        };
        bind_click(&step_back_btn, PlayerEvent::FrameStepBack);
        bind_click(&step_fwd_btn, PlayerEvent::FrameStepForward);
        bind_click(&shot_btn, PlayerEvent::TakeScreenshot);
        bind_click(&self.repeat_item_btn, PlayerEvent::CycleRepeatMode);
        bind_click(&load_sub_btn, PlayerEvent::LoadExternalSubtitle);

        let w = Rc::downgrade(self);
        self.shuffle_item_btn.connect_toggled(move |_| {
            if let Some(this) = w.upgrade() {
                this.emit(PlayerEvent::ToggleShuffle);
            }
        });

        let apply_audio_delay = |delta_opt: Option<f64>| {
            let w = Rc::downgrade(self);
            move |_: &gtk4::Button| {
                if let Some(this) = w.upgrade() {
                    let (cur_a, cur_s) = this.last_delays.get();
                    let next = match delta_opt {
                        Some(d) => ((cur_a + d) * 1000.0).round() / 1000.0,
                        None => 0.0,
                    };
                    this.last_delays.set((next, cur_s));
                    this.audio_delay_label
                        .set_text(&format!("{:+.0} ms", next * 1000.0));
                    this.emit(PlayerEvent::SetAudioDelay(next));
                }
            }
        };
        a_minus.connect_clicked(apply_audio_delay(Some(-0.05)));
        a_plus.connect_clicked(apply_audio_delay(Some(0.05)));
        a_reset.connect_clicked(apply_audio_delay(None));

        let apply_sub_delay = |delta_opt: Option<f64>| {
            let w = Rc::downgrade(self);
            move |_: &gtk4::Button| {
                if let Some(this) = w.upgrade() {
                    let (cur_a, cur_s) = this.last_delays.get();
                    let next = match delta_opt {
                        Some(d) => ((cur_s + d) * 1000.0).round() / 1000.0,
                        None => 0.0,
                    };
                    this.last_delays.set((cur_a, next));
                    this.sub_delay_label
                        .set_text(&format!("{:+.0} ms", next * 1000.0));
                    this.emit(PlayerEvent::SetSubtitleDelay(next));
                }
            }
        };
        s_minus.connect_clicked(apply_sub_delay(Some(-0.1)));
        s_plus.connect_clicked(apply_sub_delay(Some(0.1)));
        s_reset.connect_clicked(apply_sub_delay(None));
    }

    #[allow(clippy::too_many_arguments)]
    fn wire_signals(
        self: &Rc<Self>,
        back_btn: gtk4::Button,
        prev_btn: gtk4::Button,
        next_btn: gtk4::Button,
        haptics_btn: gtk4::Button,
        picture_btn: gtk4::Button,
        queue_btn: gtk4::Button,
        ai_btn: gtk4::Button,
        palette_btn: gtk4::Button,
        settings_btn: gtk4::Button,
        inspector_toggle_btn: gtk4::Button,
    ) {
        let bind_simple = |btn: &gtk4::Button, ev: PlayerEvent| {
            let w = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(this) = w.upgrade() {
                    this.record_activity();
                    this.emit(ev.clone());
                }
            });
        };

        let w = Rc::downgrade(self);
        self.gl_error_banner.connect_button_clicked(move |b| {
            b.set_revealed(false);
            if let Some(this) = w.upgrade() {
                this.emit(PlayerEvent::OpenSettings);
            }
        });

        bind_simple(&back_btn, PlayerEvent::BackToLibrary);
        bind_simple(&self.play_btn, PlayerEvent::TogglePause);
        bind_simple(&prev_btn, PlayerEvent::PrevTrack);
        bind_simple(&next_btn, PlayerEvent::NextTrack);
        bind_simple(&self.mute_btn, PlayerEvent::ToggleMute);
        bind_simple(&self.fullscreen_btn, PlayerEvent::ToggleFullscreen);
        bind_simple(&ai_btn, PlayerEvent::OpenAiDialog);
        bind_simple(&palette_btn, PlayerEvent::OpenCommandPalette);
        bind_simple(&settings_btn, PlayerEvent::OpenSettings);
        bind_simple(&self.panic_chip_btn, PlayerEvent::TogglePanic);
        bind_simple(&self.orgasm_chip_btn, PlayerEvent::ToggleOrgasm);

        let w = Rc::downgrade(self);
        self.orgasm_btn.connect_toggled(move |_| {
            if let Some(this) = w.upgrade() {
                this.record_activity();
                this.emit(PlayerEvent::ToggleOrgasm);
            }
        });

        let w = Rc::downgrade(self);
        haptics_btn.connect_clicked(move |_| {
            if let Some(this) = w.upgrade() {
                this.open_inspector_tab(RightDrawerTab::Haptics);
            }
        });
        let w = Rc::downgrade(self);
        picture_btn.connect_clicked(move |_| {
            if let Some(this) = w.upgrade() {
                this.open_inspector_tab(RightDrawerTab::Picture);
            }
        });
        let w = Rc::downgrade(self);
        queue_btn.connect_clicked(move |_| {
            if let Some(this) = w.upgrade() {
                this.open_inspector_tab(RightDrawerTab::Queue);
            }
        });
        let w = Rc::downgrade(self);
        inspector_toggle_btn.connect_clicked(move |_| {
            if let Some(this) = w.upgrade() {
                let open = this.split_view.shows_sidebar();
                this.split_view.set_show_sidebar(!open);
            }
        });

        let w = Rc::downgrade(self);
        self.volume_scale.connect_value_changed(move |s| {
            if let Some(this) = w.upgrade() {
                if this.sync_guard.get() {
                    return;
                }
                this.record_activity();
                this.emit(PlayerEvent::SetVolume(s.value()));
            }
        });

        let w = Rc::downgrade(self);
        self.timeline.connect_action(move |act| {
            if let Some(this) = w.upgrade() {
                this.record_activity();
                let dur = this.current_dur_secs.get();
                match act {
                    TimelineAction::ScrubStarted(secs)
                    | TimelineAction::ScrubMoved(secs)
                    | TimelineAction::ScrubEnded(secs) => {
                        let key = (secs.max(0.0).floor() as u64, dur.max(0.0).floor() as u64);
                        if this.last_time_secs.get() != Some(key) {
                            this.last_time_secs.set(Some(key));
                            let txt = format!("{} / {}", format_time(secs), format_time(dur));
                            this.time_label.set_text(&txt);
                        }
                        let ev = match act {
                            TimelineAction::ScrubStarted(s) => PlayerEvent::ScrubStarted(s),
                            TimelineAction::ScrubMoved(s) => PlayerEvent::ScrubMoved(s),
                            TimelineAction::ScrubEnded(s) => PlayerEvent::ScrubEnded(s),
                            _ => unreachable!(),
                        };
                        this.emit(ev);
                    }
                    TimelineAction::ScrubCancelled => {
                        this.emit(PlayerEvent::ScrubCancelled);
                    }
                    TimelineAction::PointerHovering => {}
                }
            }
        });

        // Keep OSD alive when entering or hovering top bar or bottom capsule
        for mot in [&self.top_motion, &self.bottom_motion] {
            let w_enter = Rc::downgrade(self);
            mot.connect_enter(move |_, _, _| {
                if let Some(this) = w_enter.upgrade() {
                    this.record_activity();
                }
            });
        }
    }

    fn setup_stage_gestures(self: &Rc<Self>) {
        // Motion tracking for OSD wake-up attached at stage_overlay root so margins/overlays never drop events
        let motion = gtk4::EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let w = Rc::downgrade(self);
            motion.connect_enter(move |_, x, y| {
                if let Some(this) = w.upgrade() {
                    this.osd.borrow_mut().on_viewport_enter(x, y);
                }
            });
        }
        {
            let w = Rc::downgrade(self);
            motion.connect_motion(move |_, x, y| {
                if let Some(this) = w.upgrade() {
                    this.osd.borrow_mut().on_viewport_motion(x, y);
                }
            });
        }
        {
            let w = Rc::downgrade(self);
            motion.connect_leave(move |_| {
                if let Some(this) = w.upgrade() {
                    this.osd.borrow_mut().on_viewport_leave();
                }
            });
        }
        self.stage_overlay.add_controller(motion);

        // Scroll wheel volume adjustment over video stage
        let scroll =
            gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        let w = Rc::downgrade(self);
        scroll.connect_scroll(move |_, _dx, dy| {
            if let Some(this) = w.upgrade() {
                this.record_activity();
                let delta = -dy * 5.0;
                let next_vol = (this.volume_scale.value() + delta).clamp(0.0, 100.0);
                let prev_guard = this.sync_guard.replace(true);
                this.volume_scale.set_value(next_vol);
                this.sync_guard.set(prev_guard);
                this.emit(PlayerEvent::SetVolume(next_vol));
                this.show_hud(format!("Volume {:.0}%", next_vol));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.gl_area.add_controller(scroll);

        // Left-click (single = Play/Pause after snappy double-click grace delay, double = Fullscreen)
        let lclick = gtk4::GestureClick::builder().button(1).build();
        let click_seq = Rc::new(Cell::new(0_u64));
        let w = Rc::downgrade(self);
        lclick.connect_released(move |_, n_press, _, _| {
            let Some(this) = w.upgrade() else {
                return;
            };
            this.record_activity();
            if n_press == 2 {
                click_seq.set(click_seq.get().wrapping_add(1));
                this.emit(PlayerEvent::ToggleFullscreen);
            } else if n_press == 1 {
                let seq = click_seq.get().wrapping_add(1);
                click_seq.set(seq);
                let seq_ref = click_seq.clone();
                let w2 = Rc::downgrade(&this);
                glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    if seq_ref.get() == seq {
                        if let Some(this2) = w2.upgrade() {
                            this2.emit(PlayerEvent::TogglePause);
                        }
                    }
                });
            } else {
                click_seq.set(click_seq.get().wrapping_add(1));
            }
        });
        self.gl_area.add_controller(lclick);

        // Right-click stage context menu
        let rclick = gtk4::GestureClick::builder().button(3).build();
        let w = Rc::downgrade(self);
        rclick.connect_released(move |_, _, x, y| {
            if let Some(this) = w.upgrade() {
                this.record_activity();
                this.show_stage_context_menu(x, y);
            }
        });
        self.gl_area.add_controller(rclick);

        // Mouse thumb buttons (button 8 = Back/Prev, button 9 = Forward/Next) anywhere in PlayerView
        let add_thumb_btn = |button: u32, ev: PlayerEvent| {
            let gesture = gtk4::GestureClick::builder().button(button).build();
            gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let w = Rc::downgrade(self);
            gesture.connect_pressed(move |g, _, _, _| {
                if let Some(this) = w.upgrade() {
                    g.set_state(gtk4::EventSequenceState::Claimed);
                    this.record_activity();
                    this.emit(ev.clone());
                }
            });
            self.split_view.add_controller(gesture);
        };
        add_thumb_btn(8, PlayerEvent::PrevTrack);
        add_thumb_btn(9, PlayerEvent::NextTrack);
    }

    fn show_stage_context_menu(self: &Rc<Self>, x: f64, y: f64) {
        let vbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let pop = gtk4::Popover::builder().child(&vbox).has_arrow(false).build();
        pop.set_parent(&self.gl_area);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        self.context_menu_open.set(true);
        let w = Rc::downgrade(self);
        pop.connect_closed(move |p| {
            if let Some(this) = w.upgrade() {
                this.context_menu_open.set(false);
                this.record_activity();
            }
            p.unparent();
        });

        let add_item = |label: &str, ev: PlayerEvent| {
            let lbl = gtk4::Label::builder()
                .label(label)
                .halign(gtk4::Align::Start)
                .build();
            let btn = gtk4::Button::builder().child(&lbl).build();
            btn.add_css_class("flat");
            let p = pop.clone();
            let w = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(ev.clone());
                }
            });
            vbox.append(&btn);
        };

        add_item("Play / Pause", PlayerEvent::TogglePause);
        add_item("Seek -10s", PlayerEvent::SeekRelative(-10.0));
        add_item("Seek +10s", PlayerEvent::SeekRelative(10.0));
        vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        add_item("Cycle Aspect Ratio", PlayerEvent::CycleAspectRatio);
        add_item("Capture Screenshot (S)", PlayerEvent::TakeScreenshot);
        add_item("Generate AI Funscript…", PlayerEvent::OpenAiDialog);
        add_item("Toggle Fullscreen (F)", PlayerEvent::ToggleFullscreen);

        pop.popup();
    }

    /// Updates player OSD, timeline, HUD pill, buffering spinner, and track popover at up to 60Hz.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh(
        self: &Rc<Self>,
        cfg: &AppConfig,
        snapshot: Option<&PlayerSnapshot>,
        intiface: &IntifaceState,
        metrics: &LivePlaybackMetrics,
        is_panic: bool,
        is_haptic_muted: bool,
        is_orgasm_mode: bool,
        is_fullscreen: bool,
    ) {
        self.sync_guard.set(true);

        let (pos, dur, paused, buffering, speed, volume, tracks, tracks_rev, a_delay, s_delay) =
            if let Some(s) = snapshot {
                (
                    s.position_secs,
                    s.duration_secs,
                    s.paused,
                    s.buffering,
                    s.speed,
                    s.volume,
                    s.tracks.as_slice(),
                    s.tracks_revision,
                    s.audio_delay,
                    s.subtitle_delay,
                )
            } else {
                (0.0, 0.0, true, false, 1.0, cfg.volume, &[][..], 0, 0.0, 0.0)
            };

        self.current_pos_secs.set(pos);
        self.current_dur_secs.set(dur);

        // Title & script status
        let title = if !metrics.current_title.is_empty() {
            metrics.current_title.clone()
        } else if let Some(ref path) = metrics.current_video_path {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Media")
                .to_string()
        } else {
            "FunSync Cinema".to_string()
        };
        if *self.last_title.borrow() != title {
            self.title_label.set_text(&title);
            *self.last_title.borrow_mut() = title;
        }
        let script_name = metrics
            .current_primary_script_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .map(str::to_string);
        let script_sig = (metrics.has_primary_script, script_name);
        if *self.last_script_sig.borrow() != script_sig {
            self.script_pill.set_visible(script_sig.0);
            self.script_pill.set_tooltip_text(script_sig.1.as_deref());
            *self.last_script_sig.borrow_mut() = script_sig;
        }

        // Intiface compact status pill
        if self.last_panic.get() != Some(is_panic) {
            self.panic_chip_btn.set_visible(is_panic);
            self.last_panic.set(Some(is_panic));
        }
        let show_mute_chip = is_haptic_muted && !is_panic;
        if self.last_haptic_muted.get() != Some(show_mute_chip) {
            self.haptic_mute_chip.set_visible(show_mute_chip);
            self.last_haptic_muted.set(Some(show_mute_chip));
        }
        if self.last_orgasm.get() != Some(is_orgasm_mode) {
            self.last_orgasm.set(Some(is_orgasm_mode));
            if self.orgasm_btn.is_active() != is_orgasm_mode {
                self.orgasm_btn.set_active(is_orgasm_mode);
            }
        }
        let show_orgasm_chip = is_orgasm_mode && !is_panic && !is_haptic_muted;
        if self.orgasm_chip_btn.is_visible() != show_orgasm_chip {
            self.orgasm_chip_btn.set_visible(show_orgasm_chip);
        }
        let intiface_sig = (intiface.connected, intiface.devices.len());
        if self.last_intiface_sig.get() != Some(intiface_sig) {
            if intiface.connected {
                self.intiface_dot
                    .set_text(&format!("• {} device(s)", intiface.devices.len()));
                self.intiface_dot.remove_css_class("dim-caption");
                self.intiface_dot.add_css_class("haptic-gush-label");
            } else {
                self.intiface_dot.set_text("• Offline");
                self.intiface_dot.remove_css_class("haptic-gush-label");
                self.intiface_dot.add_css_class("dim-caption");
            }
            self.last_intiface_sig.set(Some(intiface_sig));
        }

        // Transport controls
        if self.last_paused.get() != Some(paused) {
            self.play_btn.set_icon_name(if paused {
                "media-playback-start-symbolic"
            } else {
                "media-playback-pause-symbolic"
            });
            self.last_paused.set(Some(paused));
        }
        if !self.timeline.is_dragging() {
            let key = (pos.max(0.0).floor() as u64, dur.max(0.0).floor() as u64);
            if self.last_time_secs.get() != Some(key) {
                self.last_time_secs.set(Some(key));
                let time_text = format!("{} / {}", format_time(pos), format_time(dur));
                self.time_label.set_text(&time_text);
            }
        }

        let mute_icon = if volume <= 0.5 {
            "audio-volume-muted-symbolic"
        } else if volume < 50.0 {
            "audio-volume-low-symbolic"
        } else {
            "audio-volume-high-symbolic"
        };
        if self.last_mute_icon.get() != mute_icon {
            self.mute_btn.set_icon_name(mute_icon);
            self.last_mute_icon.set(mute_icon);
        }
        if (self.volume_scale.value() - volume).abs() > 0.4 {
            let prev_guard = self.sync_guard.replace(true);
            self.volume_scale.set_value(volume);
            self.sync_guard.set(prev_guard);
        }
        let speed_q = (speed * 100.0).round() as i64;
        if self.last_speed_q.get() != Some(speed_q) {
            self.last_speed_q.set(Some(speed_q));
            let speed_text = format!("{speed:.2}×");
            self.speed_btn.set_label(&speed_text);
        }
        if self.last_fullscreen.get() != Some(is_fullscreen) {
            self.fullscreen_btn.set_icon_name(if is_fullscreen {
                "view-restore-symbolic"
            } else {
                "view-fullscreen-symbolic"
            });
            self.last_fullscreen.set(Some(is_fullscreen));
        }

        let repeat_text = cfg.repeat_mode.display_name();
        if self.last_repeat_text.get() != repeat_text {
            self.repeat_item_btn.set_label(repeat_text);
            self.last_repeat_text.set(repeat_text);
        }
        if self.shuffle_item_btn.is_active() != cfg.shuffle_mode {
            let prev_guard = self.sync_guard.replace(true);
            self.shuffle_item_btn.set_active(cfg.shuffle_mode);
            self.sync_guard.set(prev_guard);
        }

        // Buffering spinner
        if self.last_buffering.get() != Some(buffering) {
            self.buffering_spinner.set_visible(buffering);
            self.last_buffering.set(Some(buffering));
        }

        // Timeline Cairo state update
        self.timeline.update(
            pos,
            dur,
            &metrics.heatmap,
            &metrics.curve_points,
            metrics.current_video_path.as_ref(),
            cfg.theme_preset,
        );

        // OSD visibility & HUD pill expiry
        {
            let osd_hovered =
                self.top_motion.contains_pointer() || self.bottom_motion.contains_pointer();
            let is_interacting = self.timeline.is_dragging()
                || self.speed_btn.popover().is_some_and(|p| p.is_visible())
                || self.tracks_btn.popover().is_some_and(|p| p.is_visible())
                || self.context_menu_open.get()
                || self
                    .volume_scale
                    .state_flags()
                    .contains(gtk4::StateFlags::ACTIVE);

            let mut osd = self.osd.borrow_mut();
            osd.auto_hide_secs = cfg.osd_auto_hide_secs;
            osd.osd_hovered = osd_hovered;
            osd.is_interacting = is_interacting;
            if osd_hovered || is_interacting {
                osd.record_activity();
            }

            let hud_active = osd.active_hud_text().map(|s| s.to_string());
            if let Some(txt) = hud_active {
                if self.hud_label.text() != txt {
                    self.hud_label.set_text(&txt);
                }
                if !self.hud_revealer.reveals_child() {
                    self.hud_revealer.set_reveal_child(true);
                }
            } else if self.hud_revealer.reveals_child() {
                self.hud_revealer.set_reveal_child(false);
            }

            let vis = osd.evaluate(!paused, is_fullscreen);
            osd.note_visibility(vis);
            if self.top_revealer.reveals_child() != vis.show_chrome {
                self.top_revealer.set_reveal_child(vis.show_chrome);
            }
            let top_can_target = vis.show_chrome || self.top_revealer.is_child_revealed();
            if self.top_revealer.can_target() != top_can_target {
                self.top_revealer.set_can_target(top_can_target);
            }
            if self.bottom_revealer.reveals_child() != vis.show_chrome {
                self.bottom_revealer.set_reveal_child(vis.show_chrome);
            }
            let bottom_can_target = vis.show_chrome || self.bottom_revealer.is_child_revealed();
            if self.bottom_revealer.can_target() != bottom_can_target {
                self.bottom_revealer.set_can_target(bottom_can_target);
            }
            if self.last_cursor_hidden.get() != vis.hide_cursor {
                self.last_cursor_hidden.set(vis.hide_cursor);
                let cursor_name = if vis.hide_cursor { Some("none") } else { None };
                self.stage_overlay.set_cursor_from_name(cursor_name);
                self.gl_area.set_cursor_from_name(cursor_name);
            }
        }

        // Delays & Track Menu (independently diff-gated by value / tracks_revision)
        let (prev_a, prev_s) = self.last_delays.get();
        if (prev_a - a_delay).abs() > 0.001 || (prev_s - s_delay).abs() > 0.001 {
            self.last_delays.set((a_delay, s_delay));
            self.audio_delay_label
                .set_text(&format!("{:+.0} ms", a_delay * 1000.0));
            self.sub_delay_label
                .set_text(&format!("{:+.0} ms", s_delay * 1000.0));
        }

        if self.last_tracks_rev.get() != Some(tracks_rev) {
            self.last_tracks_rev.set(Some(tracks_rev));
            self.rebuild_track_lists(tracks);
        }

        self.sync_guard.set(false);
    }

    fn rebuild_track_lists(self: &Rc<Self>, tracks: &[MediaTrack]) {
        while let Some(c) = self.audio_tracks_box.first_child() {
            self.audio_tracks_box.remove(&c);
        }
        while let Some(c) = self.sub_tracks_box.first_child() {
            self.sub_tracks_box.remove(&c);
        }

        let build_btn = |title: &str, selected: bool, ev: PlayerEvent| -> gtk4::Button {
            let row_box = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(8)
                .build();
            let check = gtk4::Image::from_icon_name("object-select-symbolic");
            check.set_opacity(if selected { 1.0 } else { 0.0 });
            let lbl = gtk4::Label::builder()
                .label(title)
                .halign(gtk4::Align::Start)
                .hexpand(true)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            row_box.append(&check);
            row_box.append(&lbl);
            let btn = gtk4::Button::builder().child(&row_box).build();
            btn.add_css_class("flat");
            let w = Rc::downgrade(self);
            let pop_opt = self.tracks_popover.borrow().clone();
            btn.connect_clicked(move |_| {
                if let Some(ref p) = pop_opt {
                    p.popdown();
                }
                if let Some(this) = w.upgrade() {
                    this.emit(ev.clone());
                }
            });
            btn
        };

        let audio: Vec<&MediaTrack> = tracks.iter().filter(|t| t.track_type == "audio").collect();
        if audio.is_empty() {
            let lbl = gtk4::Label::builder()
                .label("No audio tracks")
                .halign(gtk4::Align::Start)
                .build();
            lbl.add_css_class("dim-caption");
            self.audio_tracks_box.append(&lbl);
        } else {
            for t in audio {
                let btn = build_btn(
                    &t.display_name(),
                    t.is_selected,
                    PlayerEvent::SelectAudioTrack(t.id),
                );
                self.audio_tracks_box.append(&btn);
            }
        }

        let subs: Vec<&MediaTrack> = tracks.iter().filter(|t| t.track_type == "sub").collect();
        let none_selected = subs.iter().all(|t| !t.is_selected);
        let off_btn = build_btn("Off", none_selected, PlayerEvent::DisableSubtitles);
        self.sub_tracks_box.append(&off_btn);

        for t in subs {
            let btn = build_btn(
                &t.display_name(),
                t.is_selected,
                PlayerEvent::SelectSubtitleTrack(t.id),
            );
            self.sub_tracks_box.append(&btn);
        }
    }
}
