use crate::ai_generator::{AiGenerator, AiJobParams, AiJobResult, AiJobState, AiStylePreset};
use crate::config::AppConfig;
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::IntifaceClient;
use crate::library::{LibraryManager, MediaItem};
use crate::mpv_controller::MpvController;
use crate::sync_worker::SyncWorker;
use crate::thumbnails::ThumbnailManager;
use crate::ui::calibration_drawer::{CalibrationDrawer, RightDrawerTab};
use crate::ui::debug_console::{log, DebugConsoleState, LogLevel, LogSubsystem};
use crate::ui::library_view::{LibraryEvent, LibraryView, LibraryViewState};
use crate::ui::osd::OsdController;
use crate::ui::player_view::{PlayerEvent, PlayerView};
use crate::ui::theme::{COLOR_CANVAS, COLOR_CYAN, COLOR_EMERALD};
use eframe::egui::{self, Color32, Frame, RichText};
use parking_lot::RwLock;
use rand::Rng;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum AiEvent {
    Started {
        video_path: PathBuf,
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

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum AppMode {
    Library,
    Player,
}

pub struct FunsyncApp {
    config: Arc<RwLock<AppConfig>>,
    library: Arc<LibraryManager>,
    mpv: Arc<MpvController>,
    intiface: Arc<IntifaceClient>,
    worker: Arc<SyncWorker>,
    thumbnails: Arc<ThumbnailManager>,
    gl: Option<Arc<glow::Context>>,
    embedded_player: Option<EmbeddedPlayer>,
    playback_history: Vec<PathBuf>,
    pending_canvas_click: Option<Instant>,
    current_playlist: Vec<PathBuf>,
    current_playlist_index: usize,
    volume: f64,
    last_volume_hud: Option<(Instant, f64)>,
    is_fullscreen: bool,
    app_mode: AppMode,
    calibration_drawer_open: bool,
    picture_popover_open: bool,
    search_query: String,
    filter_only_scripts: bool,
    filter_only_favorites: bool,
    selected_playlist: Option<String>,
    library_view_state: LibraryViewState,
    status_message: Option<(String, Instant)>,
    ai_generator: Arc<AiGenerator>,
    ai_dialog_open: bool,
    ai_dialog_video: Option<PathBuf>,
    ai_dialog_variant: String,
    ai_dialog_preset: AiStylePreset,
    ai_dialog_params: AiJobParams,
    ai_event_tx: std::sync::mpsc::Sender<AiEvent>,
    ai_event_rx: std::sync::mpsc::Receiver<AiEvent>,
    egui_ctx: egui::Context,
    pub osd: OsdController,
    pub right_drawer_tab: RightDrawerTab,
    pub show_debug_console: bool,
    pub debug_console: DebugConsoleState,
}

impl FunsyncApp {
    pub fn new(
        cc: &eframe::CreationContext,
        config: Arc<RwLock<AppConfig>>,
        library: Arc<LibraryManager>,
        mpv: Arc<MpvController>,
        intiface: Arc<IntifaceClient>,
        worker: Arc<SyncWorker>,
        thumbnails: Arc<ThumbnailManager>,
    ) -> Self {
        let gl = cc.gl.clone();
        let embedded_player = if let Some(ref gl_ctx) = gl {
            match EmbeddedPlayer::new(gl_ctx, 1280, 720) {
                Ok(mut player) => {
                    player.set_wakeup_callback(cc.egui_ctx.clone());
                    {
                        let cfg = config.read();
                        player.set_brightness(cfg.video_brightness);
                        player.set_contrast(cfg.video_contrast);
                        player.set_gamma(cfg.video_gamma);
                        player.set_saturation(cfg.video_saturation);
                        player.set_deband(cfg.video_deband);
                    }
                    Some(player)
                }
                Err(e) => {
                    eprintln!("⚠️ Failed to initialize embedded libmpv player: {e}");
                    None
                }
            }
        } else {
            None
        };

        crate::ui::theme::apply_theme(&cc.egui_ctx, config.read().theme_preset);

        let (ai_event_tx, ai_event_rx) = std::sync::mpsc::channel();
        let egui_ctx = cc.egui_ctx.clone();

        log(LogSubsystem::General, LogLevel::Info, "FunSync Player initialized.");

        Self {
            config,
            library,
            mpv,
            intiface,
            worker,
            thumbnails,
            gl,
            embedded_player,
            playback_history: Vec::new(),
            pending_canvas_click: None,
            current_playlist: Vec::new(),
            current_playlist_index: 0,
            volume: 100.0,
            last_volume_hud: None,
            is_fullscreen: false,
            app_mode: AppMode::Library,
            calibration_drawer_open: false,
            picture_popover_open: false,
            search_query: String::new(),
            filter_only_scripts: false,
            filter_only_favorites: false,
            selected_playlist: None,
            library_view_state: LibraryViewState::default(),
            status_message: None,
            ai_generator: Arc::new(AiGenerator::new()),
            ai_dialog_open: false,
            ai_dialog_video: None,
            ai_dialog_variant: "ai".to_string(),
            ai_dialog_preset: AiStylePreset::Balanced,
            ai_dialog_params: AiJobParams::default(),
            ai_event_tx,
            ai_event_rx,
            egui_ctx,
            osd: OsdController::new(),
            right_drawer_tab: RightDrawerTab::Toys,
            show_debug_console: false,
            debug_console: DebugConsoleState::new(),
        }
    }

    pub fn open_ai_generator_dialog(&mut self, video_path: PathBuf) {
        let scripts_dir = self.config.read().ai_scripts_dir.clone();
        let mut params = AiJobParams::new_for_video(&video_path, &scripts_dir, "ai");
        AiStylePreset::Balanced.apply_to_params(&mut params);
        self.ai_dialog_video = Some(video_path);
        self.ai_dialog_variant = "ai".to_string();
        self.ai_dialog_preset = AiStylePreset::Balanced;
        self.ai_dialog_params = params;
        self.ai_dialog_open = true;
        if !self.ai_generator.is_running() {
            self.ai_generator.reset_state();
        }
    }

    pub fn start_ai_generation_job(
        &self,
        params: AiJobParams,
        ai_dir: PathBuf,
        replace_running: bool,
    ) -> Result<(), String> {
        let library = self.library.clone();
        let worker = self.worker.clone();
        let event_tx = self.ai_event_tx.clone();
        let egui_ctx = self.egui_ctx.clone();

        let started_video = params.video_path.clone();

        self.ai_generator.start_generation(
            params,
            ai_dir,
            replace_running,
            move |res: Result<AiJobResult, (PathBuf, String)>| {
                match res {
                    Ok(job_res) => {
                        library.rescan();
                        let _ = worker.set_active_primary_script_if_current(
                            &job_res.video_path,
                            &job_res.output_path,
                        );
                        let _ = event_tx.send(AiEvent::Success {
                            video_path: job_res.video_path,
                            output_path: job_res.output_path,
                            bpm: job_res.bpm,
                            keyframes: job_res.keyframes,
                            elapsed_secs: job_res.elapsed_secs,
                        });
                    }
                    Err((video_path, message)) => {
                        let _ = event_tx.send(AiEvent::Error {
                            video_path,
                            message,
                        });
                    }
                }
                egui_ctx.request_repaint();
            },
        )?;

        let _ = self.ai_event_tx.send(AiEvent::Started {
            video_path: started_video,
        });
        Ok(())
    }

    fn trigger_auto_ai_generation(&mut self, video_path: &Path) {
        if self.ai_generator.is_running_for(video_path) {
            return;
        }

        let (ai_dir, scripts_dir) = {
            let cfg = self.config.read();
            (cfg.ai_generator_dir.clone(), cfg.ai_scripts_dir.clone())
        };

        if !ai_dir.join("infer.py").exists() {
            self.osd.show_toast(
                "⚠️",
                "AI infer.py not found. Configure in Settings drawer.",
                Color32::from_rgb(248, 113, 113),
            );
            return;
        }

        let mut params = AiJobParams::new_for_video(video_path, &scripts_dir, "ai");
        self.ai_dialog_preset.apply_to_params(&mut params);

        let video_name = video_path.file_name().and_then(|s| s.to_str()).unwrap_or("video");
        log(
            LogSubsystem::General,
            LogLevel::Info,
            format!("Auto AI generating funscript in background for '{video_name}'..."),
        );

        if let Err(e) = self.start_ai_generation_job(params, ai_dir, true) {
            log(
                LogSubsystem::General,
                LogLevel::Error,
                format!("Auto AI start failed: {e}"),
            );
        }
    }

    fn maybe_trigger_auto_ai_for_active_video(&mut self, video_path: &Path) {
        if !self.config.read().auto_ai_funscript {
            return;
        }
        let metrics = self.worker.get_metrics();
        let has_any_script = metrics.has_primary_script
            || metrics.has_edge_script
            || metrics.has_gush_script
            || !metrics.available_scripts.is_empty();
        if !has_any_script {
            self.trigger_auto_ai_generation(video_path);
        }
    }

    fn play_video_path(&mut self, video_path: &Path) {
        let central_dir = self.config.read().ai_scripts_dir.clone();
        let state = self.library.get_state();
        if let Some(item) = state.items.iter().find(|it| it.video_path == video_path) {
            self.play_media_item(&item.clone());
        } else if let Some(item) =
            MediaItem::from_video_path_with_central(video_path, Some(&central_dir))
        {
            self.play_media_item(&item);
        } else {
            let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
            let is_hidden = video_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with('.'))
                .unwrap_or(false);
            let item = MediaItem {
                id: video_path.to_string_lossy().to_string(),
                title: stem.to_string(),
                video_path: video_path.to_path_buf(),
                primary_funscript: None,
                edge_funscript: None,
                gush_funscript: None,
                subtitle_path: None,
                file_size_bytes: 0,
                modified_time_ms: 0,
                duration_secs: None,
                available_funscripts: Vec::new(),
                axis_scripts: std::collections::HashMap::new(),
                is_hidden,
            };
            self.play_media_item(&item);
        }
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        let text = msg.into();
        self.osd.show_toast("ℹ", &text, Color32::from_rgb(0, 240, 255));
        self.status_message = Some((text, Instant::now()));
    }

    fn get_active_items(&self) -> Vec<MediaItem> {
        let lib_state = self.library.get_state();
        let cfg = self.config.read();
        let q = self.search_query.to_lowercase();

        let base_items: Vec<MediaItem> = if self.filter_only_favorites {
            cfg.favorites
                .iter()
                .filter_map(|p| MediaItem::from_video_path_with_central(p, Some(&cfg.ai_scripts_dir)))
                .collect()
        } else if let Some(ref pl) = self.selected_playlist {
            cfg.playlists
                .get(pl)
                .map(|list| {
                    list.iter()
                        .filter_map(|p| MediaItem::from_video_path_with_central(p, Some(&cfg.ai_scripts_dir)))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            lib_state.items.clone()
        };

        let mut filtered: Vec<MediaItem> = base_items
            .into_iter()
            .filter(|item| {
                let matches_q = q.is_empty() || item.title.to_lowercase().contains(&q);
                let matches_script = !self.filter_only_scripts
                    || item.primary_funscript.is_some()
                    || item.edge_funscript.is_some()
                    || item.gush_funscript.is_some();
                matches_q && matches_script
            })
            .collect();

        LibraryManager::sort_items(&mut filtered, cfg.sort_by);
        filtered
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.is_fullscreen = fs;
        }
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
    }

    fn play_media_item(&mut self, item: &MediaItem) {
        // Record currently playing video in playback history if changing video
        if let Some(player) = &self.embedded_player {
            if let Some(cur_path) = player.get_path() {
                if cur_path != item.video_path && self.playback_history.last() != Some(&cur_path) {
                    self.playback_history.push(cur_path);
                }
            }
        }

        let active_items = self.get_active_items();
        self.current_playlist = active_items.iter().map(|it| it.video_path.clone()).collect();
        self.current_playlist_index = self.current_playlist.iter().position(|p| p == &item.video_path).unwrap_or(0);

        self.worker.update_active_scripts_for_path(&item.video_path);

        {
            let mut cfg = self.config.read().clone();
            cfg.add_recent_file(item.video_path.clone());
            *self.config.write() = cfg.clone();
            let _ = cfg.save();
        }

        if let Some(player) = &mut self.embedded_player {
            self.mpv.stop_external();
            if let Err(e) = player.load_file(&item.video_path) {
                self.set_status(format!("Error loading video in embedded player: {e}"));
                return;
            }
            {
                let cfg = self.config.read();
                player.set_brightness(cfg.video_brightness);
                player.set_contrast(cfg.video_contrast);
                player.set_gamma(cfg.video_gamma);
                player.set_saturation(cfg.video_saturation);
                player.set_deband(cfg.video_deband);
            }
            let _ = player.set_volume(self.volume);
            self.app_mode = AppMode::Player;
            self.set_status(format!("Playing '{}'", item.title));
        }

        self.maybe_trigger_auto_ai_for_active_video(&item.video_path);
    }

    fn play_next(&mut self) {
        if self.current_playlist.is_empty() {
            let items = self.get_active_items();
            self.current_playlist = items.iter().map(|it| it.video_path.clone()).collect();
        }

        if self.current_playlist.is_empty() {
            return;
        }

        // Record current video into playback history
        if let Some(player) = &self.embedded_player {
            if let Some(cur_path) = player.get_path() {
                if self.playback_history.last() != Some(&cur_path) {
                    self.playback_history.push(cur_path);
                }
            }
        }

        if self.config.read().shuffle_mode {
            let mut rng = rand::thread_rng();
            self.current_playlist_index = rng.gen_range(0..self.current_playlist.len());
        } else {
            self.current_playlist_index = (self.current_playlist_index + 1) % self.current_playlist.len();
        }

        let target = self.current_playlist[self.current_playlist_index].clone();
        self.worker.update_active_scripts_for_path(&target);

        if let Some(player) = &mut self.embedded_player {
            let _ = player.load_file(&target);
            let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
            self.set_status(format!("Next: {stem}"));
            self.maybe_trigger_auto_ai_for_active_video(&target);
        }
    }

    fn play_prev(&mut self) {
        if self.current_playlist.is_empty() {
            let items = self.get_active_items();
            self.current_playlist = items.iter().map(|it| it.video_path.clone()).collect();
        }

        if self.current_playlist.is_empty() {
            return;
        }

        // 1. Check history stack first: guarantees previous video is returned even in shuffle mode
        let target = if let Some(prev) = self.playback_history.pop() {
            if let Some(idx) = self.current_playlist.iter().position(|p| p == &prev) {
                self.current_playlist_index = idx;
            }
            prev
        } else {
            self.current_playlist_index = if self.current_playlist_index == 0 {
                self.current_playlist.len() - 1
            } else {
                self.current_playlist_index - 1
            };
            self.current_playlist[self.current_playlist_index].clone()
        };

        self.worker.update_active_scripts_for_path(&target);

        if let Some(player) = &mut self.embedded_player {
            let _ = player.load_file(&target);
            let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
            self.set_status(format!("Previous: {stem}"));
            self.maybe_trigger_auto_ai_for_active_video(&target);
        }
    }

    fn play_random(&mut self) {
        let items = self.get_active_items();
        if items.is_empty() {
            self.set_status("No videos available to shuffle play!");
            return;
        }
        let mut rng = rand::thread_rng();
        let idx = rng.gen_range(0..items.len());
        self.config.write().shuffle_mode = true;
        let _ = self.config.write().save();
        self.play_media_item(&items[idx].clone());
    }

    fn seek_relative(&mut self, offset_secs: f64) {
        if let Some(player) = &mut self.embedded_player {
            let cur = player.get_time_pos().unwrap_or(0.0);
            let _ = player.seek((cur + offset_secs).max(0.0));
            if player.is_paused() {
                self.worker.pause_sync();
            }
        }
    }

    fn seek_absolute(&mut self, target_secs: f64) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.seek(target_secs.max(0.0));
            if player.is_paused() {
                self.worker.pause_sync();
            }
        }
    }

    fn toggle_pause(&mut self) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.toggle_pause();
            let paused = player.is_paused();
            self.mpv.update_from_embedded(
                player.get_path(),
                player.get_time_pos().unwrap_or(0.0),
                player.get_duration().unwrap_or(0.0),
                paused,
                player.get_speed(),
                player.is_paused_for_cache(),
            );
            if paused {
                self.worker.pause_sync();
            }
        }
    }

    fn set_speed(&mut self, speed: f64) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.set_speed(speed);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        self.mpv.set_volume(self.volume as i64);
        if let Some(player) = &mut self.embedded_player {
            let _ = player.set_volume(self.volume);
        }
        self.last_volume_hud = Some((Instant::now(), self.volume));
    }

    fn adjust_volume(&mut self, delta: f64) {
        self.set_volume(self.volume + delta);
    }

    fn toggle_shuffle(&mut self) {
        let mut cfg = self.config.write();
        cfg.shuffle_mode = !cfg.shuffle_mode;
        let sm = cfg.shuffle_mode;
        let _ = cfg.save();
        self.osd.show_toast("🔀", if sm { "Shuffle: ON" } else { "Shuffle: OFF" }, Color32::from_rgb(168, 85, 247));
    }

    fn handle_player_event(&mut self, ctx: &egui::Context, event: PlayerEvent) {
        match event {
            PlayerEvent::ReturnToLibrary => {
                self.app_mode = AppMode::Library;
            }
            PlayerEvent::TogglePause => {
                self.pending_canvas_click = None;
                self.toggle_pause();
                let p = self.worker.get_metrics().is_playing;
                self.osd.show_toast(if p { "▶" } else { "⏸" }, if p { "Playing" } else { "Paused" }, COLOR_CYAN);
            }
            PlayerEvent::CanvasSingleClick => {
                self.pending_canvas_click = Some(Instant::now());
            }
            PlayerEvent::SeekAbsolute(s) => {
                self.seek_absolute(s);
            }
            PlayerEvent::SetVolume(v) => {
                self.set_volume(v);
            }
            PlayerEvent::AdjustVolume(d) => {
                self.adjust_volume(d);
            }
            PlayerEvent::ToggleFullscreen => {
                self.pending_canvas_click = None;
                self.toggle_fullscreen(ctx);
                self.osd.show_toast("⛶", if self.is_fullscreen { "Fullscreen" } else { "Windowed" }, Color32::WHITE);
            }
            PlayerEvent::PlayNext => {
                self.play_next();
            }
            PlayerEvent::PlayPrev => {
                self.play_prev();
            }
            PlayerEvent::ToggleShuffle => {
                self.toggle_shuffle();
            }
            PlayerEvent::SetSpeed(spd) => {
                self.set_speed(spd);
                self.osd.show_toast("⚡", &format!("Speed: {:.2}x", spd), Color32::WHITE);
            }
            PlayerEvent::ToggleToysDrawer => {
                if self.calibration_drawer_open && self.right_drawer_tab == RightDrawerTab::Toys {
                    self.calibration_drawer_open = false;
                } else {
                    self.calibration_drawer_open = true;
                    self.right_drawer_tab = RightDrawerTab::Toys;
                }
            }
            PlayerEvent::TogglePicturePopover => {
                if self.calibration_drawer_open && self.right_drawer_tab == RightDrawerTab::Shaders {
                    self.calibration_drawer_open = false;
                } else {
                    self.calibration_drawer_open = true;
                    self.right_drawer_tab = RightDrawerTab::Shaders;
                }
            }
            PlayerEvent::OpenAiDialog(video_path) => {
                self.open_ai_generator_dialog(video_path);
            }
            PlayerEvent::TogglePanic => {
                self.worker.toggle_panic();
                if self.worker.is_panic() {
                    self.set_status("Emergency stop engaged! Toys stopped.");
                } else {
                    self.set_status("Toys resumed.");
                }
            }
            PlayerEvent::SwitchScript(script_path) => {
                if let Some(ref vid_path) = self.worker.get_metrics().current_video_path {
                    let _ = self.worker.set_active_primary_script(vid_path, &script_path);
                    {
                        let mut cfg = self.config.write();
                        cfg.selected_scripts.insert(vid_path.clone(), script_path.clone());
                        let _ = cfg.save();
                    }
                    let s_name = script_path.file_name().unwrap_or_default().to_string_lossy();
                    self.set_status(format!("Switched funscript to {s_name}"));
                }
            }
            PlayerEvent::SetScrubbing(scrub) => {
                self.worker.set_scrubbing(scrub);
            }
        }
    }

    fn handle_library_event(&mut self, event: LibraryEvent) {
        match event {
            LibraryEvent::PlayItem(item) => {
                self.play_media_item(&item);
            }
            LibraryEvent::PlayRandom => {
                self.play_random();
            }
            LibraryEvent::OpenAiDialog(p) => {
                self.open_ai_generator_dialog(p);
            }
            LibraryEvent::ToggleFavorite(p) => {
                let mut cfg = self.config.write();
                if cfg.favorites.contains(&p) {
                    cfg.favorites.remove(&p);
                } else {
                    cfg.favorites.insert(p);
                }
                let _ = cfg.save();
            }
            LibraryEvent::AddToPlaylist { video, playlist } => {
                let mut added = false;
                {
                    let mut cfg = self.config.write();
                    let list = cfg.playlists.entry(playlist.clone()).or_default();
                    if !list.contains(&video) {
                        list.push(video);
                        let _ = cfg.save();
                        added = true;
                    }
                }
                if added {
                    self.set_status(format!("Added to playlist '{playlist}'"));
                }
            }
            LibraryEvent::RemoveFromPlaylist { video, playlist } => {
                let mut removed = false;
                {
                    let mut cfg = self.config.write();
                    if let Some(list) = cfg.playlists.get_mut(&playlist) {
                        let initial = list.len();
                        list.retain(|p| p != &video);
                        if list.len() < initial {
                            removed = true;
                            let _ = cfg.save();
                        }
                    }
                }
                if removed {
                    self.set_status(format!("Removed from playlist '{playlist}'"));
                    self.osd.show_toast("×", &format!("Removed from '{playlist}'"), Color32::from_rgb(248, 113, 113));
                }
            }
            LibraryEvent::RevealInFileManager(path) => {
                let target = if path.is_file() {
                    path.parent().unwrap_or(&path).to_path_buf()
                } else {
                    path
                };
                #[cfg(target_os = "linux")]
                let _ = std::process::Command::new("xdg-open").arg(target).spawn();
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("explorer").arg(target).spawn();
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(target).spawn();
            }
            LibraryEvent::CreatePlaylist(name) => {
                let mut cfg = self.config.write();
                cfg.playlists.entry(name.clone()).or_default();
                let _ = cfg.save();
                self.selected_playlist = Some(name);
            }
            LibraryEvent::DeletePlaylist(name) => {
                let mut cfg = self.config.write();
                cfg.playlists.remove(&name);
                let _ = cfg.save();
                if self.selected_playlist.as_deref() == Some(&name) {
                    self.selected_playlist = None;
                }
            }
            LibraryEvent::SelectPlaylist(name) => {
                self.selected_playlist = name;
                self.filter_only_favorites = false;
            }
            LibraryEvent::SetFilterOnlyFavorites(fav) => {
                self.filter_only_favorites = fav;
                if fav {
                    self.selected_playlist = None;
                }
            }
            LibraryEvent::SetFilterOnlyScripts(scripts) => {
                self.filter_only_scripts = scripts;
            }
            LibraryEvent::SetSort(opt) => {
                let mut cfg = self.config.write();
                cfg.sort_by = opt;
                let _ = cfg.save();
            }
            LibraryEvent::SetViewMode(mode) => {
                let mut cfg = self.config.write();
                cfg.view_mode = mode;
                let _ = cfg.save();
            }
            LibraryEvent::TogglePause => {
                self.toggle_pause();
            }
            LibraryEvent::SeekAbsolute(s) => {
                self.seek_absolute(s);
            }
            LibraryEvent::ReturnToPlayer => {
                self.app_mode = AppMode::Player;
            }
            LibraryEvent::NavigateTo(dir) => {
                self.library.navigate_to(dir.clone());
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(dir.clone());
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.filter_only_favorites = false;
                self.set_status(format!("Opened folder '{}'", dir.display()));
            }
            LibraryEvent::NavigateUp => {
                self.library.navigate_up();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.filter_only_favorites = false;
            }
            LibraryEvent::NavigateBack => {
                self.library.navigate_back();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.filter_only_favorites = false;
            }
            LibraryEvent::NavigateForward => {
                self.library.navigate_forward();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.filter_only_favorites = false;
            }
            LibraryEvent::RefreshCurrentDir => {
                self.library.refresh();
                self.set_status("Refreshed folder");
            }
            LibraryEvent::PinFolder(folder) => {
                let mut cfg = self.config.read().clone();
                if !cfg.pinned_folders.contains(&folder) {
                    cfg.pinned_folders.push(folder.clone());
                    let _ = cfg.save();
                    *self.config.write() = cfg;
                    self.set_status(format!("Pinned folder '{}'", folder.display()));
                }
            }
            LibraryEvent::UnpinFolder(folder) => {
                let mut cfg = self.config.read().clone();
                cfg.pinned_folders.retain(|f| f != &folder);
                let _ = cfg.save();
                *self.config.write() = cfg;
                self.set_status(format!("Unpinned folder '{}'", folder.display()));
            }
            LibraryEvent::SetShowHidden(show) => {
                {
                    let mut cfg = self.config.write();
                    cfg.show_hidden_files = show;
                    let _ = cfg.save();
                }
                self.library.set_show_hidden(show);
                self.osd.show_toast(
                    "👁",
                    if show {
                        "Hidden Files: Shown"
                    } else {
                        "Hidden Files: Hidden"
                    },
                    COLOR_CYAN,
                );
            }
            LibraryEvent::SetAutoAiFunscript(enabled) => {
                {
                    let mut cfg = self.config.write();
                    cfg.auto_ai_funscript = enabled;
                    let _ = cfg.save();
                }
                self.osd.show_toast(
                    "✨",
                    if enabled {
                        "Auto AI Funscript: ON"
                    } else {
                        "Auto AI Funscript: OFF"
                    },
                    COLOR_CYAN,
                );
                let status_msg = if enabled {
                    "Auto AI Funscript enabled: Clicking unscripted videos will generate & play scripts in background"
                } else {
                    "Auto AI Funscript disabled"
                };
                self.status_message = Some((status_msg.to_string(), Instant::now()));
            }
        }
    }

    fn render_ai_generator_dialog(&mut self, ctx: &egui::Context) {
        if !self.ai_dialog_open {
            return;
        }

        let mut open = self.ai_dialog_open;
        let mut close_dialog = false;
        let job_state = self.ai_generator.get_state();

        egui::Window::new("✨ AI Beat-Synced Funscript Generator")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let Some(video_path) = self.ai_dialog_video.clone() else {
                    ui.label("No video selected for AI script generation.");
                    return;
                };

                let video_name = video_path.file_name().and_then(|s| s.to_str()).unwrap_or("video");

                match job_state {
                    AiJobState::Idle => {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Generate rhythm & beat-accurate funscripts directly from the video's audio track.").size(12.0).color(Color32::LIGHT_GRAY));
                            ui.add_space(8.0);

                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Target Video:").strong());
                                    ui.label(RichText::new(video_name).color(Color32::from_rgb(0, 229, 255)));
                                });
                                ui.label(RichText::new(video_path.to_string_lossy()).size(10.0).color(Color32::GRAY));
                            });

                            ui.add_space(8.0);

                            // Output funscript file selection
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.label(RichText::new("Output Funscript Configuration:").strong());
                                
                                let prev_variant = self.ai_dialog_variant.clone();
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut self.ai_dialog_variant, "ai".to_string(), "Dedicated AI Script (.ai.funscript)");
                                    ui.radio_value(&mut self.ai_dialog_variant, "primary".to_string(), "Primary Script (.funscript)");
                                });

                                let cur_scripts_dir = self.config.read().ai_scripts_dir.clone();
                                let mut dir_changed = false;

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Save Folder:").size(11.0).color(Color32::GRAY));
                                    ui.label(
                                        RichText::new(cur_scripts_dir.to_string_lossy())
                                            .size(11.0)
                                            .color(Color32::from_rgb(0, 229, 255)),
                                    );
                                    if ui
                                        .small_button("📂 Change...")
                                        .on_hover_text("Choose another central folder for AI scripts")
                                        .clicked()
                                    {
                                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                            {
                                                let mut cfg = self.config.write();
                                                cfg.ai_scripts_dir = folder.clone();
                                                let _ = cfg.save();
                                            }
                                            self.library.set_central_scripts_dir(folder);
                                            dir_changed = true;
                                        }
                                    }
                                });

                                if self.ai_dialog_variant != prev_variant || dir_changed {
                                    let scripts_dir = self.config.read().ai_scripts_dir.clone();
                                    self.ai_dialog_params = AiJobParams::new_for_video(
                                        &video_path,
                                        &scripts_dir,
                                        &self.ai_dialog_variant,
                                    );
                                    self.ai_dialog_preset.apply_to_params(&mut self.ai_dialog_params);
                                }

                                let out_name = self
                                    .ai_dialog_params
                                    .output_path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("");
                                let file_exists = self.ai_dialog_params.output_path.exists();
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Filename:").size(11.0).color(Color32::GRAY));
                                    ui.label(RichText::new(out_name).size(11.0).strong().color(Color32::WHITE));
                                    if file_exists {
                                        ui.label(RichText::new("⚠️ Overwrites existing file").size(10.0).color(Color32::from_rgb(255, 180, 50)));
                                    }
                                });
                            });

                            ui.add_space(8.0);

                            // Movement & Rhythm presets
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Rhythm & Motion Preset:").strong());
                                    egui::ComboBox::from_id_salt("ai_style_preset_combo")
                                        .selected_text(self.ai_dialog_preset.display_name())
                                        .show_ui(ui, |ui| {
                                            for preset in &AiStylePreset::ALL {
                                                if ui.selectable_value(&mut self.ai_dialog_preset, *preset, preset.display_name()).clicked() {
                                                    if *preset != AiStylePreset::Custom {
                                                        preset.apply_to_params(&mut self.ai_dialog_params);
                                                    }
                                                }
                                            }
                                        });
                                });

                                ui.label(RichText::new(self.ai_dialog_preset.description()).size(11.0).color(Color32::GRAY));
                                ui.add_space(4.0);

                                // Collapsible advanced tuning
                                ui.collapsing("⚙️ Advanced Tuning & Sliders", |ui| {
                                    let mut changed = false;
                                    ui.label(RichText::new("Silence Noise Gate (Energy Threshold):").size(11.0).strong());
                                    changed |= ui.add(egui::Slider::new(&mut self.ai_dialog_params.silence_thresh, 0.01..=0.10).step_by(0.005).text("Floor")).changed();

                                    ui.label(RichText::new("Minimum Stroke Height:").size(11.0).strong());
                                    changed |= ui.add(egui::Slider::new(&mut self.ai_dialog_params.min_stroke, 0.02..=0.30).step_by(0.01).text("Height")).changed();

                                    ui.label(RichText::new("Response Curve Exponent (Gamma):").size(11.0).strong());
                                    changed |= ui.add(egui::Slider::new(&mut self.ai_dialog_params.curve_power, 1.0..=3.0).step_by(0.1).text("Gamma")).changed();

                                    ui.label(RichText::new("Max Motor Velocity:").size(11.0).strong());
                                    changed |= ui.add(egui::Slider::new(&mut self.ai_dialog_params.max_speed, 200.0..=800.0).step_by(25.0).text("Units / sec")).changed();

                                    ui.label(RichText::new("Minimum Cadence Interval:").size(11.0).strong());
                                    changed |= ui.add(egui::Slider::new(&mut self.ai_dialog_params.min_interval_ms, 50..=300).step_by(10.0).text("ms")).changed();

                                    changed |= ui.checkbox(&mut self.ai_dialog_params.allow_bounce, "16th-Note Peak Bounce").changed();

                                    if changed {
                                        self.ai_dialog_preset = AiStylePreset::Custom;
                                        self.ai_dialog_params.preset = AiStylePreset::Custom;
                                    }
                                });
                            });

                            ui.add_space(10.0);

                            let ai_dir = self.config.read().ai_generator_dir.clone();
                            let engine_ok = ai_dir.join("infer.py").exists();

                            if !engine_ok {
                                ui.colored_label(Color32::from_rgb(255, 100, 100), format!("⚠️ Engine script not found at {}. Check Calibration drawer.", ai_dir.display()));
                            }

                            ui.horizontal(|ui| {
                                let btn_resp = ui.add_enabled(
                                    engine_ok,
                                    egui::Button::new(RichText::new("✨ Start AI Generation").color(Color32::BLACK).strong())
                                        .fill(Color32::from_rgb(0, 229, 255)),
                                );

                                if btn_resp.clicked() {
                                    let ai_dir = self.config.read().ai_generator_dir.clone();
                                    if let Err(e) = self.start_ai_generation_job(self.ai_dialog_params.clone(), ai_dir, false) {
                                        self.set_status(format!("Failed to start AI generation: {}", e));
                                    }
                                }

                                if ui.button("Cancel").clicked() {
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                    AiJobState::Running { video_path: ref running_vid, started_at, ref status_msg, .. } => {
                        let running_name = running_vid.file_name().and_then(|s| s.to_str()).unwrap_or("video");
                        ui.vertical_centered(|ui| {
                            ui.add_space(12.0);
                            ui.add(egui::Spinner::new().size(36.0));
                            ui.add_space(12.0);
                            ui.heading(RichText::new("Analyzing Audio & Generating Beat Funscript...").color(Color32::WHITE));
                            ui.label(RichText::new(running_name).size(12.0).strong().color(Color32::LIGHT_GRAY));
                            ui.label(RichText::new(status_msg).color(Color32::from_rgb(0, 229, 255)));
                            let elapsed = started_at.elapsed().as_secs_f32();
                            ui.label(RichText::new(format!("Elapsed: {:.1}s", elapsed)).color(Color32::LIGHT_GRAY));
                            ui.add_space(8.0);
                            ui.label(RichText::new("Extracting 50Hz audio envelope & onset cadence in background...").size(11.0).color(Color32::GRAY));
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.button("Run in Background").clicked() {
                                    close_dialog = true;
                                }
                                if ui.button(RichText::new("⏹ Cancel Job").color(Color32::from_rgb(248, 113, 113))).clicked() {
                                    self.ai_generator.cancel_current();
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                    AiJobState::Success { ref video_path, ref output_path, bpm, keyframes, elapsed_secs } => {
                        let vid = video_path.clone();
                        ui.vertical(|ui| {
                            egui::Frame::group(ui.style()).fill(Color32::from_rgb(20, 45, 30)).show(ui, |ui| {
                                ui.heading(RichText::new("✅ Generation Complete!").color(Color32::from_rgb(0, 255, 160)));
                                ui.add_space(4.0);
                                ui.label(RichText::new(format!("Detected Tempo: {:.1} BPM", bpm)).strong().color(Color32::WHITE));
                                ui.label(RichText::new(format!("Keyframes: {} samples (50Hz wave)", keyframes)).color(Color32::LIGHT_GRAY));
                                ui.label(RichText::new(format!("Processing Time: {:.2}s", elapsed_secs)).color(Color32::GRAY));
                                ui.add_space(4.0);
                                let out_name = output_path.file_name().and_then(|s| s.to_str()).unwrap_or("script.funscript");
                                ui.label(RichText::new(format!("Saved: {}", out_name)).size(11.0).color(Color32::from_rgb(0, 229, 255)));
                            });

                            ui.add_space(12.0);

                            ui.horizontal(|ui| {
                                let play_btn = ui.add(
                                    egui::Button::new(RichText::new("▶ Play with this Script").color(Color32::BLACK).strong())
                                        .fill(Color32::from_rgb(0, 255, 160))
                                );
                                if play_btn.clicked() {
                                    self.play_video_path(&vid);
                                    close_dialog = true;
                                }

                                if ui.button("Generate Another").clicked() {
                                    self.ai_generator.reset_state();
                                }

                                if ui.button("Close").clicked() {
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                    AiJobState::Error { ref message, .. } => {
                        ui.vertical(|ui| {
                            egui::Frame::group(ui.style()).fill(Color32::from_rgb(45, 20, 20)).show(ui, |ui| {
                                ui.heading(RichText::new("❌ Generation Failed").color(Color32::from_rgb(255, 100, 100)));
                                ui.add_space(4.0);
                                ui.label(RichText::new(message).color(Color32::WHITE));
                            });

                            ui.add_space(12.0);

                            ui.horizontal(|ui| {
                                if ui.button("↺ Retry").clicked() {
                                    self.ai_generator.reset_state();
                                }
                                if ui.button("Close").clicked() {
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                }
            });

        if close_dialog {
            open = false;
        }
        self.ai_dialog_open = open;
    }
}

impl eframe::App for FunsyncApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Continuous repaint for smooth 50Hz telemetry, animations, and video playback
        ctx.request_repaint_after(std::time::Duration::from_millis(16));

        // Register native OpenGL texture for embedded player on first frame
        if let Some(player) = &mut self.embedded_player {
            if player.egui_texture_id.is_none() {
                let tex_id = frame.register_native_glow_texture(player.framebuffer.texture);
                player.egui_texture_id = Some(tex_id);
            }
        }

        // Sync fullscreen state with viewport
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.is_fullscreen = fs;
        }

        // Deferred single-click pause check (220ms timer prevents double-click toggle stutter)
        if let Some(click_time) = self.pending_canvas_click {
            if click_time.elapsed().as_millis() >= 220 {
                self.pending_canvas_click = None;
                self.toggle_pause();
                let p = self.worker.get_metrics().is_playing;
                self.osd.show_toast(if p { "▶" } else { "⏸" }, if p { "Playing" } else { "Paused" }, COLOR_CYAN);
            }
        }

        // Apply UI High-DPI Scaling
        let current_scale = self.config.read().ui_scale;
        ctx.set_pixels_per_point(current_scale);

        // Sync embedded player state to mpv controller and worker
        if let Some(player) = &mut self.embedded_player {
            let cur_pos = player.get_time_pos().unwrap_or(0.0);
            let dur = player.get_duration().unwrap_or(0.0);
            let paused = player.is_paused();
            let spd = player.get_speed();
            let path = player.get_path();
            let paused_for_cache = player.is_paused_for_cache();
            self.mpv.update_from_embedded(path, cur_pos, dur, paused, spd, paused_for_cache);

            if player.eof_reached() && self.config.read().auto_next_on_eof {
                self.play_next();
            }
        }

        // Drain background AI generator events
        while let Ok(event) = self.ai_event_rx.try_recv() {
            match event {
                AiEvent::Started { video_path } => {
                    let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                    let msg = format!("Generating AI funscript for '{}' in background...", stem);
                    self.osd.show_toast("✨", &msg, COLOR_CYAN);
                    self.status_message = Some((msg, Instant::now()));
                }
                AiEvent::Success { video_path, output_path, bpm, keyframes, elapsed_secs } => {
                    let out_name = output_path.file_name().and_then(|s| s.to_str()).unwrap_or("script.funscript");
                    let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                    log(
                        LogSubsystem::SyncWorker,
                        LogLevel::Info,
                        format!(
                            "AI funscript generated in {:.1}s ({} keyframes, {:.1} BPM): {}",
                            elapsed_secs,
                            keyframes,
                            bpm,
                            output_path.display()
                        ),
                    );
                    let is_active = self.worker.get_metrics().current_video_path.as_deref().map_or(false, |p| {
                        p == video_path || std::fs::canonicalize(p).ok() == std::fs::canonicalize(&video_path).ok()
                    });

                    if is_active {
                        let _ = self.worker.set_active_primary_script_if_current(&video_path, &output_path);
                        let toast_msg = if bpm > 0.0 {
                            format!("AI Funscript Loaded & Playing ({:.0} BPM)", bpm)
                        } else {
                            format!("AI Funscript Loaded & Playing: {}", out_name)
                        };
                        self.osd.show_toast("⚡", &toast_msg, COLOR_EMERALD);
                        self.status_message = Some((format!("⚡ {toast_msg}"), Instant::now()));
                    } else {
                        let msg = format!("AI funscript saved for '{}'", stem);
                        self.osd.show_toast("✨", &msg, COLOR_CYAN);
                        self.status_message = Some((msg, Instant::now()));
                    }
                }
                AiEvent::Error { video_path, message } => {
                    let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                    log(
                        LogSubsystem::General,
                        LogLevel::Error,
                        format!("AI generation failed for {stem}: {message}"),
                    );
                    self.osd.show_toast(
                        "⚠️",
                        &format!("AI script failed for '{}'", stem),
                        Color32::from_rgb(248, 113, 113),
                    );
                    self.status_message = Some((format!("AI script generation failed for '{stem}': {message}"), Instant::now()));
                }
            }
        }

        // Handle Drag and Drop media & funscripts
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let mut videos = Vec::new();
            let mut funscripts = Vec::new();

            for d in dropped {
                if let Some(p) = d.path {
                    if let Some(ext) = p.extension().and_then(|s| s.to_str()).map(|s| s.to_lowercase()) {
                        if ["mp4", "mkv", "webm", "avi", "mov", "m4v"].contains(&ext.as_str()) {
                            videos.push(p);
                        } else if ext == "funscript" {
                            funscripts.push(p);
                        }
                    }
                }
            }

            if let Some(vid) = videos.first() {
                let vid_stem = vid.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let matched_script = funscripts.iter().find(|s| {
                    let s_name = s.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    s_name.starts_with(vid_stem)
                }).cloned();

                let central_dir = self.config.read().ai_scripts_dir.clone();
                let available =
                    LibraryManager::discover_funscripts_for_video(vid, Some(&central_dir));
                let mut all_scripts = available;
                for s in &funscripts {
                    if !all_scripts.contains(s) {
                        all_scripts.push(s.clone());
                    }
                }

                let meta = std::fs::metadata(vid).ok();
                let file_size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let modified_time_ms = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);

                let is_hidden = vid
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.starts_with('.'))
                    .unwrap_or(false);

                let item = MediaItem {
                    id: vid.to_string_lossy().to_string(),
                    title: vid_stem.to_string(),
                    video_path: vid.clone(),
                    primary_funscript: matched_script.or_else(|| all_scripts.first().cloned()),
                    edge_funscript: None,
                    gush_funscript: None,
                    subtitle_path: None,
                    file_size_bytes,
                    modified_time_ms,
                    duration_secs: None,
                    available_funscripts: all_scripts,
                    axis_scripts: std::collections::HashMap::new(),
                    is_hidden,
                };

                self.play_media_item(&item);
                self.set_status(format!("🎬 Loaded dropped video: {}", vid.file_name().and_then(|n| n.to_str()).unwrap_or("video")));
            } else if let Some(first_script) = funscripts.first() {
                let mpv_stat = self.mpv.get_status();
                if let Some(ref cf) = mpv_stat.current_file {
                    let _ = self.worker.set_active_primary_script(cf, first_script);
                    self.set_status(format!("⚡ Attached dropped funscript: {}", first_script.file_name().and_then(|n| n.to_str()).unwrap_or("script")));
                }
            }
        }

        let intiface_stat = self.intiface.get_state();
        let metrics = self.worker.get_metrics();
        let is_panic = self.worker.is_panic();
        let mpv_stat = self.mpv.get_status();

        let cur_secs = mpv_stat.position_secs.max(0.0);
        let dur_secs = if mpv_stat.duration_secs > 0.0 {
            mpv_stat.duration_secs
        } else {
            (metrics.duration_ms as f64 / 1000.0).max(1.0)
        };

        // Render Central Panel based on AppMode
        egui::CentralPanel::default()
            .frame(Frame::none().fill(COLOR_CANVAS))
            .show(ctx, |ui| {
                match self.app_mode {
                    AppMode::Player => {
                        let events = PlayerView::render(
                            ctx,
                            ui,
                            cur_secs,
                            dur_secs,
                            self.volume,
                            self.last_volume_hud,
                            self.is_fullscreen,
                            &mut self.embedded_player,
                            self.gl.as_deref(),
                            &metrics,
                            &mpv_stat,
                            &intiface_stat,
                            is_panic,
                            self.config.read().shuffle_mode,
                            self.calibration_drawer_open,
                            self.picture_popover_open,
                            &mut self.osd,
                        );
                        for event in events {
                            self.handle_player_event(ctx, event);
                        }
                    }
                    AppMode::Library => {
                        let events = LibraryView::render(
                            ctx,
                            ui,
                            &mut self.library_view_state,
                            &self.library,
                            &self.config,
                            &self.thumbnails,
                            &metrics,
                            &mpv_stat,
                            &mut self.search_query,
                            &mut self.filter_only_scripts,
                            &mut self.filter_only_favorites,
                            &mut self.selected_playlist,
                        );
                        for event in events {
                            self.handle_library_event(event);
                        }
                    }
                }
            });

        // File Explorer Keyboard Shortcuts in Library Mode
        if self.app_mode == AppMode::Library && !ctx.wants_keyboard_input() {
            let alt_down = ctx.input(|i| i.modifiers.alt);
            let ctrl_down = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);

            if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::H)) {
                let new_val = !self.config.read().show_hidden_files;
                self.handle_library_event(LibraryEvent::SetShowHidden(new_val));
            } else if alt_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.handle_library_event(LibraryEvent::NavigateBack);
            } else if alt_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.handle_library_event(LibraryEvent::NavigateForward);
            } else if (alt_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)))
                || ctx.input(|i| i.key_pressed(egui::Key::Backspace))
            {
                self.handle_library_event(LibraryEvent::NavigateUp);
            } else if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
                self.handle_library_event(LibraryEvent::RefreshCurrentDir);
            }
        }

        // Global Keyboard Shortcuts
        if !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::F12)) {
            self.show_debug_console = !self.show_debug_console;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.toggle_pause();
            let p = self.worker.get_metrics().is_playing;
            self.osd.show_toast(if p { "▶" } else { "⏸" }, if p { "Playing" } else { "Paused" }, COLOR_CYAN);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F) || i.key_pressed(egui::Key::F11)) {
            self.toggle_fullscreen(ctx);
            self.osd.show_toast("⛶", if self.is_fullscreen { "Fullscreen" } else { "Windowed" }, Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.calibration_drawer_open {
                self.calibration_drawer_open = false;
            } else if self.picture_popover_open {
                self.picture_popover_open = false;
            } else if self.ai_dialog_open {
                self.ai_dialog_open = false;
            } else if self.is_fullscreen {
                self.toggle_fullscreen(ctx);
                self.osd.show_toast("⛶", "Windowed", Color32::WHITE);
            } else if self.app_mode == AppMode::Player {
                self.app_mode = AppMode::Library;
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::L)) {
            self.app_mode = match self.app_mode {
                AppMode::Player => AppMode::Library,
                AppMode::Library => AppMode::Player,
            };
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            self.seek_relative(-5.0);
            self.osd.show_toast("⏪", "-5s Seek", Color32::from_rgb(56, 189, 248));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            self.seek_relative(5.0);
            self.osd.show_toast("⏩", "+5s Seek", Color32::from_rgb(56, 189, 248));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            self.adjust_volume(5.0);
            self.osd.show_toast("🔊", &format!("Volume {:.0}%", self.volume), Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            self.adjust_volume(-5.0);
            self.osd.show_toast("🔉", &format!("Volume {:.0}%", self.volume), Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::N)) {
            self.play_next();
            self.osd.show_toast("⏭", "Next Video", Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::P)) {
            self.play_prev();
            self.osd.show_toast("⏮", "Previous Video", Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::S)) {
            self.toggle_shuffle();
        }

        // Manual Sync Nudge Hotkeys: [ -10ms, ] +10ms
        if ctx.input(|i| i.key_pressed(egui::Key::OpenBracket)) {
            let mut cfg = self.config.write();
            cfg.global_offset_ms = (cfg.global_offset_ms - 10).clamp(-500, 500);
            let off = cfg.global_offset_ms;
            let _ = cfg.save();
            self.osd.show_toast("⚡", &format!("Sync Nudge: -10ms ({}ms total)", off), COLOR_CYAN);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::CloseBracket)) {
            let mut cfg = self.config.write();
            cfg.global_offset_ms = (cfg.global_offset_ms + 10).clamp(-500, 500);
            let off = cfg.global_offset_ms;
            let _ = cfg.save();
            self.osd.show_toast("⚡", &format!("Sync Nudge: +10ms ({}ms total)", off), COLOR_CYAN);
        }


        // Continuous AI generator UI updates if running
        if self.ai_generator.is_running() {
            ctx.request_repaint();
        }

        // Overlays & Dialogs
        CalibrationDrawer::render(
            ctx,
            &mut self.calibration_drawer_open,
            &mut self.right_drawer_tab,
            &self.intiface,
            &self.config,
            &self.worker,
            &metrics,
            &mut self.embedded_player,
        );

        self.render_ai_generator_dialog(ctx);

        self.debug_console.render(ctx, &mut self.show_debug_console);
    }
}
