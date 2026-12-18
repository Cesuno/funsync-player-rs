use crate::ai_generator::{AiGenerator, AiJobParams};
use crate::app_controller::{
    build_screenshot_path, pick_next_playlist_index, resolve_eof_action, update_resume_position,
    AiEvent, EofAction, LibrarySidebarSection,
};
use crate::config::{AppConfig, AspectRatioMode, KEYBINDING_ACTIONS};
use crate::embedded_player::{EmbeddedPlayer, SeekPrecision};
use crate::intiface::IntifaceClient;
use crate::keybindings::{CompiledKeybindings, KeyCombo};
use crate::library::{
    is_media_file, LibraryManager, MediaItem, SUPPORTED_MEDIA_EXTENSIONS,
};
use crate::mpv_controller::MpvController;
use crate::sync_worker::SyncWorker;
use crate::thumbnails::ThumbnailManager;
use crate::ui::ai_dialog::present_ai_dialog;
use crate::ui::calibration_drawer::{CalibrationInspector, InspectorEvent, RightDrawerTab};
use crate::ui::command_palette::{present_command_palette, PaletteAction};
use crate::ui::debug_console::{log, present_debug_console, LogLevel, LogSubsystem};
use crate::ui::library_view::{LibraryEvent, LibraryView};
use crate::ui::player_view::{PlayerEvent, PlayerView};
use crate::ui::settings_view::{present_settings_dialog, SettingsEvent};
use crate::ui::shortcuts_window::present_shortcuts_window;
use crate::ui::theme;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AppViewMode {
    #[default]
    Library,
    Player,
}

impl AppViewMode {
    fn stack_name(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Player => "player",
        }
    }
}

/// Top-level `AdwApplicationWindow` coordinating Library, Cinema Player, Inspector,
/// global shortcuts, drag & drop, background AI jobs, and 60Hz mpv ↔ haptic telemetry sync.
pub struct FunsyncWindow {
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    main_stack: gtk4::Stack,
    drop_overlay_revealer: gtk4::Revealer,
    css_provider: gtk4::CssProvider,

    config: Arc<RwLock<AppConfig>>,
    config_saver: crate::config::ConfigSaver,
    compiled_keys: RefCell<CompiledKeybindings>,
    intiface: Arc<IntifaceClient>,
    cached_intiface: RefCell<(u64, crate::intiface::IntifaceState)>,
    library: Arc<LibraryManager>,
    mpv_ctrl: Arc<MpvController>,
    sync_worker: Arc<SyncWorker>,
    thumbnails: Arc<ThumbnailManager>,
    ai_generator: Arc<AiGenerator>,
    embedded_player: Rc<RefCell<Option<EmbeddedPlayer>>>,

    library_view: Rc<LibraryView>,
    player_view: Rc<PlayerView>,
    inspector: Rc<CalibrationInspector>,

    active_view: Cell<AppViewMode>,
    playlist: RefCell<Vec<MediaItem>>,
    current_playlist_idx: Cell<Option<usize>>,
    is_scrubbing: Cell<bool>,
    was_playing_before_scrub: Cell<bool>,
    active_mute_combo: Cell<Option<KeyCombo>>,
    ai_tx: mpsc::Sender<AiEvent>,
    ai_rx: RefCell<mpsc::Receiver<AiEvent>>,
    last_resume_save: Cell<Instant>,
    last_eof_handled: RefCell<Option<PathBuf>>,
    thumbs_dirty: Arc<AtomicBool>,
    library_dirty: Arc<AtomicBool>,
}

impl FunsyncWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn build_and_present(
        app: &adw::Application,
        config: Arc<RwLock<AppConfig>>,
        intiface: Arc<IntifaceClient>,
        library: Arc<LibraryManager>,
        mpv_ctrl: Arc<MpvController>,
        sync_worker: Arc<SyncWorker>,
        thumbnails: Arc<ThumbnailManager>,
        initial_media: Option<PathBuf>,
    ) -> Rc<Self> {
        Self::build_and_present_with_saver(
            app,
            config,
            crate::config::ConfigSaver::new(),
            intiface,
            library,
            mpv_ctrl,
            sync_worker,
            thumbnails,
            initial_media,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_and_present_with_saver(
        app: &adw::Application,
        config: Arc<RwLock<AppConfig>>,
        config_saver: crate::config::ConfigSaver,
        intiface: Arc<IntifaceClient>,
        library: Arc<LibraryManager>,
        mpv_ctrl: Arc<MpvController>,
        sync_worker: Arc<SyncWorker>,
        thumbnails: Arc<ThumbnailManager>,
        initial_media: Option<PathBuf>,
    ) -> Rc<Self> {
        // Install custom symbolic icons & apply initial Adwaita dark cinema theme
        let css_provider = gtk4::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            theme::install_custom_icons(&display);
            gtk4::style_context_add_provider_for_display(
                &display,
                &css_provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let cfg_snapshot = config.read().clone();
        theme::apply_theme(&css_provider, cfg_snapshot.theme_preset, cfg_snapshot.ui_scale);

        // Initialize embedded libmpv backend (OpenGL Context attaches later on GtkGLArea realize)
        let player_opt = match EmbeddedPlayer::new() {
            Ok(p) => {
                p.apply_quality_preset(cfg_snapshot.mpv_quality);
                p.set_aspect_mode(cfg_snapshot.aspect_ratio);
                p.set_brightness(cfg_snapshot.video_brightness);
                p.set_contrast(cfg_snapshot.video_contrast);
                p.set_gamma(cfg_snapshot.video_gamma);
                p.set_saturation(cfg_snapshot.video_saturation);
                p.set_deband(cfg_snapshot.video_deband);
                let mut p_mut = p;
                let _ = p_mut.set_volume(cfg_snapshot.volume);
                Some(p_mut)
            }
            Err(e) => {
                log(
                    LogSubsystem::Mpv,
                    LogLevel::Error,
                    format!("Failed to initialize libmpv: {e}"),
                );
                None
            }
        };
        let embedded_player = Rc::new(RefCell::new(player_opt));

        let thumbs_dirty = Arc::new(AtomicBool::new(false));
        {
            let td = thumbs_dirty.clone();
            thumbnails.set_ready_callback(move || {
                td.store(true, Ordering::Release);
            });
        }
        let library_dirty = Arc::new(AtomicBool::new(false));
        {
            let ld = library_dirty.clone();
            library.set_change_callback(move || {
                ld.store(true, Ordering::Release);
            });
        }

        let inspector = CalibrationInspector::new(&cfg_snapshot);
        let library_view =
            LibraryView::new(&cfg_snapshot, library.clone(), thumbnails.clone());
        let player_view = PlayerView::new(
            &cfg_snapshot,
            embedded_player.clone(),
            thumbnails.clone(),
            inspector.clone(),
        );

        let main_stack = gtk4::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .transition_duration(180)
            .build();
        main_stack.add_named(library_view.widget(), Some(AppViewMode::Library.stack_name()));
        main_stack.add_named(player_view.widget(), Some(AppViewMode::Player.stack_name()));
        main_stack.set_visible_child_name(AppViewMode::Library.stack_name());

        // Drag-and-drop overlay indicator
        let drop_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(12)
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Fill)
            .build();
        drop_box.add_css_class("drop-overlay");
        let drop_center = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(10)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .vexpand(true)
            .build();
        drop_center.append(
            &gtk4::Image::builder()
                .icon_name("document-open-symbolic")
                .pixel_size(56)
                .build(),
        );
        let drop_lbl = gtk4::Label::new(Some("Drop video, folder, .funscript, or .srt to load"));
        drop_lbl.add_css_class("title-2");
        drop_center.append(&drop_lbl);
        drop_box.append(&drop_center);

        let drop_overlay_revealer = gtk4::Revealer::builder()
            .child(&drop_box)
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .transition_duration(140)
            .reveal_child(false)
            .can_target(false)
            .build();

        let root_overlay = gtk4::Overlay::new();
        root_overlay.set_child(Some(&main_stack));
        root_overlay.add_overlay(&drop_overlay_revealer);

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&root_overlay));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("FunSync Player")
            .default_width(1360)
            .default_height(840)
            .content(&toast_overlay)
            .build();

        let (ai_tx, ai_rx) = mpsc::channel();
        let initial_compiled_keys =
            CompiledKeybindings::compile(&cfg_snapshot.effective_keybindings());
        let initial_intiface_state = intiface.get_state();
        let initial_intiface_rev = intiface.state_revision();

        let controller = Rc::new(Self {
            window,
            toast_overlay,
            main_stack,
            drop_overlay_revealer,
            css_provider,
            config,
            config_saver,
            compiled_keys: RefCell::new(initial_compiled_keys),
            intiface,
            cached_intiface: RefCell::new((initial_intiface_rev, initial_intiface_state)),
            library,
            mpv_ctrl,
            sync_worker,
            thumbnails,
            ai_generator: Arc::new(AiGenerator::new()),
            embedded_player,
            library_view,
            player_view,
            inspector,
            active_view: Cell::new(AppViewMode::Library),
            playlist: RefCell::new(Vec::new()),
            current_playlist_idx: Cell::new(None),
            is_scrubbing: Cell::new(false),
            was_playing_before_scrub: Cell::new(false),
            active_mute_combo: Cell::new(None),
            ai_tx,
            ai_rx: RefCell::new(ai_rx),
            last_resume_save: Cell::new(Instant::now()),
            last_eof_handled: RefCell::new(None),
            thumbs_dirty,
            library_dirty,
        });

        controller.wire_events();
        controller.setup_keyboard_shortcuts();
        controller.setup_drag_and_drop();
        controller.setup_close_handler();
        controller.start_tick_loop();

        // Trigger initial library refresh
        {
            let cfg = controller.config.read();
            let lib_state = controller.library.get_state();
            controller.library_view.refresh(&cfg, &lib_state);
        }

        if let Some(media_path) = initial_media {
            controller.open_external_path(&media_path);
        }

        controller.window.present();

        let startup_warning = controller.config.read().load_warning.clone();
        if let Some(w) = startup_warning {
            controller.show_toast(&w);
        }
        controller
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn is_player_view(&self) -> bool {
        self.active_view.get() == AppViewMode::Player
    }

    pub fn is_library_view(&self) -> bool {
        self.active_view.get() == AppViewMode::Library
    }

    pub fn library_view(&self) -> &Rc<LibraryView> {
        &self.library_view
    }

    pub fn player_view(&self) -> &Rc<PlayerView> {
        &self.player_view
    }

    pub fn inspector(&self) -> &Rc<CalibrationInspector> {
        &self.inspector
    }

    pub fn embedded_player(&self) -> &Rc<RefCell<Option<EmbeddedPlayer>>> {
        &self.embedded_player
    }

    pub fn sync_worker(&self) -> &Arc<SyncWorker> {
        &self.sync_worker
    }

    pub fn intiface(&self) -> &Arc<IntifaceClient> {
        &self.intiface
    }

    pub fn config(&self) -> &Arc<RwLock<AppConfig>> {
        &self.config
    }

    pub fn library(&self) -> &Arc<LibraryManager> {
        &self.library
    }

    pub fn playlist_len(&self) -> usize {
        self.playlist.borrow().len()
    }

    pub fn current_playlist_idx(&self) -> Option<usize> {
        self.current_playlist_idx.get()
    }

    pub fn flush_config_saver(&self) {
        self.config_saver.flush_blocking();
    }

    fn show_toast(&self, msg: &str) {
        let toast = adw::Toast::builder().title(msg).timeout(3).build();
        self.toast_overlay.add_toast(toast);
    }

    fn switch_view(&self, mode: AppViewMode) {
        self.active_view.set(mode);
        self.main_stack.set_visible_child_name(mode.stack_name());
        if mode == AppViewMode::Player {
            self.player_view.record_activity();
            self.player_view.queue_gl_render();
        } else {
            self.player_view.reset_pointer_state();
            self.save_current_resume_position();
            self.library_view.invalidate_content();
        }
    }

    /// Queues a debounced, atomic, off-thread config save (never blocks a GTK frame).
    fn save_config(&self) {
        let snapshot = self.config.read().clone();
        self.config_saver.request_save(snapshot);
    }

    fn save_current_resume_position(&self) {
        let mut save_tuple = None;
        if let Some(ref player) = *self.embedded_player.borrow() {
            if let (Some(path), Some(pos), Some(dur)) =
                (player.get_path(), player.get_time_pos(), player.get_duration())
            {
                save_tuple = Some((path, pos, dur));
            }
        }
        if let Some((path, pos, dur)) = save_tuple {
            let mut cfg = self.config.write();
            update_resume_position(&mut cfg, &path, pos, dur);
        }
    }

    fn load_and_play_media(self: &Rc<Self>, path: &Path, resume_pos: Option<f64>) {
        self.save_current_resume_position();
        self.is_scrubbing.set(false);
        self.was_playing_before_scrub.set(false);
        self.sync_worker.set_scrubbing(false);
        *self.last_eof_handled.borrow_mut() = None;

        // Apply saved or newly discovered funscript before starting playback
        self.sync_worker.update_active_scripts_for_path(path);
        {
            let selected = self.config.read().selected_scripts.get(path).cloned();
            if let Some(script_path) = selected.filter(|p| p.exists()) {
                let _ = self.sync_worker.set_active_primary_script(path, &script_path);
            }
        }

        // Ensure the Cinema view and its GtkGLArea are mapped & realized so libmpv's
        // RenderContext is attached before loading the media stream (otherwise the
        // initial video can stall frame callbacks after init_gl).
        self.switch_view(AppViewMode::Player);
        if !self.window.is_visible() {
            self.window.present();
        }

        let load_res = if let Some(ref mut player) = *self.embedded_player.borrow_mut() {
            let start = resume_pos.filter(|&t| t > crate::config::RESUME_MIN_POSITION_SECS);
            let res = player.load_file_at(path, start);
            if res.is_ok() {
                let ar = self.config.read().aspect_ratio;
                player.set_aspect_mode(ar);
            }
            res
        } else {
            Err(anyhow::anyhow!("Embedded player backend unavailable"))
        };

        match load_res {
            Ok(()) => {
                {
                    let mut cfg = self.config.write();
                    cfg.add_recent_file(path.to_path_buf());
                }
                self.save_config();
                self.player_view.queue_gl_render();
                let known_dur = self
                    .library
                    .resolve_media_item_cached(path)
                    .and_then(|m| m.duration_secs);
                self.thumbnails.ensure_timeline_sheet(path, known_dur);

                // Optional auto-AI funscript generation if video has no funscript
                let auto_ai = self.config.read().auto_ai_funscript;
                let has_script = self.sync_worker.get_metrics().has_primary_script;
                if auto_ai && !has_script && !self.ai_generator.is_busy_or_queued_for(path) {
                    let params = self.build_ai_params_from_config(path);
                    self.start_ai_job(params);
                }
            }
            Err(e) => {
                self.show_toast(&format!("Failed to open file: {e}"));
                log(
                    LogSubsystem::Mpv,
                    LogLevel::Error,
                    format!("Failed to open {}: {e}", path.display()),
                );
            }
        }
    }

    fn build_ai_params_from_config(&self, video_path: &Path) -> AiJobParams {
        let cfg = self.config.read();
        let mut p = AiJobParams::new_for_video(video_path, &cfg.ai_scripts_dir, "edge");
        cfg.default_ai_preset.apply_to_params(&mut p);
        p.infer_style = cfg.ai_infer_style;
        p.kick_sensitivity = cfg.ai_kick_sensitivity;
        p.kick_boost = cfg.ai_kick_boost;
        p.dsp_only = cfg.ai_dsp_only;
        p.allow_bounce = !cfg.ai_no_bounce;
        p.window_sec = cfg.ai_window_sec;
        p.latency_ms = cfg.ai_latency_ms;
        p
    }

    fn start_ai_job(&self, params: AiJobParams) {
        let ai_dir = self.config.read().ai_generator_dir.clone();
        let tx = self.ai_tx.clone();
        let title = params
            .video_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_string();
        match self.ai_generator.enqueue_generation(params, ai_dir, true, move |res| {
            let _ = tx.send(AiEvent::Finished(res));
        }) {
            Ok(started_now) => {
                if started_now {
                    self.show_toast(&format!("Generating AI funscript for {title}…"));
                } else {
                    self.show_toast(&format!("Queued AI funscript for {title}"));
                }
            }
            Err(e) => {
                self.show_toast(&format!("AI Generator error: {e}"));
            }
        }
    }

    fn open_external_path(self: &Rc<Self>, path: &Path) {
        if path.is_dir() {
            self.library_view
                .set_section(LibrarySidebarSection::Folder(path.to_path_buf()));
            self.library.navigate_to_async(path.to_path_buf());
            self.config.write().current_dir = Some(path.to_path_buf());
            self.save_config();
            self.switch_view(AppViewMode::Library);
            return;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        if ext == "funscript" {
            let active_video = self
                .embedded_player
                .borrow()
                .as_ref()
                .and_then(|p| p.get_path());
            if let Some(vid) = active_video {
                match self.sync_worker.set_active_primary_script(&vid, path) {
                    Ok(()) => {
                        self.config
                            .write()
                            .selected_scripts
                            .insert(vid, path.to_path_buf());
                        self.save_config();
                        self.show_toast("Loaded dropped funscript");
                    }
                    Err(e) => self.show_toast(&format!("Invalid funscript: {e}")),
                }
            } else {
                self.show_toast("Open a video first before dropping a .funscript");
            }
            return;
        }

        if matches!(ext.as_str(), "srt" | "ass" | "ssa" | "vtt" | "sub") {
            let res = self
                .embedded_player
                .borrow()
                .as_ref()
                .map(|p| p.add_external_subtitle(path));
            if let Some(Ok(())) = res {
                self.show_toast("Loaded external subtitle");
            } else {
                self.show_toast("Play a video before dropping a subtitle file");
            }
            return;
        }

        if is_media_file(path) {
            if let Some(item) = self
                .library
                .resolve_media_item_cached(path)
                .or_else(|| MediaItem::from_video_path(path))
            {
                let mut pl = self.playlist.borrow_mut();
                if let Some(pos) = pl.iter().position(|m| m.video_path == item.video_path) {
                    self.current_playlist_idx.set(Some(pos));
                } else {
                    let lib_items = self.library.get_state().items;
                    if let Some(pos) = lib_items
                        .iter()
                        .position(|m| m.video_path == item.video_path)
                    {
                        *pl = lib_items;
                        self.current_playlist_idx.set(Some(pos));
                    } else if pl.is_empty() {
                        *pl = vec![item.clone()];
                        self.current_playlist_idx.set(Some(0));
                    } else {
                        let insert_pos = self
                            .current_playlist_idx
                            .get()
                            .map(|i| (i + 1).min(pl.len()))
                            .unwrap_or(pl.len());
                        pl.insert(insert_pos, item.clone());
                        self.current_playlist_idx.set(Some(insert_pos));
                    }
                }
                drop(pl);
                let resume = self
                    .config
                    .read()
                    .resume_history
                    .get(path)
                    .map(|r| r.position_secs);
                self.load_and_play_media(path, resume);
            }
        } else {
            self.show_toast("Unsupported file format");
        }
    }

    fn play_track_at(self: &Rc<Self>, idx: usize) {
        let target = {
            let pl = self.playlist.borrow();
            pl.get(idx).cloned()
        };
        if let Some(item) = target {
            self.current_playlist_idx.set(Some(idx));
            let resume = self
                .config
                .read()
                .resume_history
                .get(&item.video_path)
                .map(|r| r.position_secs);
            self.load_and_play_media(&item.video_path, resume);
        }
    }

    fn step_playlist(self: &Rc<Self>, forward: bool) {
        let len = self.playlist.borrow().len();
        if len == 0 {
            return;
        }
        let cur = self.current_playlist_idx.get();
        if forward {
            let (shuffle, repeat) = {
                let c = self.config.read();
                (c.shuffle_mode, c.repeat_mode)
            };
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as usize)
                .unwrap_or(1);
            if let Some(next) = pick_next_playlist_index(len, cur, shuffle, repeat, seed) {
                self.play_track_at(next);
            }
        } else {
            let prev = match cur {
                Some(0) | None => len - 1,
                Some(i) => i - 1,
            };
            self.play_track_at(prev);
        }
    }

    fn handle_player_event(self: &Rc<Self>, ev: PlayerEvent) {
        match ev {
            PlayerEvent::BackToLibrary => self.switch_view(AppViewMode::Library),
            PlayerEvent::TogglePause => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.toggle_pause();
                    let paused = p.is_paused();
                    self.player_view
                        .show_hud(if paused { "Paused" } else { "Playing" });
                }
            }
            PlayerEvent::PrevTrack => self.step_playlist(false),
            PlayerEvent::NextTrack => self.step_playlist(true),
            PlayerEvent::SeekRelative(delta) => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let cur = p.get_time_pos().unwrap_or(0.0);
                    let dur = p.get_duration().unwrap_or(f64::MAX);
                    let upper = if dur.is_finite() && dur > 0.3 {
                        (dur - 0.1).max(0.0)
                    } else {
                        dur
                    };
                    let target = (cur + delta).clamp(0.0, upper);
                    let precision = if self.config.read().fast_seek {
                        SeekPrecision::Keyframes
                    } else {
                        SeekPrecision::Default
                    };
                    let _ = p.commit_seek(target, precision);
                    self.player_view.show_hud(format!(
                        "{}{:.0}s",
                        if delta >= 0.0 { "+" } else { "" },
                        delta
                    ));
                }
            }
            PlayerEvent::ScrubStarted(target) => {
                self.is_scrubbing.set(true);
                self.sync_worker.set_scrubbing(true);
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let was_playing = !p.is_paused();
                    self.was_playing_before_scrub.set(was_playing);
                    if was_playing {
                        let _ = p.pause();
                    }
                    p.request_scrub_seek(target);
                }
            }
            PlayerEvent::ScrubMoved(target) => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    p.request_scrub_seek(target);
                }
            }
            PlayerEvent::ScrubEnded(final_target) => {
                self.is_scrubbing.set(false);
                self.sync_worker.set_scrubbing(false);
                let fast_seek = self.config.read().fast_seek;
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let precision = if fast_seek {
                        SeekPrecision::Keyframes
                    } else {
                        SeekPrecision::Exact
                    };
                    let _ = p.commit_scrub_seek(final_target, precision);
                    if self.was_playing_before_scrub.replace(false) {
                        let _ = p.play();
                    }
                } else {
                    self.was_playing_before_scrub.set(false);
                }
            }
            PlayerEvent::ScrubCancelled => {
                self.is_scrubbing.set(false);
                self.sync_worker.set_scrubbing(false);
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    p.cancel_pending_scrub_seek();
                    if self.was_playing_before_scrub.replace(false) {
                        let _ = p.play();
                    }
                } else {
                    self.was_playing_before_scrub.set(false);
                }
            }
            PlayerEvent::SetVolume(vol) => {
                let v = vol.clamp(0.0, 100.0);
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.set_volume(v);
                }
                self.config.write().volume = v;
                self.mpv_ctrl.set_volume(v.round() as i64);
                self.save_config();
            }
            PlayerEvent::ToggleMute => {
                let mut cfg = self.config.write();
                if cfg.volume > 0.5 {
                    cfg.previous_volume = cfg.volume;
                    cfg.volume = 0.0;
                } else {
                    cfg.volume = if cfg.previous_volume > 1.0 {
                        cfg.previous_volume
                    } else {
                        100.0
                    };
                }
                let v = cfg.volume;
                drop(cfg);
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.set_volume(v);
                }
                let msg = if v <= 0.5 {
                    "Muted".to_string()
                } else {
                    format!("Volume {v:.0}%")
                };
                if self.active_view.get() == AppViewMode::Library {
                    self.show_toast(&msg);
                } else {
                    self.player_view.show_hud(msg);
                }
                self.save_config();
            }
            PlayerEvent::SetSpeed(spd) => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.set_speed(spd);
                    self.player_view.show_hud(format!("Speed {spd:.2}×"));
                }
            }
            PlayerEvent::ToggleFullscreen => {
                let fs = self.window.is_fullscreen();
                self.window.set_fullscreened(!fs);
                self.player_view.record_activity();
            }
            PlayerEvent::CycleAspectRatio => {
                let next = {
                    let mut cfg = self.config.write();
                    cfg.aspect_ratio = cfg.aspect_ratio.next();
                    cfg.aspect_ratio
                };
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_aspect_mode(next);
                }
                self.player_view
                    .show_hud(format!("Aspect: {}", next.display_name()));
                self.save_config();
            }
            PlayerEvent::SetAspectRatio(mode) => {
                self.config.write().aspect_ratio = mode;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_aspect_mode(mode);
                }
                self.save_config();
            }
            PlayerEvent::SelectAudioTrack(id) => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.set_audio_track(id);
                }
            }
            PlayerEvent::SelectSubtitleTrack(id) => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.set_subtitle_track(id);
                }
            }
            PlayerEvent::DisableSubtitles => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.set_subtitle_track(0);
                }
            }
            PlayerEvent::SetAudioDelay(sec) => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.set_audio_delay(sec);
                    self.player_view
                        .show_hud(format!("Audio Delay {:+.0} ms", sec * 1000.0));
                }
            }
            PlayerEvent::SetSubtitleDelay(sec) => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.set_subtitle_delay(sec);
                    self.player_view
                        .show_hud(format!("Sub Delay {:+.0} ms", sec * 1000.0));
                }
            }
            PlayerEvent::LoadExternalSubtitle => {
                let fd = gtk4::FileDialog::builder()
                    .title("Load External Subtitle")
                    .build();
                let filter = gtk4::FileFilter::new();
                filter.set_name(Some("Subtitle Files (*.srt, *.ass, *.vtt, *.sub)"));
                for pat in ["*.srt", "*.ass", "*.ssa", "*.vtt", "*.sub"] {
                    filter.add_pattern(pat);
                }
                let list = gio::ListStore::new::<gtk4::FileFilter>();
                list.append(&filter);
                fd.set_filters(Some(&list));

                let weak = Rc::downgrade(self);
                fd.open(
                    Some(&self.window),
                    gio::Cancellable::NONE,
                    move |res| {
                        if let (Ok(file), Some(this)) = (res, weak.upgrade()) {
                            if let Some(path) = file.path() {
                                let ok = this
                                    .embedded_player
                                    .borrow()
                                    .as_ref()
                                    .and_then(|p| p.add_external_subtitle(&path).ok())
                                    .is_some();
                                if ok {
                                    this.show_toast("External subtitle added");
                                }
                            }
                        }
                    },
                );
            }
            PlayerEvent::FrameStepForward => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.frame_step_forward();
                    self.player_view.show_hud("Frame +1");
                }
            }
            PlayerEvent::FrameStepBack => {
                if let Some(ref p) = *self.embedded_player.borrow() {
                    let _ = p.frame_step_back();
                    self.player_view.show_hud("Frame -1");
                }
            }
            PlayerEvent::TakeScreenshot => {
                let cur_path = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.get_path());
                let out_path = build_screenshot_path(cur_path.as_deref());
                let ok = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.screenshot_to_file(&out_path).ok())
                    .is_some();
                if ok {
                    let name = out_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("screenshot.png");
                    self.show_toast(&format!("Saved screenshot: {name}"));
                    self.player_view.show_hud("Screenshot Saved");
                } else {
                    self.show_toast("Failed to capture screenshot");
                }
            }
            PlayerEvent::CycleRepeatMode => {
                let next = {
                    let mut cfg = self.config.write();
                    cfg.repeat_mode = cfg.repeat_mode.cycle();
                    cfg.repeat_mode
                };
                self.player_view.show_hud(next.display_name());
                self.save_config();
            }
            PlayerEvent::ToggleShuffle => {
                let sh = {
                    let mut cfg = self.config.write();
                    cfg.shuffle_mode = !cfg.shuffle_mode;
                    cfg.shuffle_mode
                };
                self.player_view
                    .show_hud(if sh { "Shuffle: On" } else { "Shuffle: Off" });
                self.save_config();
            }
            PlayerEvent::OpenAiDialog => {
                let cur_path = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.get_path());
                if let Some(path) = cur_path {
                    let cfg = self.config.read().clone();
                    let w = Rc::downgrade(self);
                    present_ai_dialog(
                        self.window.upcast_ref(),
                        path,
                        &cfg,
                        self.ai_generator.clone(),
                        move |params| {
                            if let Some(this) = w.upgrade() {
                                this.start_ai_job(params);
                            }
                        },
                    );
                } else {
                    self.show_toast("Load a video first to generate an AI funscript");
                }
            }
            PlayerEvent::OpenCommandPalette => self.open_command_palette(),
            PlayerEvent::OpenSettings => self.open_settings_dialog(),
            PlayerEvent::TogglePanic => {
                self.sync_worker.toggle_panic();
                let panic = self.sync_worker.is_panic();
                let msg = if panic {
                    "EMERGENCY STOP ACTIVE"
                } else {
                    "Haptics Resumed"
                };
                if self.active_view.get() == AppViewMode::Library {
                    self.show_toast(msg);
                } else {
                    self.player_view.show_hud(msg);
                }
            }
            PlayerEvent::ToggleOrgasm => {
                let active = self.sync_worker.toggle_orgasm_mode();
                let msg = if active {
                    "ORGASM MODE: MAX"
                } else {
                    "Orgasm Mode Off"
                };
                if self.active_view.get() == AppViewMode::Library {
                    self.show_toast(msg);
                } else {
                    self.player_view.show_hud(msg);
                }
            }
        }
    }

    fn handle_library_event(self: &Rc<Self>, ev: LibraryEvent) {
        match ev {
            LibraryEvent::PlayItem {
                item,
                queue,
                resume_pos,
            } => {
                let idx = queue
                    .iter()
                    .position(|m| m.video_path == item.video_path)
                    .or(Some(0));
                *self.playlist.borrow_mut() = queue;
                self.current_playlist_idx.set(idx);
                self.load_and_play_media(&item.video_path, resume_pos);
            }
            LibraryEvent::EnqueueNext(item) => {
                let is_idle = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.get_path())
                    .is_none();
                let mut pl = self.playlist.borrow_mut();
                if is_idle && pl.is_empty() {
                    pl.push(item.clone());
                    self.current_playlist_idx.set(Some(0));
                    drop(pl);
                    let resume = self
                        .config
                        .read()
                        .resume_history
                        .get(&item.video_path)
                        .map(|r| r.position_secs);
                    self.load_and_play_media(&item.video_path, resume);
                } else {
                    let insert_pos = self
                        .current_playlist_idx
                        .get()
                        .map(|i| (i + 1).min(pl.len()))
                        .unwrap_or(pl.len());
                    pl.insert(insert_pos, item.clone());
                    if self.current_playlist_idx.get().is_none() {
                        self.current_playlist_idx.set(Some(0));
                    }
                    drop(pl);
                    self.show_toast(&format!("Queued next: {}", item.title));
                }
            }
            LibraryEvent::OpenFileDialog => self.open_media_file_dialog(),
            LibraryEvent::OpenSettings => self.open_settings_dialog(),
            LibraryEvent::SelectSection(sec) => {
                match &sec {
                    LibrarySidebarSection::Folder(path) => {
                        self.library.navigate_to_async(path.clone());
                        self.config.write().current_dir = Some(path.clone());
                        self.save_config();
                    }
                    LibrarySidebarSection::Collection(name) => {
                        let col_opt = self.config.read().get_monitored_collection(name).cloned();
                        if let Some(col) = col_opt {
                            self.library.load_monitored_collection_async(
                                Some(col.name.as_str()),
                                &col.folders,
                                col.include_subfolders,
                            );
                        }
                    }
                    _ => {}
                }
                self.library_view.invalidate_content();
            }
            LibraryEvent::NavigateTo(path) => {
                self.library.navigate_to_async(path.clone());
                self.config.write().current_dir = Some(path);
                self.save_config();
            }
            LibraryEvent::NavigateBack => {
                self.library.navigate_back_async();
                let dir = self.library.get_state().current_dir;
                self.library_view
                    .set_section(LibrarySidebarSection::Folder(dir.clone()));
                self.config.write().current_dir = Some(dir);
                self.save_config();
            }
            LibraryEvent::NavigateForward => {
                self.library.navigate_forward_async();
                let dir = self.library.get_state().current_dir;
                self.library_view
                    .set_section(LibrarySidebarSection::Folder(dir.clone()));
                self.config.write().current_dir = Some(dir);
                self.save_config();
            }
            LibraryEvent::NavigateUp => {
                self.library.navigate_up_async();
                let dir = self.library.get_state().current_dir;
                self.library_view
                    .set_section(LibrarySidebarSection::Folder(dir.clone()));
                self.config.write().current_dir = Some(dir);
                self.save_config();
            }
            LibraryEvent::Refresh => {
                self.library.refresh_async();
                self.library_view.invalidate_content();
            }
            LibraryEvent::TogglePinFolder(path) => {
                let pinned = self.config.write().toggle_pin_folder(path);
                self.save_config();
                self.show_toast(if pinned {
                    "Pinned folder to sidebar"
                } else {
                    "Removed folder from pinned"
                });
            }
            LibraryEvent::CreateCollection(name) => {
                if self.config.write().create_monitored_collection(name.clone()) {
                    self.save_config();
                    let sec = LibrarySidebarSection::Collection(name.clone());
                    self.library_view.set_section(sec);
                    self.library.load_monitored_collection_async(
                        Some(name.as_str()),
                        &[],
                        true,
                    );
                } else {
                    self.show_toast("Collection already exists");
                }
            }
            LibraryEvent::DeleteCollection(name) => {
                if self.config.write().delete_monitored_collection(&name) {
                    self.save_config();
                    let fallback =
                        LibrarySidebarSection::Folder(self.library.get_state().current_dir);
                    self.library_view.set_section(fallback);
                    self.show_toast(&format!("Deleted collection \"{name}\""));
                }
            }
            LibraryEvent::AddFolderToCollection(col_name) => {
                let fd = gtk4::FileDialog::builder()
                    .title(format!("Add Folder to \"{col_name}\""))
                    .build();
                let weak = Rc::downgrade(self);
                fd.select_folder(
                    Some(&self.window),
                    gio::Cancellable::NONE,
                    move |res| {
                        if let (Ok(file), Some(this)) = (res, weak.upgrade()) {
                            if let Some(folder) = file.path() {
                                let changed = {
                                    let mut cfg = this.config.write();
                                    cfg.add_folder_to_collection(&col_name, folder)
                                };
                                if changed {
                                    this.save_config();
                                    if let Some(col) = this
                                        .config
                                        .read()
                                        .get_monitored_collection(&col_name)
                                        .cloned()
                                    {
                                        this.library.load_monitored_collection_async(
                                            Some(col.name.as_str()),
                                            &col.folders,
                                            col.include_subfolders,
                                        );
                                    }
                                    this.library_view.invalidate_content();
                                }
                            }
                        }
                    },
                );
            }
            LibraryEvent::SetCollectionSubfolders(col_name, inc) => {
                if self
                    .config
                    .write()
                    .set_collection_include_subfolders(&col_name, inc)
                {
                    self.save_config();
                    if let Some(col) = self
                        .config
                        .read()
                        .get_monitored_collection(&col_name)
                        .cloned()
                    {
                        self.library.load_monitored_collection_async(
                            Some(col.name.as_str()),
                            &col.folders,
                            col.include_subfolders,
                        );
                    }
                }
            }
            LibraryEvent::GenerateMissingAiScripts(col_name) => {
                let items = self.library.get_state().collection_items;
                let missing: Vec<AiJobParams> = items
                    .into_iter()
                    .filter(|m| m.primary_funscript.is_none())
                    .map(|m| self.build_ai_params_from_config(&m.video_path))
                    .collect();
                if missing.is_empty() {
                    self.show_toast(&format!(
                        "All videos in \"{col_name}\" already have funscripts"
                    ));
                    return;
                }
                let ai_dir = self.config.read().ai_generator_dir.clone();
                let tx = self.ai_tx.clone();
                match self.ai_generator.enqueue_batch(missing, ai_dir, move |res| {
                    let _ = tx.send(AiEvent::Finished(res));
                }) {
                    Ok(cnt) => self.show_toast(&format!(
                        "Queued {cnt} missing AI funscript job(s) for \"{col_name}\""
                    )),
                    Err(e) => self.show_toast(&format!("Batch queue error: {e}")),
                }
            }
            LibraryEvent::CreatePlaylist(name) => {
                let mut cfg = self.config.write();
                if !cfg.playlists.contains_key(&name) {
                    cfg.playlists.insert(name.clone(), Vec::new());
                    drop(cfg);
                    self.save_config();
                    self.library_view
                        .set_section(LibrarySidebarSection::Playlist(name));
                }
            }
            LibraryEvent::DeletePlaylist(name) => {
                self.config.write().playlists.remove(&name);
                self.save_config();
                self.library_view.set_section(LibrarySidebarSection::Home);
            }
            LibraryEvent::AddToPlaylist(pl_name, path) => {
                let mut cfg = self.config.write();
                let entry = cfg.playlists.entry(pl_name.clone()).or_default();
                if !entry.contains(&path) {
                    entry.push(path);
                    drop(cfg);
                    self.save_config();
                    self.show_toast(&format!("Added to \"{pl_name}\""));
                }
            }
            LibraryEvent::RemoveFromPlaylist(pl_name, path) => {
                let mut cfg = self.config.write();
                if let Some(list) = cfg.playlists.get_mut(&pl_name) {
                    list.retain(|p| p != &path);
                }
                drop(cfg);
                self.save_config();
                self.library_view.invalidate_content();
            }
            LibraryEvent::ToggleFavorite(path) => {
                let added = {
                    let mut cfg = self.config.write();
                    if cfg.favorites.contains(&path) {
                        cfg.favorites.remove(&path);
                        false
                    } else {
                        cfg.favorites.insert(path);
                        true
                    }
                };
                self.save_config();
                self.library_view.invalidate_content();
                self.show_toast(if added {
                    "Added to Favorites"
                } else {
                    "Removed from Favorites"
                });
            }
            LibraryEvent::SetViewMode(vm) => {
                self.config.write().view_mode = vm;
                self.save_config();
            }
            LibraryEvent::SetSortOption(sort) => {
                self.config.write().sort_by = sort;
                self.save_config();
            }
            LibraryEvent::OpenAiDialogFor(item) => {
                let cfg = self.config.read().clone();
                let w = Rc::downgrade(self);
                present_ai_dialog(
                    self.window.upcast_ref(),
                    item.video_path,
                    &cfg,
                    self.ai_generator.clone(),
                    move |params| {
                        if let Some(this) = w.upgrade() {
                            this.start_ai_job(params);
                        }
                    },
                );
            }
            LibraryEvent::MiniPlayerTogglePause => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.toggle_pause();
                }
            }
            LibraryEvent::MiniPlayerStop => {
                self.save_current_resume_position();
                self.save_config();
                self.is_scrubbing.set(false);
                self.was_playing_before_scrub.set(false);
                self.sync_worker.set_scrubbing(false);
                *self.last_eof_handled.borrow_mut() = None;
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.stop();
                }
                self.sync_worker.clear_active_media();
                self.mpv_ctrl
                    .update_from_embedded(None, 0.0, 0.0, true, 1.0, false);
                self.library_view.invalidate_content();
            }
            LibraryEvent::MiniPlayerOpenCinema => {
                self.switch_view(AppViewMode::Player);
            }
            LibraryEvent::RevealInFileManager(path) => {
                if crate::library::sandbox_root().is_some() {
                    self.show_toast("External file manager disabled in sandbox");
                    return;
                }
                let target = path.parent().unwrap_or(&path);
                let _ = std::process::Command::new("xdg-open").arg(target).spawn();
            }
        }
    }

    fn handle_inspector_event(self: &Rc<Self>, ev: InspectorEvent) {
        match ev {
            InspectorEvent::TogglePanic => self.handle_player_event(PlayerEvent::TogglePanic),
            InspectorEvent::ToggleOrgasm => self.handle_player_event(PlayerEvent::ToggleOrgasm),
            InspectorEvent::ScanDevices => {
                self.intiface.start_scanning();
                self.show_toast("Scanning for Bluetooth / Intiface devices…");
            }
            InspectorEvent::OpenIntifaceSettings => self.open_settings_dialog(),
            InspectorEvent::SetGlobalOffset(ms) => {
                self.config.write().global_offset_ms = ms;
                self.save_config();
            }
            InspectorEvent::AssignEdgeDevice(idx) => {
                self.intiface.set_user_assigned_edge(idx);
            }
            InspectorEvent::AssignGushDevice(idx) => {
                self.intiface.set_user_assigned_gush(idx);
            }
            InspectorEvent::SetDeviceEnabled(idx, enabled) => {
                self.intiface.set_device_enabled(idx, enabled);
            }
            InspectorEvent::SetDeviceOffset(idx, ms) => {
                self.intiface.set_device_latency_offset(idx, ms);
            }
            InspectorEvent::TestPulseDevice(idx) => {
                let is_linear = self
                    .intiface
                    .get_state()
                    .devices
                    .iter()
                    .find(|d| d.index == idx)
                    .map(|d| d.supports_linear)
                    .unwrap_or(false);
                if is_linear {
                    self.intiface.send_linear(idx, 240, 0.75);
                } else {
                    self.intiface.send_vibrate_single(idx, 0, 0.55);
                }
            }
            InspectorEvent::TestPulseMotor(dev_type, motor_idx) => {
                self.sync_worker.test_pulse_motor(dev_type, motor_idx);
            }
            InspectorEvent::MotorConfigChanged(ch, motor_cfg) => {
                {
                    let mut cfg = self.config.write();
                    match ch {
                        0 => cfg.edge_m1 = motor_cfg,
                        1 => cfg.edge_m2 = motor_cfg,
                        _ => cfg.gush_m1 = motor_cfg,
                    }
                }
                self.save_config();
            }
            InspectorEvent::SelectFunscript(script_path) => {
                let vid_opt = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.get_path());
                if let Some(vid) = vid_opt {
                    match self.sync_worker.set_active_primary_script(&vid, &script_path) {
                        Ok(()) => {
                            self.config
                                .write()
                                .selected_scripts
                                .insert(vid, script_path);
                            self.save_config();
                        }
                        Err(e) => self.show_toast(&format!("Failed loading funscript: {e}")),
                    }
                }
            }
            InspectorEvent::GenerateAiForCurrent => {
                self.handle_player_event(PlayerEvent::OpenAiDialog);
            }
            InspectorEvent::SetAspectRatio(ar) => {
                self.handle_player_event(PlayerEvent::SetAspectRatio(ar));
            }
            InspectorEvent::SetQualityPreset(q) => {
                self.config.write().mpv_quality = q;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.apply_quality_preset(q);
                }
                self.save_config();
            }
            InspectorEvent::SetDeband(en) => {
                self.config.write().video_deband = en;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_deband(en);
                }
                self.save_config();
            }
            InspectorEvent::SetBrightness(v) => {
                self.config.write().video_brightness = v;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_brightness(v);
                }
                self.save_config();
            }
            InspectorEvent::SetContrast(v) => {
                self.config.write().video_contrast = v;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_contrast(v);
                }
                self.save_config();
            }
            InspectorEvent::SetGamma(v) => {
                self.config.write().video_gamma = v;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_gamma(v);
                }
                self.save_config();
            }
            InspectorEvent::SetSaturation(v) => {
                self.config.write().video_saturation = v;
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_saturation(v);
                }
                self.save_config();
            }
            InspectorEvent::ResetPicture => {
                {
                    let mut cfg = self.config.write();
                    cfg.video_brightness = 0.0;
                    cfg.video_contrast = 0.0;
                    cfg.video_gamma = 0.0;
                    cfg.video_saturation = 0.0;
                    cfg.video_deband = true;
                    cfg.aspect_ratio = AspectRatioMode::Auto;
                }
                if let Some(ref p) = *self.embedded_player.borrow() {
                    p.set_brightness(0.0);
                    p.set_contrast(0.0);
                    p.set_gamma(0.0);
                    p.set_saturation(0.0);
                    p.set_deband(true);
                    p.set_aspect_mode(AspectRatioMode::Auto);
                }
                self.save_config();
                self.show_toast("Picture calibration reset");
            }
            InspectorEvent::PlayQueueIndex(idx) => self.play_track_at(idx),
            InspectorEvent::ToggleShuffle => self.handle_player_event(PlayerEvent::ToggleShuffle),
            InspectorEvent::CycleRepeatMode => {
                self.handle_player_event(PlayerEvent::CycleRepeatMode)
            }
            InspectorEvent::ClearQueue => {
                self.playlist.borrow_mut().clear();
                self.current_playlist_idx.set(None);
            }
            InspectorEvent::CloseInspector => self.player_view.close_inspector(),
        }
    }

    fn open_media_file_dialog(self: &Rc<Self>) {
        let fd = gtk4::FileDialog::builder().title("Open Media File").build();
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("Supported Video & Audio"));
        for ext in SUPPORTED_MEDIA_EXTENSIONS {
            filter.add_pattern(&format!("*.{ext}"));
        }
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        fd.set_filters(Some(&filters));

        let weak = Rc::downgrade(self);
        fd.open(
            Some(&self.window),
            gio::Cancellable::NONE,
            move |res| {
                if let (Ok(file), Some(this)) = (res, weak.upgrade()) {
                    if let Some(path) = file.path() {
                        this.open_external_path(&path);
                    }
                }
            },
        );
    }

    fn open_settings_dialog(self: &Rc<Self>) {
        let snapshot = self.config.read().clone();
        let stats = self.thumbnails.cache_stats();
        let weak = Rc::downgrade(self);
        present_settings_dialog(
            self.window.upcast_ref(),
            snapshot,
            stats,
            move |ev| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                match ev {
                    SettingsEvent::ApplyConfig(new_cfg) => {
                        let new_cfg = *new_cfg;
                        theme::apply_theme(
                            &this.css_provider,
                            new_cfg.theme_preset,
                            new_cfg.ui_scale,
                        );
                        this.library.set_show_hidden_async(new_cfg.show_hidden_files);
                        this.library
                            .set_central_scripts_dir(new_cfg.ai_scripts_dir.clone());
                        this.intiface.apply_config(&new_cfg);
                        if let Some(ref p) = *this.embedded_player.borrow() {
                            p.apply_quality_preset(new_cfg.mpv_quality);
                            p.set_aspect_mode(new_cfg.aspect_ratio);
                        }
                        // Patch only Preferences-owned fields so concurrent runtime state
                        // (resume history, volume, current dir, calibration) is never clobbered.
                        let eff_kb = {
                            let mut cfg_guard = this.config.write();
                            crate::ui::settings_view::apply_preferences_fields(
                                &mut cfg_guard,
                                &new_cfg,
                            );
                            cfg_guard.effective_keybindings()
                        };
                        *this.compiled_keys.borrow_mut() = CompiledKeybindings::compile(&eff_kb);
                        this.release_haptic_mute();
                        this.save_config();
                        this.library_view.invalidate_content();
                    }
                    SettingsEvent::ReconnectIntiface(url) => {
                        this.intiface.set_server_url(url);
                        this.show_toast("Reconnecting to Intiface Engine…");
                    }
                    SettingsEvent::ClearThumbnailCache => {
                        let _ = this.thumbnails.clear_cache();
                        this.library_view.invalidate_content();
                        this.show_toast("Thumbnail cache cleared");
                    }
                    SettingsEvent::ResetAllConfig => {
                        let def = AppConfig::default();
                        theme::apply_theme(&this.css_provider, def.theme_preset, def.ui_scale);
                        this.library.set_show_hidden_async(def.show_hidden_files);
                        this.library
                            .set_central_scripts_dir(def.ai_scripts_dir.clone());
                        this.intiface.apply_config(&def);
                        if let Some(ref p) = *this.embedded_player.borrow() {
                            p.apply_quality_preset(def.mpv_quality);
                            p.set_aspect_mode(def.aspect_ratio);
                        }
                        let eff_kb = def.effective_keybindings();
                        *this.compiled_keys.borrow_mut() = CompiledKeybindings::compile(&eff_kb);
                        *this.config.write() = def;
                        this.save_config();
                        this.library_view.invalidate_content();
                        this.show_toast("Preferences restored to defaults");
                    }
                    SettingsEvent::OpenDiagnostics => {
                        present_debug_console(this.window.upcast_ref());
                    }
                }
            },
        );
    }

    fn open_command_palette(self: &Rc<Self>) {
        let kb = self.compiled_keys.borrow();
        let mut actions = vec![
            PaletteAction {
                id: "view:library".into(),
                title: "Go to Library".into(),
                subtitle: "Browse folders, Home, Favorites & Playlists".into(),
                shortcut: Some("Esc".into()),
                icon_name: "user-home-symbolic",
            },
            PaletteAction {
                id: "view:player".into(),
                title: "Go to Cinema Player".into(),
                subtitle: "Switch back to full-bleed video stage".into(),
                shortcut: None,
                icon_name: "media-playback-start-symbolic",
            },
            PaletteAction {
                id: "app:open_file".into(),
                title: "Open Video / Audio File…".into(),
                subtitle: "Choose a file from disk".into(),
                shortcut: Some(kb.display_for("OpenFile")).filter(|s| !s.is_empty()),
                icon_name: "document-open-symbolic",
            },
            PaletteAction {
                id: "app:settings".into(),
                title: "Open Preferences".into(),
                subtitle: "Theme, Keybindings, Haptics, AI & Paths".into(),
                shortcut: Some("Ctrl+,".into()),
                icon_name: "preferences-system-symbolic",
            },
            PaletteAction {
                id: "app:shortcuts".into(),
                title: "Keyboard Shortcuts Reference".into(),
                subtitle: "View all active hotkeys".into(),
                shortcut: Some("Ctrl+?".into()),
                icon_name: "preferences-desktop-keyboard-shortcuts-symbolic",
            },
            PaletteAction {
                id: "app:diagnostics".into(),
                title: "Open Diagnostics Console".into(),
                subtitle: "Inspect live logs across Intiface, MPV & SyncWorker".into(),
                shortcut: Some("F12".into()),
                icon_name: "utilities-terminal-symbolic",
            },
            PaletteAction {
                id: "player:ai".into(),
                title: "Generate AI Funscript for Active Video".into(),
                subtitle: "Run audio-to-funscript inference".into(),
                shortcut: None,
                icon_name: "funsync-ai-symbolic",
            },
            PaletteAction {
                id: "inspector:haptics".into(),
                title: "Toggle Haptics Calibration Inspector".into(),
                subtitle: "Motor profiles, offset, rhythm guide & Intiface".into(),
                shortcut: None,
                icon_name: "funsync-haptic-symbolic",
            },
            PaletteAction {
                id: "inspector:picture".into(),
                title: "Toggle Picture & Shader Calibration".into(),
                subtitle: "Aspect ratio, quality, deband, color sliders".into(),
                shortcut: None,
                icon_name: "preferences-color-symbolic",
            },
            PaletteAction {
                id: "haptic:panic".into(),
                title: "Toggle Emergency Panic Stop".into(),
                subtitle: "Immediately halt or resume all Intiface actuators".into(),
                shortcut: Some(kb.display_for("PanicStop")).filter(|s| !s.is_empty()),
                icon_name: "funsync-panic-symbolic",
            },
            PaletteAction {
                id: "haptic:orgasm".into(),
                title: "Toggle Orgasm Mode (Max Haptics)".into(),
                subtitle: "Crank all enabled haptic actuators to 100%".into(),
                shortcut: Some(kb.display_for("ToggleOrgasm")).filter(|s| !s.is_empty()),
                icon_name: "funsync-haptic-symbolic",
            },
            PaletteAction {
                id: "haptic:scan".into(),
                title: "Scan for Intiface Bluetooth Devices".into(),
                subtitle: "Trigger device discovery on connected server".into(),
                shortcut: None,
                icon_name: "bluetooth-active-symbolic",
            },
        ];

        for &(act_id, act_label) in KEYBINDING_ACTIONS {
            // Hold-only actions require a key-release event and should not latch from the palette.
            if act_id == "MuteHaptics" {
                continue;
            }
            actions.push(PaletteAction {
                id: format!("key:{act_id}"),
                title: act_label.to_string(),
                subtitle: "Execute hotkey action".into(),
                shortcut: Some(kb.display_for(act_id)).filter(|s| !s.is_empty()),
                icon_name: "media-playback-start-symbolic",
            });
        }
        drop(kb);

        let lib_state = self.library.get_state();
        for item in lib_state
            .items
            .iter()
            .chain(lib_state.collection_items.iter())
            .take(50)
        {
            actions.push(PaletteAction {
                id: format!("play:{}", item.video_path.display()),
                title: item.title.clone(),
                subtitle: item.video_path.to_string_lossy().to_string(),
                shortcut: None,
                icon_name: if item.primary_funscript.is_some() {
                    "funsync-script-symbolic"
                } else {
                    "video-x-generic-symbolic"
                },
            });
        }

        let weak = Rc::downgrade(self);
        present_command_palette(self.window.upcast_ref(), actions, move |id| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if let Some(path_str) = id.strip_prefix("play:") {
                this.open_external_path(Path::new(path_str));
                return;
            }
            if let Some(action_key) = id.strip_prefix("key:") {
                this.execute_keybinding_action(action_key);
                return;
            }
            match id {
                "view:library" => this.switch_view(AppViewMode::Library),
                "view:player" => this.switch_view(AppViewMode::Player),
                "app:open_file" => this.open_media_file_dialog(),
                "app:settings" => this.open_settings_dialog(),
                "app:shortcuts" => {
                    let cfg = this.config.read().clone();
                    present_shortcuts_window(this.window.upcast_ref(), &cfg);
                }
                "app:diagnostics" => present_debug_console(this.window.upcast_ref()),
                "player:ai" => this.handle_player_event(PlayerEvent::OpenAiDialog),
                "inspector:haptics" => {
                    this.switch_view(AppViewMode::Player);
                    this.player_view.open_inspector_tab(RightDrawerTab::Haptics);
                }
                "inspector:picture" => {
                    this.switch_view(AppViewMode::Player);
                    this.player_view.open_inspector_tab(RightDrawerTab::Picture);
                }
                "haptic:panic" => this.handle_player_event(PlayerEvent::TogglePanic),
                "haptic:orgasm" => this.handle_player_event(PlayerEvent::ToggleOrgasm),
                "haptic:scan" => {
                    this.intiface.start_scanning();
                    this.show_toast("Scanning for devices…");
                }
                _ => {}
            }
        });
    }

    fn execute_keybinding_action(self: &Rc<Self>, action: &str) {
        let seek_step = self.config.read().seek_step_secs.clamp(1.0, 60.0);
        let cur_vol = self.config.read().volume;

        match action {
            "PlayPause" => self.handle_player_event(PlayerEvent::TogglePause),
            "Fullscreen" => self.handle_player_event(PlayerEvent::ToggleFullscreen),
            "PanicStop" => self.handle_player_event(PlayerEvent::TogglePanic),
            "ToggleOrgasm" => self.handle_player_event(PlayerEvent::ToggleOrgasm),
            "Mute" => self.handle_player_event(PlayerEvent::ToggleMute),
            "OpenFile" => self.open_media_file_dialog(),
            "CycleAspectRatio" => self.handle_player_event(PlayerEvent::CycleAspectRatio),
            "ToggleQueue" => {
                self.switch_view(AppViewMode::Player);
                self.player_view.open_inspector_tab(RightDrawerTab::Queue);
            }
            "SeekForward" => self.handle_player_event(PlayerEvent::SeekRelative(seek_step)),
            "SeekBackward" => self.handle_player_event(PlayerEvent::SeekRelative(-seek_step)),
            "VolumeUp" => {
                let v = (cur_vol + 5.0).clamp(0.0, 100.0);
                self.handle_player_event(PlayerEvent::SetVolume(v));
                let msg = format!("Volume {v:.0}%");
                if self.active_view.get() == AppViewMode::Library {
                    self.show_toast(&msg);
                } else {
                    self.player_view.show_hud(msg);
                }
            }
            "VolumeDown" => {
                let v = (cur_vol - 5.0).clamp(0.0, 100.0);
                self.handle_player_event(PlayerEvent::SetVolume(v));
                let msg = format!("Volume {v:.0}%");
                if self.active_view.get() == AppViewMode::Library {
                    self.show_toast(&msg);
                } else {
                    self.player_view.show_hud(msg);
                }
            }
            "SyncOffsetMinus" => {
                let next = {
                    let mut c = self.config.write();
                    c.global_offset_ms = (c.global_offset_ms - 10).clamp(-500, 500);
                    c.global_offset_ms
                };
                self.player_view.show_hud(format!("Sync Offset {next:+} ms"));
                self.save_config();
            }
            "SyncOffsetPlus" => {
                let next = {
                    let mut c = self.config.write();
                    c.global_offset_ms = (c.global_offset_ms + 10).clamp(-500, 500);
                    c.global_offset_ms
                };
                self.player_view.show_hud(format!("Sync Offset {next:+} ms"));
                self.save_config();
            }
            "FrameStepBack" => self.handle_player_event(PlayerEvent::FrameStepBack),
            "FrameStepForward" => self.handle_player_event(PlayerEvent::FrameStepForward),
            "ToggleRepeat" => self.handle_player_event(PlayerEvent::CycleRepeatMode),
            "Screenshot" => self.handle_player_event(PlayerEvent::TakeScreenshot),
            "NextTrack" => self.step_playlist(true),
            "PrevTrack" => self.step_playlist(false),
            "SpeedDown" | "SpeedUp" => {
                const STEPS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
                let cur = self
                    .embedded_player
                    .borrow()
                    .as_ref()
                    .map(|p| p.get_speed())
                    .unwrap_or(1.0);
                let next = if action == "SpeedUp" {
                    STEPS.iter().copied().find(|s| *s > cur + 0.01)
                } else {
                    STEPS.iter().rev().copied().find(|s| *s < cur - 0.01)
                };
                if let Some(spd) = next {
                    self.handle_player_event(PlayerEvent::SetSpeed(spd));
                }
            }
            "EditPath" => {
                self.switch_view(AppViewMode::Library);
                self.library_view.focus_path_bar();
            }
            _ => {}
        }
    }

    fn wire_events(self: &Rc<Self>) {
        let w1 = Rc::downgrade(self);
        self.library_view.connect_event(move |ev| {
            if let Some(this) = w1.upgrade() {
                this.handle_library_event(ev);
            }
        });

        let w2 = Rc::downgrade(self);
        self.player_view.connect_event(move |ev| {
            if let Some(this) = w2.upgrade() {
                this.handle_player_event(ev);
            }
        });

        let w3 = Rc::downgrade(self);
        self.inspector.connect_event(move |ev| {
            if let Some(this) = w3.upgrade() {
                this.handle_inspector_event(ev);
            }
        });
    }

    fn activate_haptic_mute(&self, combo: KeyCombo) {
        if self.active_mute_combo.get().is_some() {
            return;
        }
        self.active_mute_combo.set(Some(combo));
        self.sync_worker.set_haptic_muted(true);
        if self.active_view.get() == AppViewMode::Player {
            self.player_view.show_hud("Haptics Muted");
        }
    }

    fn release_haptic_mute(&self) {
        if self.active_mute_combo.take().is_none() {
            return;
        }
        self.sync_worker.set_haptic_muted(false);
        if self.active_view.get() == AppViewMode::Player && !self.sync_worker.is_panic() {
            self.player_view.show_hud("Haptics Resumed");
        }
    }

    fn setup_keyboard_shortcuts(self: &Rc<Self>) {
        let ctrl = gtk4::EventControllerKey::new();
        ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);

        ctrl.connect_key_pressed(move |_, keyval, _, state| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };

            let focus_is_text = gtk4::prelude::GtkWindowExt::focus(&this.window).is_some_and(|w| {
                w.is::<gtk4::Text>()
                    || w.is::<gtk4::TextView>()
                    || w.ancestor(gtk4::Entry::static_type()).is_some()
                    || w.ancestor(gtk4::SearchEntry::static_type()).is_some()
                    || w.ancestor(gtk4::SpinButton::static_type()).is_some()
            });

            let has_ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let has_shift = state.contains(gdk::ModifierType::SHIFT_MASK);

            // Global app shortcuts (always active)
            if has_ctrl && (keyval == gdk::Key::k || keyval == gdk::Key::K) {
                this.release_haptic_mute();
                this.open_command_palette();
                return glib::Propagation::Stop;
            }
            if has_ctrl && keyval == gdk::Key::comma {
                this.release_haptic_mute();
                this.open_settings_dialog();
                return glib::Propagation::Stop;
            }
            if has_ctrl && (keyval == gdk::Key::question || (has_shift && keyval == gdk::Key::slash))
            {
                this.release_haptic_mute();
                let cfg = this.config.read().clone();
                present_shortcuts_window(this.window.upcast_ref(), &cfg);
                return glib::Propagation::Stop;
            }
            if has_ctrl && (keyval == gdk::Key::f || keyval == gdk::Key::F) {
                this.release_haptic_mute();
                this.switch_view(AppViewMode::Library);
                this.library_view.toggle_search();
                return glib::Propagation::Stop;
            }
            if keyval == gdk::Key::F12 {
                this.release_haptic_mute();
                present_debug_console(this.window.upcast_ref());
                return glib::Propagation::Stop;
            }

            // While a modal AdwDialog (Preferences, AI, Palette, Console…) is open, never hijack its keys.
            if libadwaita::prelude::AdwApplicationWindowExt::visible_dialog(&this.window).is_some() {
                this.release_haptic_mute();
                return glib::Propagation::Proceed;
            }

            if keyval == gdk::Key::Escape && !has_shift {
                if focus_is_text {
                    return glib::Propagation::Proceed;
                }
                if this.window.is_fullscreen() {
                    this.window.set_fullscreened(false);
                    return glib::Propagation::Stop;
                }
                if this.active_view.get() == AppViewMode::Player {
                    if this.player_view.is_inspector_open() {
                        this.player_view.close_inspector();
                    } else {
                        this.switch_view(AppViewMode::Library);
                    }
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            // Do not hijack plain typing while inside an Entry/SearchEntry/SpinButton
            if focus_is_text && !has_ctrl {
                return glib::Propagation::Proceed;
            }

            // Built-in Library directory navigation shortcuts (Alt+Left / Alt+Right / Alt+Up)
            if this.active_view.get() == AppViewMode::Library
                && state.contains(gdk::ModifierType::ALT_MASK)
                && !has_ctrl
                && !has_shift
            {
                match keyval {
                    gdk::Key::Left => {
                        this.handle_library_event(LibraryEvent::NavigateBack);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Right => {
                        this.handle_library_event(LibraryEvent::NavigateForward);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up => {
                        this.handle_library_event(LibraryEvent::NavigateUp);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            let matched_action = {
                let kb = this.compiled_keys.borrow();
                KEYBINDING_ACTIONS
                    .iter()
                    .find_map(|&(action_id, _)| {
                        kb.matches_action(action_id, keyval, state)
                            .then_some(action_id)
                    })
            };
            if let Some(action_id) = matched_action {
                // Library-safe subset vs Player shortcuts
                let allowed = match this.active_view.get() {
                    AppViewMode::Library => matches!(
                        action_id,
                        "OpenFile"
                            | "EditPath"
                            | "PanicStop"
                            | "ToggleOrgasm"
                            | "MuteHaptics"
                            | "Fullscreen"
                            | "PlayPause"
                            | "Mute"
                            | "VolumeUp"
                            | "VolumeDown"
                            | "NextTrack"
                            | "PrevTrack"
                    ),
                    AppViewMode::Player => true,
                };
                if allowed {
                    if action_id == "MuteHaptics" {
                        if let Some(combo) = this
                            .compiled_keys
                            .borrow()
                            .matching_combo("MuteHaptics", keyval, state)
                        {
                            this.activate_haptic_mute(combo);
                        }
                    } else {
                        this.execute_keybinding_action(action_id);
                    }
                    return glib::Propagation::Stop;
                }
            }

            glib::Propagation::Proceed
        });

        let weak_rel = Rc::downgrade(self);
        ctrl.connect_key_released(move |_, keyval, _, _| {
            let Some(this) = weak_rel.upgrade() else {
                return;
            };
            if let Some(combo) = this.active_mute_combo.get() {
                if combo.is_released_by(keyval) {
                    this.release_haptic_mute();
                }
            }
        });

        let weak_active = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |win| {
            if !win.is_active() {
                if let Some(this) = weak_active.upgrade() {
                    this.release_haptic_mute();
                }
            }
        });

        self.window.add_controller(ctrl);
    }

    fn setup_drag_and_drop(self: &Rc<Self>) {
        let drop = gtk4::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);

        {
            let rev = self.drop_overlay_revealer.clone();
            drop.connect_enter(move |_, _, _| {
                rev.set_reveal_child(true);
                gdk::DragAction::COPY
            });
        }
        {
            let rev = self.drop_overlay_revealer.clone();
            drop.connect_leave(move |_| {
                rev.set_reveal_child(false);
            });
        }
        {
            let rev = self.drop_overlay_revealer.clone();
            let weak = Rc::downgrade(self);
            drop.connect_drop(move |_, val, _, _| {
                rev.set_reveal_child(false);
                let Some(this) = weak.upgrade() else {
                    return false;
                };
                if let Ok(file_list) = val.get::<gdk::FileList>() {
                    let paths: Vec<PathBuf> =
                        file_list.files().into_iter().filter_map(|f| f.path()).collect();
                    if let Some((first, rest)) = paths.split_first() {
                        this.open_external_path(first);
                        if !rest.is_empty() {
                            let extra: Vec<MediaItem> = rest
                                .iter()
                                .filter(|p| p.is_file() && is_media_file(p))
                                .filter_map(|p| {
                                    this.library
                                        .resolve_media_item_cached(p)
                                        .or_else(|| MediaItem::from_video_path(p))
                                })
                                .collect();
                            if !extra.is_empty() {
                                let n = extra.len();
                                this.playlist.borrow_mut().extend(extra);
                                this.show_toast(&format!("Queued {n} more dropped file(s)"));
                            }
                        }
                        return true;
                    }
                } else if let Ok(file) = val.get::<gio::File>() {
                    if let Some(path) = file.path() {
                        this.open_external_path(&path);
                        return true;
                    }
                }
                false
            });
        }

        self.window.add_controller(drop);
    }

    fn setup_close_handler(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(this) = weak.upgrade() {
                this.save_current_resume_position();
                this.save_config();
                this.config_saver.flush_blocking();
            }
            glib::Propagation::Proceed
        });
    }

    fn start_tick_loop(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            this.on_tick();
            glib::ControlFlow::Continue
        });
    }

    fn on_tick(self: &Rc<Self>) {
        // 1. Poll mpv telemetry + flush coalesced scrub seeks + detect EOF
        let mut eof_path_to_handle: Option<PathBuf> = None;
        let snapshot = if let Some(ref mut player) = *self.embedded_player.borrow_mut() {
            let snap = player.poll_snapshot();
            self.mpv_ctrl.update_from_embedded(
                snap.current_file.clone(),
                snap.position_secs,
                snap.duration_secs,
                snap.paused,
                snap.speed,
                snap.buffering,
            );

            if snap.eof_reached && !self.is_scrubbing.get() {
                if let Some(ref p) = snap.current_file {
                    if self.last_eof_handled.borrow().as_ref() != Some(p) {
                        eof_path_to_handle = Some(p.clone());
                    }
                }
            }
            Some(snap)
        } else {
            None
        };

        if let Some(eof_path) = eof_path_to_handle {
            *self.last_eof_handled.borrow_mut() = Some(eof_path.clone());
            self.handle_eof(&eof_path);
        }

        // Throttled resume position persistence (every 5 seconds during active playback)
        if self.last_resume_save.get().elapsed() >= Duration::from_secs(5) {
            self.last_resume_save.set(Instant::now());
            self.save_current_resume_position();
        }

        // 2. Drain background AI generator completion notifications
        while let Ok(ev) = self.ai_rx.borrow_mut().try_recv() {
            match ev {
                AiEvent::Finished(Ok(res)) => {
                    let _ = self
                        .sync_worker
                        .set_active_primary_script_if_current(&res.video_path, &res.output_path);
                    self.library.refresh_async();
                    self.library_view.invalidate_content();
                    let name = res
                        .video_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("video");
                    self.show_toast(&format!(
                        "AI script ready for {name} ({:.0} BPM, {} keyframes)",
                        res.bpm, res.keyframes
                    ));
                }
                AiEvent::Finished(Err((vid, err))) => {
                    let name = vid
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("video");
                    self.show_toast(&format!("AI generation failed for {name}: {err}"));
                }
            }
        }

        // 3. Background thumbnail / library refresh notifications
        if self.library_dirty.swap(false, Ordering::AcqRel) {
            self.library_view.invalidate_content();
        }
        if self.thumbs_dirty.swap(false, Ordering::AcqRel) {
            self.library_view.refresh_pending_posters();
            self.player_view.refresh_timeline_hover(&self.thumbnails);
        }

        // 4. Refresh active view widgets
        let cfg = self.config.read().clone();
        let metrics = self.sync_worker.get_metrics();
        let intiface_rev = self.intiface.state_revision();
        {
            let mut cached = self.cached_intiface.borrow_mut();
            if cached.0 != intiface_rev {
                *cached = (intiface_rev, self.intiface.get_state());
            }
        }
        let intiface_state = self.cached_intiface.borrow().1.clone();
        let is_panic = self.sync_worker.is_panic();
        let is_haptic_muted = self.sync_worker.is_haptic_muted();
        let is_orgasm_mode = self.sync_worker.is_orgasm_mode();

        match self.active_view.get() {
            AppViewMode::Library => {
                let lib_state = self.library.get_state();
                self.library_view.refresh(&cfg, &lib_state);

                let status = self.mpv_ctrl.get_status();
                self.library_view.update_mini_player(
                    status.current_file.as_deref(),
                    &metrics.current_title,
                    status.position_secs,
                    status.duration_secs,
                    status.paused,
                    metrics.has_primary_script,
                );
            }
            AppViewMode::Player => {
                self.player_view.refresh(
                    &cfg,
                    snapshot.as_ref(),
                    &intiface_state,
                    &metrics,
                    is_panic,
                    is_haptic_muted,
                    is_orgasm_mode,
                    self.window.is_fullscreen(),
                );

                if self.player_view.is_inspector_open() {
                    let queue = self.playlist.borrow();
                    self.inspector.refresh(
                        &cfg,
                        &intiface_state,
                        &metrics,
                        is_panic,
                        is_orgasm_mode,
                        &queue,
                        self.current_playlist_idx.get(),
                    );
                }
            }
        }
    }

    fn handle_eof(self: &Rc<Self>, eof_path: &Path) {
        let queue_len = self.playlist.borrow().len();
        let cur_idx = self.current_playlist_idx.get();
        let (shuffle, repeat_mode, auto_next) = {
            let c = self.config.read();
            (c.shuffle_mode, c.repeat_mode, c.auto_next_on_eof)
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(0);

        match resolve_eof_action(queue_len, cur_idx, shuffle, repeat_mode, auto_next, seed) {
            EofAction::Stop => {
                self.config.write().resume_history.remove(eof_path);
                self.save_config();
            }
            EofAction::LoopFromStart => {
                if let Some(ref mut p) = *self.embedded_player.borrow_mut() {
                    let _ = p.seek(0.0);
                    let _ = p.play();
                }
                *self.last_eof_handled.borrow_mut() = None;
            }
            EofAction::PlayIndex(next_idx) => {
                self.config.write().resume_history.remove(eof_path);
                self.play_track_at(next_idx);
            }
        }
    }
}
