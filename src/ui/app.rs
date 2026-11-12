use crate::ai_generator::{AiGenerator, AiJobParams, AiJobResult, AiJobState, AiStylePreset};
use crate::config::{
    clamp_ui_scale, AiInferStyle, AppConfig, KeymapPreset, PlaybackRepeatMode, ThemePreset,
};
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::IntifaceClient;
use crate::library::{is_media_file, LibraryManager, MediaItem};
use crate::mpv_controller::MpvController;
use crate::sync_worker::SyncWorker;
use crate::thumbnails::ThumbnailManager;
use crate::ui::calibration_drawer::{CalibrationDrawer, RightDrawerTab};
use crate::ui::debug_console::{log, DebugConsoleState, LogLevel, LogSubsystem};
use crate::ui::library_view::{LibraryEvent, LibraryView, LibraryViewState};
use crate::ui::osd::OsdController;
use crate::ui::player_view::{PlayerEvent, PlayerView};
use crate::ui::settings_view::{SettingsEvent, SettingsView, SettingsViewState};
use crate::ui::theme::{ThemeTokens, COLOR_CYAN, COLOR_EMERALD};
use crate::ui::timeline::format_time;
use eframe::egui::{self, Color32, Frame, RichText};
use parking_lot::RwLock;
use rand::Rng;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
enum PickerResult {
    Media(PathBuf),
    Subtitle(PathBuf),
    Funscript(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyCombo {
    pub key: egui::Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

fn parse_key_token(tok: &str) -> Option<egui::Key> {
    let up = tok.trim().to_ascii_uppercase();
    match up.as_str() {
        "SPACE" => Some(egui::Key::Space),
        "ENTER" | "RETURN" => Some(egui::Key::Enter),
        "TAB" => Some(egui::Key::Tab),
        "BACKSPACE" => Some(egui::Key::Backspace),
        "ESCAPE" | "ESC" => Some(egui::Key::Escape),
        "LEFT" | "ARROWLEFT" => Some(egui::Key::ArrowLeft),
        "RIGHT" | "ARROWRIGHT" => Some(egui::Key::ArrowRight),
        "UP" | "ARROWUP" => Some(egui::Key::ArrowUp),
        "DOWN" | "ARROWDOWN" => Some(egui::Key::ArrowDown),
        "[" | "OPENBRACKET" => Some(egui::Key::OpenBracket),
        "]" | "CLOSEBRACKET" => Some(egui::Key::CloseBracket),
        "\\" | "BACKSLASH" => Some(egui::Key::Backslash),
        "," | "COMMA" => Some(egui::Key::Comma),
        "." | "PERIOD" => Some(egui::Key::Period),
        "-" | "MINUS" => Some(egui::Key::Minus),
        "+" | "PLUS" => Some(egui::Key::Plus),
        "=" | "EQUALS" => Some(egui::Key::Equals),
        "/" | "SLASH" => Some(egui::Key::Slash),
        "F1" => Some(egui::Key::F1),
        "F2" => Some(egui::Key::F2),
        "F3" => Some(egui::Key::F3),
        "F4" => Some(egui::Key::F4),
        "F5" => Some(egui::Key::F5),
        "F6" => Some(egui::Key::F6),
        "F7" => Some(egui::Key::F7),
        "F8" => Some(egui::Key::F8),
        "F9" => Some(egui::Key::F9),
        "F10" => Some(egui::Key::F10),
        "F11" => Some(egui::Key::F11),
        "F12" => Some(egui::Key::F12),
        "A" => Some(egui::Key::A),
        "B" => Some(egui::Key::B),
        "C" => Some(egui::Key::C),
        "D" => Some(egui::Key::D),
        "E" => Some(egui::Key::E),
        "F" => Some(egui::Key::F),
        "G" => Some(egui::Key::G),
        "H" => Some(egui::Key::H),
        "I" => Some(egui::Key::I),
        "J" => Some(egui::Key::J),
        "K" => Some(egui::Key::K),
        "L" => Some(egui::Key::L),
        "M" => Some(egui::Key::M),
        "N" => Some(egui::Key::N),
        "O" => Some(egui::Key::O),
        "P" => Some(egui::Key::P),
        "Q" => Some(egui::Key::Q),
        "R" => Some(egui::Key::R),
        "S" => Some(egui::Key::S),
        "T" => Some(egui::Key::T),
        "U" => Some(egui::Key::U),
        "V" => Some(egui::Key::V),
        "W" => Some(egui::Key::W),
        "X" => Some(egui::Key::X),
        "Y" => Some(egui::Key::Y),
        "Z" => Some(egui::Key::Z),
        "0" => Some(egui::Key::Num0),
        "1" => Some(egui::Key::Num1),
        "2" => Some(egui::Key::Num2),
        "3" => Some(egui::Key::Num3),
        "4" => Some(egui::Key::Num4),
        "5" => Some(egui::Key::Num5),
        "6" => Some(egui::Key::Num6),
        "7" => Some(egui::Key::Num7),
        "8" => Some(egui::Key::Num8),
        "9" => Some(egui::Key::Num9),
        _ => None,
    }
}

pub(crate) fn parse_keybinding_spec(spec: &str) -> Vec<KeyCombo> {
    let mut combos = Vec::new();
    for segment in spec.split(" / ") {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Single slash itself is valid keybinding "/" (since we split on " / ")
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut key_opt = None;
        if trimmed == "+" {
            key_opt = Some(egui::Key::Plus);
        } else {
            for part in trimmed.split('+') {
                let p = part.trim();
                match p.to_ascii_uppercase().as_str() {
                    "CTRL" | "CONTROL" | "CMD" | "COMMAND" => ctrl = true,
                    "ALT" | "OPTION" => alt = true,
                    "SHIFT" => shift = true,
                    _ => {
                        key_opt = parse_key_token(p);
                    }
                }
            }
        }
        if let Some(key) = key_opt {
            combos.push(KeyCombo { key, ctrl, alt, shift });
        }
    }
    combos
}

fn combo_pressed(ctx: &egui::Context, combo: &KeyCombo) -> bool {
    ctx.input(|i| {
        let mod_ctrl = i.modifiers.ctrl || i.modifiers.command;
        mod_ctrl == combo.ctrl
            && i.modifiers.alt == combo.alt
            && i.modifiers.shift == combo.shift
            && i.key_pressed(combo.key)
    })
}

fn action_pressed(ctx: &egui::Context, bindings: &HashMap<String, String>, action: &str) -> bool {
    let Some(spec) = bindings.get(action) else {
        return false;
    };
    parse_keybinding_spec(spec)
        .iter()
        .any(|c| combo_pressed(ctx, c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EofAction {
    RepeatCurrent,
    AdvanceNext,
    StopAtEnd,
}

pub(crate) fn resolve_eof_action(
    repeat_mode: PlaybackRepeatMode,
    auto_next_on_eof: bool,
    playlist_len: usize,
    current_index: usize,
    shuffle_mode: bool,
) -> EofAction {
    match repeat_mode {
        PlaybackRepeatMode::RepeatOne => EofAction::RepeatCurrent,
        PlaybackRepeatMode::RepeatAll => {
            if playlist_len <= 1 {
                if auto_next_on_eof {
                    EofAction::RepeatCurrent
                } else {
                    EofAction::StopAtEnd
                }
            } else if auto_next_on_eof {
                EofAction::AdvanceNext
            } else {
                EofAction::StopAtEnd
            }
        }
        PlaybackRepeatMode::Off => {
            if !auto_next_on_eof || playlist_len <= 1 {
                EofAction::StopAtEnd
            } else if shuffle_mode || current_index + 1 < playlist_len {
                EofAction::AdvanceNext
            } else {
                EofAction::StopAtEnd
            }
        }
    }
}

pub(crate) fn pick_next_playlist_index(
    current_idx: usize,
    len: usize,
    shuffle: bool,
    rng: &mut impl Rng,
) -> usize {
    if len <= 1 {
        return 0;
    }
    if shuffle {
        // Pick a strictly different track when len > 1 so shuffle never replays immediately
        let mut next = rng.gen_range(0..(len - 1));
        if next >= current_idx {
            next += 1;
        }
        next
    } else {
        (current_idx + 1) % len
    }
}

fn build_screenshot_path(video_path: Option<&Path>) -> PathBuf {
    let base_dir = directories::UserDirs::new()
        .and_then(|u| u.picture_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("FunSync");
    let stem = video_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("funsync");
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    base_dir.join(format!("{stem}_{ts_ms}.png"))
}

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
    Settings,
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
    previous_volume: f64,
    last_volume_hud: Option<(Instant, f64)>,
    is_fullscreen: bool,
    app_mode: AppMode,
    previous_app_mode: AppMode,
    calibration_drawer_open: bool,
    search_query: String,
    filter_only_scripts: bool,
    filter_only_favorites: bool,
    selected_playlist: Option<String>,
    selected_collection: Option<String>,
    library_view_state: LibraryViewState,
    settings_view_state: SettingsViewState,
    last_volume_save: Instant,
    last_applied_scale: f32,
    last_applied_theme: ThemePreset,
    eof_handled: bool,
    status_message: Option<(String, Instant)>,
    ai_generator: Arc<AiGenerator>,
    ai_dialog_open: bool,
    ai_dialog_video: Option<PathBuf>,
    ai_dialog_variant: String,
    ai_dialog_preset: AiStylePreset,
    ai_dialog_params: AiJobParams,
    file_dialog_tx: std::sync::mpsc::Sender<PickerResult>,
    file_dialog_rx: std::sync::mpsc::Receiver<PickerResult>,
    ai_event_tx: std::sync::mpsc::Sender<AiEvent>,
    ai_event_rx: std::sync::mpsc::Receiver<AiEvent>,
    egui_ctx: egui::Context,
    pub osd: OsdController,
    pub right_drawer_tab: RightDrawerTab,
    pub watermark_hud: Option<(Instant, bool)>,
    pub show_queue_drawer: bool,
    pub last_scrub_seek: Instant,
    pub is_scrubbing: bool,
    pub show_debug_console: bool,
    pub debug_console: DebugConsoleState,
}

impl FunsyncApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext,
        config: Arc<RwLock<AppConfig>>,
        library: Arc<LibraryManager>,
        mpv: Arc<MpvController>,
        intiface: Arc<IntifaceClient>,
        worker: Arc<SyncWorker>,
        thumbnails: Arc<ThumbnailManager>,
        initial_media: Option<PathBuf>,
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
                        player.apply_quality_preset(cfg.mpv_quality);
                    }
                    Some(player)
                }
                Err(e) => {
                    eprintln!("⚠ Failed to initialize embedded libmpv player: {e}");
                    None
                }
            }
        } else {
            None
        };

        let (initial_scale, initial_theme, initial_vol, initial_prev_vol, initial_ai_preset) = {
            let cfg = config.read();
            let v = cfg.volume.clamp(0.0, 100.0);
            let pv = if cfg.previous_volume > 0.0 {
                cfg.previous_volume.clamp(0.0, 100.0)
            } else if v > 0.0 {
                v
            } else {
                50.0
            };
            (
                clamp_ui_scale(cfg.ui_scale),
                cfg.theme_preset,
                v,
                pv,
                cfg.default_ai_preset,
            )
        };
        crate::ui::theme::apply_theme(&cc.egui_ctx, initial_theme);
        cc.egui_ctx.set_pixels_per_point(initial_scale);

        let (file_dialog_tx, file_dialog_rx) = std::sync::mpsc::channel();
        let (ai_event_tx, ai_event_rx) = std::sync::mpsc::channel();
        let egui_ctx = cc.egui_ctx.clone();

        log(LogSubsystem::General, LogLevel::Info, "FunSync Player initialized.");

        let mut app = Self {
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
            volume: initial_vol,
            previous_volume: initial_prev_vol,
            last_volume_hud: None,
            is_fullscreen: false,
            app_mode: AppMode::Library,
            previous_app_mode: AppMode::Library,
            calibration_drawer_open: false,
            search_query: String::new(),
            filter_only_scripts: false,
            filter_only_favorites: false,
            selected_playlist: None,
            selected_collection: None,
            library_view_state: LibraryViewState::default(),
            settings_view_state: SettingsViewState::default(),
            last_volume_save: Instant::now(),
            last_applied_scale: initial_scale,
            last_applied_theme: initial_theme,
            eof_handled: false,
            status_message: None,
            ai_generator: Arc::new(AiGenerator::new()),
            ai_dialog_open: false,
            ai_dialog_video: None,
            ai_dialog_variant: "ai".to_string(),
            ai_dialog_preset: initial_ai_preset,
            ai_dialog_params: AiJobParams::default(),
            file_dialog_tx,
            file_dialog_rx,
            ai_event_tx,
            ai_event_rx,
            egui_ctx,
            osd: OsdController::new(),
            right_drawer_tab: RightDrawerTab::Toys,
            watermark_hud: None,
            show_queue_drawer: false,
            last_scrub_seek: Instant::now(),
            is_scrubbing: false,
            show_debug_console: false,
            debug_console: DebugConsoleState::new(),
        };

        if let Some(media_path) = initial_media {
            app.play_video_path(&media_path);
        }

        app
    }

    /// Persists the currently active media playback position if enabled in config.
    fn save_resume_position(&self) {
        let Some(player) = &self.embedded_player else {
            return;
        };
        let Some(path) = player.get_path() else {
            return;
        };
        let pos = player.get_time_pos().unwrap_or(0.0);
        let dur = player.get_duration().unwrap_or(0.0);
        let mut cfg = self.config.write();
        if !cfg.remember_playback_position {
            return;
        }
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        cfg.resume_history.insert(
            path.clone(),
            crate::config::PlaybackResumeEntry {
                path,
                position_secs: pos,
                duration_secs: dur,
                last_played_timestamp: now_ts as i64,
            },
        );
        let _ = cfg.save();
    }

    pub fn open_settings(&mut self) {
        if self.app_mode != AppMode::Settings {
            self.previous_app_mode = self.app_mode;
        }
        self.calibration_drawer_open = false;
        self.show_queue_drawer = false;
        self.app_mode = AppMode::Settings;
    }

    fn build_ai_job_params(
        &self,
        video_path: &Path,
        variant: &str,
        preset: AiStylePreset,
    ) -> AiJobParams {
        let cfg = self.config.read();
        let mut params = AiJobParams::new_for_video(video_path, &cfg.ai_scripts_dir, variant);
        preset.apply_to_params(&mut params);
        params.infer_style = cfg.ai_infer_style;
        params.kick_sensitivity = cfg.ai_kick_sensitivity;
        params.kick_boost = cfg.ai_kick_boost;
        params.dsp_only = cfg.ai_dsp_only;
        params.allow_bounce = !cfg.ai_no_bounce && params.allow_bounce;
        params.window_sec = cfg.ai_window_sec;
        params.latency_ms = cfg.ai_latency_ms;
        params
    }

    pub fn open_ai_generator_dialog(&mut self, video_path: PathBuf) {
        let preset = self.config.read().default_ai_preset;
        let params = self.build_ai_job_params(&video_path, "ai", preset);
        self.ai_dialog_video = Some(video_path);
        self.ai_dialog_variant = "ai".to_string();
        self.ai_dialog_preset = preset;
        self.ai_dialog_params = params;
        self.ai_dialog_open = true;
    }

    pub fn start_ai_generation_job(
        &self,
        params: AiJobParams,
        ai_dir: PathBuf,
        prioritize: bool,
    ) -> Result<(), String> {
        let library = self.library.clone();
        let worker = self.worker.clone();
        let event_tx = self.ai_event_tx.clone();
        let egui_ctx = self.egui_ctx.clone();

        let started_video = params.video_path.clone();

        let enqueued = self.ai_generator.enqueue_generation(
            params,
            ai_dir,
            prioritize,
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

        if enqueued {
            let _ = self.ai_event_tx.send(AiEvent::Started {
                video_path: started_video,
            });
        }
        Ok(())
    }

    fn trigger_auto_ai_generation(&mut self, video_path: &Path) {
        if self.ai_generator.is_busy_or_queued_for(video_path) {
            return;
        }

        let (ai_dir, preset) = {
            let cfg = self.config.read();
            (cfg.ai_generator_dir.clone(), cfg.default_ai_preset)
        };

        if !ai_dir.join("infer.py").exists() {
            self.osd.show_toast(
                "⚠",
                "AI infer.py not found. Configure in Settings › AI Funscript.",
                Color32::from_rgb(248, 113, 113),
            );
            return;
        }

        let params = self.build_ai_job_params(video_path, "ai", preset);

        let video_name = video_path.file_name().and_then(|s| s.to_str()).unwrap_or("video");
        log(
            LogSubsystem::General,
            LogLevel::Info,
            format!("Auto AI generating funscript in background for '{video_name}'..."),
        );

        // Enqueue cleanly without cancelling active user-requested jobs
        if let Err(e) = self.start_ai_generation_job(params, ai_dir, false) {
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

    fn refresh_active_collection(&mut self) {
        if let Some(ref col_name) = self.selected_collection {
            let col_opt = self.config.read().get_monitored_collection(col_name).cloned();
            if let Some(col) = col_opt {
                self.library.load_monitored_collection_async(
                    Some(&col.name),
                    &col.folders,
                    col.include_subfolders,
                );
            } else {
                self.selected_collection = None;
                self.library.load_monitored_collection_async(None, &[], false);
            }
        } else {
            self.library.load_monitored_collection_async(None, &[], false);
        }
    }

    fn enter_library_mode(&mut self) {
        self.save_resume_position();
        self.app_mode = AppMode::Library;
        if self.selected_collection.is_some() {
            self.refresh_active_collection();
        }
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
        } else if self.selected_collection.is_some() {
            lib_state.collection_items.clone()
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

    /// Shared core loader used by `play_media_item`, `play_next`, `play_prev`, and queue selection.
    fn load_target_media(
        &mut self,
        video_path: &Path,
        title: &str,
        status_prefix: &str,
        enter_player_mode: bool,
    ) -> bool {
        self.save_resume_position();

        // Record currently playing video in playback history if changing video
        if let Some(player) = &self.embedded_player {
            if let Some(cur_path) = player.get_path() {
                if cur_path != video_path && self.playback_history.last() != Some(&cur_path) {
                    self.playback_history.push(cur_path);
                }
            }
        }

        self.worker.update_active_scripts_for_path(video_path);

        {
            let mut cfg = self.config.write();
            cfg.add_recent_file(video_path.to_path_buf());
            let _ = cfg.save();
        }

        let mut load_err = None;
        let mut resume_pos = None;
        self.eof_handled = false;

        if let Some(player) = &mut self.embedded_player {
            if let Err(e) = player.load_file(video_path) {
                load_err = Some(e.to_string());
            } else {
                {
                    let cfg = self.config.read();
                    player.set_brightness(cfg.video_brightness);
                    player.set_contrast(cfg.video_contrast);
                    player.set_gamma(cfg.video_gamma);
                    player.set_saturation(cfg.video_saturation);
                    player.set_deband(cfg.video_deband);
                    player.apply_quality_preset(cfg.mpv_quality);
                }
                let _ = player.set_volume(self.volume);

                resume_pos = {
                    let cfg = self.config.read();
                    if cfg.remember_playback_position {
                        cfg.resume_history.get(video_path).and_then(|entry| {
                            if entry.position_secs > 5.0
                                && (entry.duration_secs <= 0.0
                                    || entry.position_secs < entry.duration_secs - 10.0)
                            {
                                Some(entry.position_secs)
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    }
                };

                if let Some(pos) = resume_pos {
                    let _ = player.seek(pos);
                }
            }
        }

        if let Some(err) = load_err {
            self.set_status(format!("Error loading media in embedded player: {err}"));
            return false;
        }

        if enter_player_mode {
            self.app_mode = AppMode::Player;
        }
        self.set_status(format!("{status_prefix}{title}"));
        if let Some(pos) = resume_pos {
            self.osd
                .show_toast("⏱", &format!("Resumed from {}", format_time(pos)), COLOR_CYAN);
        }

        self.maybe_trigger_auto_ai_for_active_video(video_path);
        true
    }

    fn play_media_item(&mut self, item: &MediaItem) {
        let active_items = self.get_active_items();
        self.current_playlist = active_items.iter().map(|it| it.video_path.clone()).collect();
        self.current_playlist_index = self
            .current_playlist
            .iter()
            .position(|p| p == &item.video_path)
            .unwrap_or(0);

        self.load_target_media(&item.video_path, &item.title, "Playing: ", true);
    }

    fn play_next(&mut self) {
        if self.current_playlist.is_empty() {
            let items = self.get_active_items();
            self.current_playlist = items.iter().map(|it| it.video_path.clone()).collect();
        }

        if self.current_playlist.is_empty() {
            return;
        }

        let shuffle = self.config.read().shuffle_mode;
        let mut rng = rand::thread_rng();
        self.current_playlist_index = pick_next_playlist_index(
            self.current_playlist_index,
            self.current_playlist.len(),
            shuffle,
            &mut rng,
        );

        let target = self.current_playlist[self.current_playlist_index].clone();
        let stem = target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("media")
            .to_string();
        self.load_target_media(&target, &stem, "Next: ", false);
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

        let stem = target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("media")
            .to_string();
        self.load_target_media(&target, &stem, "Previous: ", false);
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
            self.eof_handled = false;
            if player.is_paused() {
                self.worker.pause_sync();
            }
        }
        self.save_resume_position();
    }

    fn seek_absolute(&mut self, target_secs: f64) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.seek(target_secs.max(0.0));
            self.eof_handled = false;
            if player.is_paused() {
                self.worker.pause_sync();
            }
        }
        self.save_resume_position();
    }

    fn toggle_pause(&mut self) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.toggle_pause();
            let paused = player.is_paused();
            self.watermark_hud = Some((Instant::now(), paused));
            let cur_pos = player.get_time_pos().unwrap_or(0.0);
            let cur_dur = player.get_duration().unwrap_or(0.0);

            self.mpv.update_from_embedded(
                player.get_path(),
                cur_pos,
                cur_dur,
                paused,
                player.get_speed(),
                player.is_paused_for_cache(),
            );
            if paused {
                self.worker.pause_sync();
            }
        }
        self.save_resume_position();
    }

    fn set_speed(&mut self, speed: f64) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.set_speed(speed);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        if self.volume > 0.0 && volume == 0.0 {
            self.previous_volume = self.volume;
        } else if volume > 0.0 {
            self.previous_volume = volume;
        }
        self.volume = volume.clamp(0.0, 100.0);
        self.mpv.set_volume(self.volume as i64);
        if let Some(player) = &mut self.embedded_player {
            let _ = player.set_volume(self.volume);
        }
        {
            let mut cfg = self.config.write();
            cfg.volume = self.volume;
            cfg.previous_volume = self.previous_volume;
            if self.last_volume_save.elapsed().as_millis() >= 400 {
                let _ = cfg.save();
                self.last_volume_save = Instant::now();
            }
        }
        self.last_volume_hud = Some((Instant::now(), self.volume));
    }

    fn toggle_mute(&mut self) {
        if self.volume > 0.0 {
            self.previous_volume = self.volume;
            self.set_volume(0.0);
            self.osd.show_toast("🔇", "Muted", Color32::WHITE);
        } else {
            let target = if self.previous_volume > 0.0 {
                self.previous_volume
            } else {
                50.0
            };
            self.set_volume(target);
            self.osd.show_toast("🔊", &format!("Unmuted {:.0}%", self.volume), Color32::WHITE);
        }
    }

    fn adjust_volume(&mut self, delta: f64) {
        self.set_volume(self.volume + delta);
    }

    fn pick_file_async(
        &mut self,
        ctx: &egui::Context,
        filter_name: &'static str,
        extensions: &'static [&'static str],
        wrap: fn(PathBuf) -> PickerResult,
    ) {
        let tx = self.file_dialog_tx.clone();
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            if let Some(file) = rfd::FileDialog::new()
                .add_filter(filter_name, extensions)
                .pick_file()
            {
                let _ = tx.send(wrap(file));
                ctx_clone.request_repaint();
            }
        });
    }

    fn open_file_dialog_async(&mut self, ctx: &egui::Context) {
        if let Some(player) = &mut self.embedded_player {
            let _ = player.pause();
            self.worker.pause_sync();
        }
        self.pick_file_async(
            ctx,
            "Supported Media",
            crate::library::SUPPORTED_MEDIA_EXTENSIONS,
            PickerResult::Media,
        );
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
                self.enter_library_mode();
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
                if self.is_scrubbing {
                    if self.last_scrub_seek.elapsed().as_millis() >= 45 {
                        self.last_scrub_seek = Instant::now();
                        if let Some(player) = &mut self.embedded_player {
                            let _ = player.seek_keyframes(s);
                        }
                    }
                } else {
                    self.seek_absolute(s);
                }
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
            PlayerEvent::CycleRepeatMode => {
                let next_mode = {
                    let mut cfg = self.config.write();
                    cfg.repeat_mode = cfg.repeat_mode.cycle();
                    let _ = cfg.save();
                    cfg.repeat_mode
                };
                self.osd
                    .show_toast("🔁", next_mode.display_name(), COLOR_CYAN);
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
            PlayerEvent::ToggleShadersDrawer => {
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
            PlayerEvent::ToggleMute => {
                self.toggle_mute();
            }
            PlayerEvent::CycleAspectRatio => {
                let next_ar = self.config.read().aspect_ratio.next();
                self.config.write().aspect_ratio = next_ar;
                let _ = self.config.write().save();
                self.osd.show_toast("📐", next_ar.display_name(), Color32::WHITE);
            }
            PlayerEvent::ToggleQueueDrawer => {
                self.show_queue_drawer = !self.show_queue_drawer;
            }
            PlayerEvent::SwitchScript(script_path) => {
                if let Some(ref vid_path) = self.worker.get_metrics().current_video_path {
                    let s_name = script_path.file_name().unwrap_or_default().to_string_lossy();
                    match self.worker.set_active_primary_script(vid_path, &script_path) {
                        Ok(()) => {
                            {
                                let mut cfg = self.config.write();
                                cfg.selected_scripts.insert(vid_path.clone(), script_path.clone());
                                let _ = cfg.save();
                            }
                            self.set_status(format!("Switched funscript to {s_name}"));
                            self.osd.show_toast("⚡", &format!("Loaded {s_name}"), COLOR_CYAN);
                        }
                        Err(e) => {
                            self.set_status(format!("Failed to load {s_name}: {e}"));
                            self.osd.show_toast("⚠", &format!("Script load error: {e}"), Color32::from_rgb(239, 68, 68));
                        }
                    }
                }
            }
            PlayerEvent::SetScrubbing(scrub) => {
                self.is_scrubbing = scrub;
                self.worker.set_scrubbing(scrub);
                if !scrub {
                    // Exact seek on release
                    let cur_pos = self.mpv.get_status().position_secs;
                    if let Some(player) = &mut self.embedded_player {
                        let _ = player.seek_exact(cur_pos);
                    }
                }
            }
            PlayerEvent::SetLoopA(pos) => {
                self.worker.set_loop_a(pos);
                log(LogSubsystem::SyncWorker, LogLevel::Info, format!("A-B Loop: Set A at {:.2}s", pos));
                self.osd.show_toast("🔁", &format!("Loop A set: {:.1}s", pos), COLOR_CYAN);
            }
            PlayerEvent::SetLoopB(pos) => {
                self.worker.set_loop_b(pos);
                log(LogSubsystem::SyncWorker, LogLevel::Info, format!("A-B Loop: Set B at {:.2}s", pos));
                self.osd.show_toast("🔁", &format!("Loop B set: {:.1}s", pos), COLOR_CYAN);
            }
            PlayerEvent::ClearLoop => {
                self.worker.clear_loop();
                log(LogSubsystem::SyncWorker, LogLevel::Info, "A-B Loop cleared".to_string());
                self.osd.show_toast("🔁", "Loop Cleared", Color32::WHITE);
            }
            PlayerEvent::SetAudioTrack(id) => {
                if let Some(player) = &mut self.embedded_player {
                    let _ = player.set_audio_track(id);
                    log(LogSubsystem::Mpv, LogLevel::Info, format!("Switched audio track to ID #{}", id));
                    self.osd.show_toast("🔊", &format!("Audio Track #{}", id), COLOR_CYAN);
                }
            }
            PlayerEvent::AdjustAudioDelay(delta) => {
                if let Some(player) = &mut self.embedded_player {
                    let cur = player.get_audio_delay();
                    let new_delay = (cur + delta).clamp(-60.0, 60.0);
                    let _ = player.set_audio_delay(new_delay);
                    log(LogSubsystem::Mpv, LogLevel::Info, format!("Adjusted audio delay to {:+.2}s", new_delay));
                    self.osd.show_toast("🔊", &format!("Audio Delay: {:+.2}s", new_delay), COLOR_CYAN);
                }
            }
            PlayerEvent::SetSubtitleTrack(id) => {
                if let Some(player) = &mut self.embedded_player {
                    let _ = player.set_subtitle_track(id);
                    let label = if id <= 0 { "Subtitles Disabled".to_string() } else { format!("Subtitle Track #{}", id) };
                    log(LogSubsystem::Mpv, LogLevel::Info, format!("Switched subtitle track to ID #{}", id));
                    self.osd.show_toast("💬", &label, COLOR_CYAN);
                }
            }
            PlayerEvent::AdjustSubtitleDelay(delta) => {
                if let Some(player) = &mut self.embedded_player {
                    let cur = player.get_subtitle_delay();
                    let new_delay = (cur + delta).clamp(-60.0, 60.0);
                    let _ = player.set_subtitle_delay(new_delay);
                    log(LogSubsystem::Mpv, LogLevel::Info, format!("Adjusted subtitle delay to {:+.2}s", new_delay));
                    self.osd.show_toast("💬", &format!("Sub Delay: {:+.2}s", new_delay), COLOR_CYAN);
                }
            }
            PlayerEvent::PickExternalSubtitle => {
                self.pick_file_async(
                    ctx,
                    "Subtitle Files",
                    &["srt", "ass", "ssa", "vtt", "sub"],
                    PickerResult::Subtitle,
                );
            }
            PlayerEvent::PickExternalFunscript => {
                self.pick_file_async(
                    ctx,
                    "Funscript Files",
                    &["funscript"],
                    PickerResult::Funscript,
                );
            }
            PlayerEvent::FrameStepForward => {
                if let Some(player) = &mut self.embedded_player {
                    let _ = player.frame_step_forward();
                    self.worker.pause_sync();
                    self.osd.show_toast("|▶", "Frame +1", COLOR_CYAN);
                }
            }
            PlayerEvent::FrameStepBack => {
                if let Some(player) = &mut self.embedded_player {
                    let _ = player.frame_step_back();
                    self.worker.pause_sync();
                    self.osd.show_toast("◀|", "Frame -1", COLOR_CYAN);
                }
            }
            PlayerEvent::TakeScreenshot => {
                let vid_path = self.worker.get_metrics().current_video_path;
                let out_path = build_screenshot_path(vid_path.as_deref());
                if let Some(parent) = out_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Some(player) = &mut self.embedded_player {
                    match player.screenshot_to_file(&out_path) {
                        Ok(()) => {
                            let fname = out_path.file_name().unwrap_or_default().to_string_lossy();
                            self.osd.show_toast("🖥", &format!("Screenshot saved: {fname}"), COLOR_EMERALD);
                            self.set_status(format!("Screenshot saved to {}", out_path.display()));
                        }
                        Err(e) => {
                            self.osd.show_toast("⚠", &format!("Screenshot failed: {e}"), Color32::from_rgb(248, 113, 113));
                        }
                    }
                }
            }
            PlayerEvent::OpenSettings => {
                self.open_settings();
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
                self.selected_collection = None;
                self.filter_only_favorites = false;
                drop(cfg);
                self.library.load_monitored_collection_async(None, &[], false);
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
                if self.selected_playlist.is_some() {
                    self.selected_collection = None;
                    self.filter_only_favorites = false;
                    self.library.load_monitored_collection_async(None, &[], false);
                }
            }
            LibraryEvent::CreateCollection(name) => {
                let trimmed = name.trim().to_string();
                if !trimmed.is_empty() {
                    {
                        let mut cfg = self.config.write();
                        if cfg.create_monitored_collection(trimmed.clone()) {
                            let _ = cfg.save();
                        }
                    }
                    self.selected_collection = Some(trimmed.clone());
                    self.selected_playlist = None;
                    self.filter_only_favorites = false;
                    self.refresh_active_collection();
                    self.set_status(format!("Created monitored collection '{trimmed}'"));
                }
            }
            LibraryEvent::DeleteCollection(name) => {
                {
                    let mut cfg = self.config.write();
                    if cfg.delete_monitored_collection(&name) {
                        let _ = cfg.save();
                    }
                }
                if self.selected_collection.as_deref() == Some(&name) {
                    self.selected_collection = None;
                    self.library.load_monitored_collection_async(None, &[], false);
                }
                self.set_status(format!("Deleted monitored collection '{name}'"));
            }
            LibraryEvent::SelectCollection(name) => {
                self.selected_collection = name;
                if self.selected_collection.is_some() {
                    self.selected_playlist = None;
                    self.filter_only_favorites = false;
                }
                self.refresh_active_collection();
            }
            LibraryEvent::AddFoldersToCollection { collection, folders } => {
                let mut added_count = 0usize;
                {
                    let mut cfg = self.config.write();
                    for folder in folders {
                        if cfg.add_folder_to_collection(&collection, folder) {
                            added_count += 1;
                        }
                    }
                    if added_count > 0 {
                        let _ = cfg.save();
                    }
                }
                if added_count > 0 {
                    self.refresh_active_collection();
                    let noun = if added_count == 1 { "folder" } else { "folders" };
                    self.set_status(format!("Added {added_count} {noun} to '{collection}'"));
                }
            }
            LibraryEvent::RemoveFolderFromCollection { collection, folder } => {
                let removed = {
                    let mut cfg = self.config.write();
                    let ok = cfg.remove_folder_from_collection(&collection, &folder);
                    if ok {
                        let _ = cfg.save();
                    }
                    ok
                };
                if removed {
                    self.refresh_active_collection();
                    self.set_status(format!("Removed folder from '{collection}'"));
                }
            }
            LibraryEvent::SetCollectionIncludeSubfolders {
                collection,
                include_subfolders,
            } => {
                let changed = {
                    let mut cfg = self.config.write();
                    let ok = cfg.set_collection_include_subfolders(&collection, include_subfolders);
                    if ok {
                        let _ = cfg.save();
                    }
                    ok
                };
                if changed {
                    self.refresh_active_collection();
                    self.set_status(format!(
                        "Subfolders {} for '{collection}'",
                        if include_subfolders { "included" } else { "excluded" }
                    ));
                }
            }
            LibraryEvent::SetFilterOnlyFavorites(fav) => {
                self.filter_only_favorites = fav;
                if fav {
                    self.selected_playlist = None;
                    self.selected_collection = None;
                    self.library.load_monitored_collection_async(None, &[], false);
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
                self.library.navigate_to_async(dir.clone());
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(dir.clone());
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.selected_collection = None;
                self.filter_only_favorites = false;
                self.library.load_monitored_collection_async(None, &[], false);
                self.set_status(format!("Opened folder '{}'", dir.display()));
            }
            LibraryEvent::NavigateUp => {
                self.library.navigate_up_async();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.selected_collection = None;
                self.filter_only_favorites = false;
                self.library.load_monitored_collection_async(None, &[], false);
            }
            LibraryEvent::NavigateBack => {
                self.library.navigate_back_async();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.selected_collection = None;
                self.filter_only_favorites = false;
                self.library.load_monitored_collection_async(None, &[], false);
            }
            LibraryEvent::NavigateForward => {
                self.library.navigate_forward_async();
                let cur = self.library.get_state().current_dir;
                {
                    let mut cfg = self.config.write();
                    cfg.current_dir = Some(cur);
                    let _ = cfg.save();
                }
                self.selected_playlist = None;
                self.selected_collection = None;
                self.filter_only_favorites = false;
                self.library.load_monitored_collection_async(None, &[], false);
            }
            LibraryEvent::RefreshCurrentDir => {
                if let Some(ref col_name) = self.selected_collection.clone() {
                    self.refresh_active_collection();
                    self.set_status(format!("Refreshed collection '{col_name}'"));
                } else {
                    self.library.refresh_async();
                    self.set_status("Refreshing folder...");
                }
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
                self.library.set_show_hidden_async(show);
                if self.selected_collection.is_some() {
                    self.refresh_active_collection();
                }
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
            LibraryEvent::OpenSettings => {
                self.open_settings();
            }
            LibraryEvent::GenerateMissingAiScripts(paths) => {
                let (ai_dir, preset) = {
                    let cfg = self.config.read();
                    (cfg.ai_generator_dir.clone(), cfg.default_ai_preset)
                };
                let jobs: Vec<AiJobParams> = paths
                    .into_iter()
                    .map(|p| self.build_ai_job_params(&p, "ai", preset))
                    .collect();
                let library = self.library.clone();
                let worker = self.worker.clone();
                let event_tx = self.ai_event_tx.clone();
                let egui_ctx = self.egui_ctx.clone();
                match self.ai_generator.enqueue_batch(jobs, ai_dir, move |res| {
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
                }) {
                    Ok(added) => {
                        let msg = if added > 0 {
                            format!("Queued {added} AI funscript jobs")
                        } else {
                            "All missing items already queued or running".to_string()
                        };
                        self.osd.show_toast("✨", &msg, COLOR_CYAN);
                        self.set_status(msg);
                    }
                    Err(e) => {
                        self.osd.show_toast("⚠", &e, Color32::from_rgb(248, 113, 113));
                        self.set_status(e);
                    }
                }
            }
        }
    }

    fn handle_settings_event(&mut self, ctx: &egui::Context, event: SettingsEvent) {
        match event {
            SettingsEvent::Back => {
                if self.previous_app_mode == AppMode::Library {
                    self.enter_library_mode();
                } else {
                    self.app_mode = self.previous_app_mode;
                }
            }
            SettingsEvent::ReturnToPlayer => {
                self.app_mode = AppMode::Player;
            }
            SettingsEvent::SetUiScale(scale) => {
                let s = clamp_ui_scale(scale);
                ctx.set_pixels_per_point(s);
                self.last_applied_scale = s;
                self.osd.show_toast("🔍", &format!("UI Scale: {:.0}%", s * 100.0), COLOR_CYAN);
            }
            SettingsEvent::SetThemePreset(preset) => {
                crate::ui::theme::apply_theme(ctx, preset);
                self.last_applied_theme = preset;
                self.osd.show_toast("🎨", preset.display_name(), COLOR_CYAN);
            }
            SettingsEvent::SetVolume(vol) => {
                self.set_volume(vol);
            }
            SettingsEvent::SetMpvQuality(preset) => {
                if let Some(player) = &mut self.embedded_player {
                    player.apply_quality_preset(preset);
                }
                self.osd.show_toast("🎬", preset.display_name(), COLOR_CYAN);
            }
            SettingsEvent::SetKeybinding(action, binding) => {
                self.osd.show_toast("⌨", &format!("{action}: {binding}"), COLOR_CYAN);
            }
            SettingsEvent::ResetKeybindings => {
                self.osd.show_toast("↺", "Keybindings reset to preset defaults", COLOR_CYAN);
            }
            SettingsEvent::ApplyPictureSettings => {
                if let Some(player) = &mut self.embedded_player {
                    let cfg = self.config.read();
                    player.set_brightness(cfg.video_brightness);
                    player.set_contrast(cfg.video_contrast);
                    player.set_gamma(cfg.video_gamma);
                    player.set_saturation(cfg.video_saturation);
                    player.set_deband(cfg.video_deband);
                }
            }
            SettingsEvent::ReconnectIntiface(url) => {
                self.intiface.set_server_url(url);
                self.osd.show_toast("🔌", "Reconnecting to Intiface...", COLOR_CYAN);
            }
            SettingsEvent::ScanIntiface => {
                self.intiface.start_scanning();
            }
            SettingsEvent::ResetDisabledDevices => {
                {
                    let mut cfg = self.config.write();
                    cfg.disabled_devices.clear();
                    let _ = cfg.save();
                }
                let devs = self.intiface.get_state().devices;
                for dev in devs {
                    self.intiface.set_device_enabled(dev.index, true);
                }
                self.osd.show_toast("✅", "Re-enabled all devices", COLOR_EMERALD);
            }
            SettingsEvent::ClearDeviceOffsets => {
                {
                    let mut cfg = self.config.write();
                    cfg.device_offsets_ms.clear();
                    let _ = cfg.save();
                }
                let devs = self.intiface.get_state().devices;
                for dev in devs {
                    self.intiface.set_device_latency_offset(dev.index, 0);
                }
                self.osd.show_toast("↺", "Cleared per-device latency offsets", COLOR_CYAN);
            }
            SettingsEvent::SetShowHidden(show) => {
                self.library.set_show_hidden_async(show);
                if self.selected_collection.is_some() {
                    self.refresh_active_collection();
                }
            }
            SettingsEvent::SetCentralScriptsDir(dir) => {
                self.library.set_central_scripts_dir(dir);
                self.library.rescan();
                if self.selected_collection.is_some() {
                    self.refresh_active_collection();
                }
            }
            SettingsEvent::ClearResumeHistory => {
                let mut cfg = self.config.write();
                let count = cfg.resume_history.len();
                cfg.resume_history.clear();
                let _ = cfg.save();
                self.osd.show_toast("🗑", &format!("Cleared {count} saved positions"), COLOR_CYAN);
            }
            SettingsEvent::ClearRecentFiles => {
                let mut cfg = self.config.write();
                let count = cfg.recent_files.len();
                cfg.recent_files.clear();
                let _ = cfg.save();
                self.osd.show_toast("🗑", &format!("Cleared {count} recent items"), COLOR_CYAN);
            }
            SettingsEvent::ClearThumbnailCache => {
                match self.thumbnails.clear_cache() {
                    Ok(count) => {
                        self.osd.show_toast("🗑", &format!("Cleared {count} cached thumbnails"), COLOR_CYAN);
                    }
                    Err(e) => {
                        self.osd.show_toast("⚠", &format!("Cache clear failed: {e}"), Color32::from_rgb(248, 113, 113));
                    }
                }
            }
            SettingsEvent::OpenDebugConsole => {
                self.show_debug_console = true;
            }
            SettingsEvent::RevealConfigFolder => {
                let cfg_path = AppConfig::config_path();
                let target = cfg_path.parent().unwrap_or(&cfg_path).to_path_buf();
                #[cfg(target_os = "linux")]
                let _ = std::process::Command::new("xdg-open").arg(target).spawn();
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("explorer").arg(target).spawn();
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(target).spawn();
            }
            SettingsEvent::ResetAllDefaults => {
                let mut fresh = AppConfig::default();
                {
                    let old = self.config.read();
                    fresh.favorites = old.favorites.clone();
                    fresh.playlists = old.playlists.clone();
                    fresh.monitored_collections = old.monitored_collections.clone();
                    fresh.pinned_folders = old.pinned_folders.clone();
                    fresh.current_dir = old.current_dir.clone();
                    fresh.selected_scripts = old.selected_scripts.clone();
                }
                let _ = fresh.save();
                *self.config.write() = fresh.clone();

                ctx.set_pixels_per_point(fresh.ui_scale);
                crate::ui::theme::apply_theme(ctx, fresh.theme_preset);
                self.library.set_show_hidden(fresh.show_hidden_files);
                self.library.set_central_scripts_dir(fresh.ai_scripts_dir.clone());
                self.library.rescan();
                if self.selected_collection.is_some() {
                    self.refresh_active_collection();
                }
                self.intiface.set_server_url(fresh.intiface_url.clone());
                self.set_volume(fresh.volume);
                if let Some(player) = &mut self.embedded_player {
                    player.set_brightness(fresh.video_brightness);
                    player.set_contrast(fresh.video_contrast);
                    player.set_gamma(fresh.video_gamma);
                    player.set_saturation(fresh.video_saturation);
                    player.set_deband(fresh.video_deband);
                    player.apply_quality_preset(fresh.mpv_quality);
                }
                self.last_applied_scale = fresh.ui_scale;
                self.last_applied_theme = fresh.theme_preset;
                self.osd.show_toast("↺", "Settings reset to defaults", COLOR_EMERALD);
            }
        }
    }

    fn render_ai_generator_dialog(&mut self, ctx: &egui::Context) {
        if !self.ai_dialog_open {
            return;
        }

        let mut open = self.ai_dialog_open;
        let mut close_dialog = false;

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
                let job_state = self.ai_generator.get_state_for(&video_path);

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

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Save Folder:").size(11.0).color(Color32::GRAY));
                                    ui.label(
                                        RichText::new(cur_scripts_dir.to_string_lossy())
                                            .size(11.0)
                                            .color(Color32::from_rgb(0, 229, 255)),
                                    );
                                });

                                if self.ai_dialog_variant != prev_variant {
                                    self.ai_dialog_params = self.build_ai_job_params(
                                        &video_path,
                                        &self.ai_dialog_variant,
                                        self.ai_dialog_preset,
                                    );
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
                                        ui.label(RichText::new("⚠ Overwrites existing file").size(10.0).color(Color32::from_rgb(255, 180, 50)));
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
                                                if ui.selectable_value(&mut self.ai_dialog_preset, *preset, preset.display_name()).clicked()
                                                    && *preset != AiStylePreset::Custom
                                                {
                                                    preset.apply_to_params(&mut self.ai_dialog_params);
                                                }
                                            }
                                        });
                                });

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Inference Style:").strong());
                                    egui::ComboBox::from_id_salt("ai_infer_style_combo")
                                        .selected_text(self.ai_dialog_params.infer_style.display_name())
                                        .show_ui(ui, |ui| {
                                            for st in [AiInferStyle::Music, AiInferStyle::Clench, AiInferStyle::CockHero] {
                                                ui.selectable_value(&mut self.ai_dialog_params.infer_style, st, st.display_name());
                                            }
                                        });
                                });

                                ui.label(RichText::new(self.ai_dialog_preset.description()).size(11.0).color(Color32::GRAY));
                                ui.add_space(4.0);

                                // Collapsible advanced tuning
                                ui.collapsing("⚙ Advanced Tuning & Sliders", |ui| {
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

                                    ui.add(egui::Slider::new(&mut self.ai_dialog_params.kick_sensitivity, 0.2..=2.5).step_by(0.05).text("Kick Sensitivity"));
                                    ui.add(egui::Slider::new(&mut self.ai_dialog_params.kick_boost, 0.5..=2.5).step_by(0.05).text("Kick Boost"));
                                    ui.add(egui::Slider::new(&mut self.ai_dialog_params.latency_ms, -250.0..=250.0).step_by(5.0).suffix(" ms").text("Beat Alignment"));

                                    changed |= ui.checkbox(&mut self.ai_dialog_params.allow_bounce, "16th-Note Peak Bounce").changed();
                                    ui.checkbox(&mut self.ai_dialog_params.dsp_only, "DSP-Only Mode (Fast CPU)");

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
                                ui.colored_label(Color32::from_rgb(255, 100, 100), format!("⚠ Engine script not found at {}. Check Settings › AI Funscript.", ai_dir.display()));
                            }

                            ui.horizontal(|ui| {
                                let btn_label = if self.ai_generator.is_running() {
                                    "✨ Add to AI Queue"
                                } else {
                                    "✨ Start AI Generation"
                                };
                                let btn_resp = ui.add_enabled(
                                    engine_ok,
                                    egui::Button::new(RichText::new(btn_label).color(Color32::BLACK).strong())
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
                    AiJobState::Queued { ref output_path, .. } => {
                        let q_len = self.ai_generator.queue_len();
                        let out_name = output_path.file_name().and_then(|s| s.to_str()).unwrap_or("script.ai.funscript");
                        ui.vertical_centered(|ui| {
                            ui.add_space(12.0);
                            ui.add(egui::Spinner::new().size(28.0));
                            ui.add_space(10.0);
                            ui.heading(RichText::new("Queued for AI Funscript Generation").color(Color32::WHITE));
                            ui.label(RichText::new(video_name).size(12.0).strong().color(Color32::LIGHT_GRAY));
                            ui.label(RichText::new(format!("Target: {}", out_name)).size(11.0).color(Color32::GRAY));
                            ui.label(
                                RichText::new(format!("Waiting behind active job ({} queued total)...", q_len))
                                    .color(Color32::from_rgb(0, 229, 255)),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.button("Run in Background").clicked() {
                                    close_dialog = true;
                                }
                                if ui.button(RichText::new("Clear Pending Queue").color(Color32::from_rgb(248, 113, 113))).clicked() {
                                    self.ai_generator.clear_queue();
                                }
                            });
                        });
                    }
                    AiJobState::Running { video_path: ref running_vid, ref output_path, started_at, ref status_msg } => {
                        let running_name = running_vid.file_name().and_then(|s| s.to_str()).unwrap_or("video");
                        let out_name = output_path.file_name().and_then(|s| s.to_str()).unwrap_or("script.ai.funscript");
                        ui.vertical_centered(|ui| {
                            ui.add_space(12.0);
                            ui.add(egui::Spinner::new().size(36.0));
                            ui.add_space(12.0);
                            ui.heading(RichText::new("Analyzing Audio & Generating Beat Funscript...").color(Color32::WHITE));
                            ui.label(RichText::new(running_name).size(12.0).strong().color(Color32::LIGHT_GRAY));
                            ui.label(RichText::new(format!("Target: {}", out_name)).size(11.0).color(Color32::GRAY));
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
                                    self.ai_generator.reset_state_for(&vid);
                                }

                                if ui.button("Close").clicked() {
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                    AiJobState::Error { ref video_path, ref message } => {
                        let vid = video_path.clone();
                        ui.vertical(|ui| {
                            egui::Frame::group(ui.style()).fill(Color32::from_rgb(45, 20, 20)).show(ui, |ui| {
                                ui.heading(RichText::new("❌ Generation Failed").color(Color32::from_rgb(255, 100, 100)));
                                ui.add_space(4.0);
                                ui.label(RichText::new(message).color(Color32::WHITE));
                            });

                            ui.add_space(12.0);

                            ui.horizontal(|ui| {
                                if ui.button("↺ Retry").clicked() {
                                    self.ai_generator.reset_state_for(&vid);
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

    fn render_queue_drawer(&mut self, ctx: &egui::Context) {
        if !self.show_queue_drawer || self.app_mode != AppMode::Player {
            return;
        }

        let mut is_open = self.show_queue_drawer;
        let mut switch_idx = None;
        let mut remove_idx = None;

        egui::Window::new("📑 Playback Queue")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(true)
            .default_width(320.0)
            .min_width(280.0)
            .anchor(egui::Align2::LEFT_TOP, [16.0, 56.0])
            .frame(
                Frame::window(&ctx.style())
                    .fill(Color32::from_rgba_unmultiplied(12, 16, 26, 245))
                    .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(30, 45, 68)))
                    .rounding(egui::Rounding::same(12.0))
                    .inner_margin(12.0),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(RichText::new(format!("Queue ({})", self.current_playlist.len())).size(14.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Clear").clicked() {
                            self.current_playlist.clear();
                            self.current_playlist_index = 0;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                if self.current_playlist.is_empty() {
                    ui.label(RichText::new("Queue is empty").size(11.0).color(Color32::GRAY));
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(480.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, p) in self.current_playlist.iter().enumerate() {
                                let is_current = idx == self.current_playlist_index;
                                let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("video");

                                ui.horizontal(|ui| {
                                    let icon = if is_current { "▶ " } else { "   " };
                                    let icon_col = if is_current { Color32::from_rgb(0, 240, 255) } else { Color32::GRAY };
                                    ui.label(RichText::new(icon).color(icon_col).strong());

                                    let label_col = if is_current { Color32::WHITE } else { Color32::from_rgb(180, 195, 215) };
                                    if ui.selectable_label(is_current, RichText::new(name).size(12.0).color(label_col)).clicked() {
                                        switch_idx = Some(idx);
                                    }

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("×").on_hover_text("Remove from queue").clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                });
                            }
                        });
                }
            });

        if let Some(idx) = switch_idx {
            self.current_playlist_index = idx;
            if let Some(target) = self.current_playlist.get(idx).cloned() {
                let stem = target
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("media")
                    .to_string();
                self.load_target_media(&target, &stem, "Playing: ", false);
            }
        }

        if let Some(idx) = remove_idx {
            if idx < self.current_playlist.len() {
                self.current_playlist.remove(idx);
                if self.current_playlist_index >= self.current_playlist.len() && !self.current_playlist.is_empty() {
                    self.current_playlist_index = self.current_playlist.len() - 1;
                }
            }
        }

        self.show_queue_drawer = is_open;
    }
}

impl Drop for FunsyncApp {
    fn drop(&mut self) {
        self.save_resume_position();
    }
}

impl eframe::App for FunsyncApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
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

        // Apply UI High-DPI Scaling, Theme & OSD timing only when changed (saves idle CPU)
        let (current_scale, current_theme, osd_hide_secs) = {
            let cfg = self.config.read();
            (clamp_ui_scale(cfg.ui_scale), cfg.theme_preset, cfg.osd_auto_hide_secs)
        };
        if (current_scale - self.last_applied_scale).abs() > 1e-4 {
            ctx.set_pixels_per_point(current_scale);
            self.last_applied_scale = current_scale;
        }
        if current_theme != self.last_applied_theme {
            crate::ui::theme::apply_theme(ctx, current_theme);
            self.last_applied_theme = current_theme;
        }
        self.osd.auto_hide_secs = osd_hide_secs;
        let canvas_fill = ThemeTokens::for_preset(current_theme).canvas;

        // Consume worker-initiated seeks (A-B loop boundary) and sync embedded player telemetry
        let mut eof_action_to_run: Option<EofAction> = None;
        if let Some(player) = &mut self.embedded_player {
            if let Some(target_secs) = self.mpv.take_pending_seek() {
                let _ = player.seek(target_secs);
                self.eof_handled = false;
            }
            let cur_pos = player.get_time_pos().unwrap_or(0.0);
            let dur = player.get_duration().unwrap_or(0.0);
            let paused = player.is_paused();
            let spd = player.get_speed();
            let path = player.get_path();
            let paused_for_cache = player.is_paused_for_cache();
            self.mpv.update_from_embedded(path, cur_pos, dur, paused, spd, paused_for_cache);

            if player.eof_reached() && !self.eof_handled {
                let (repeat_mode, auto_next, shuffle_mode) = {
                    let cfg = self.config.read();
                    (cfg.repeat_mode, cfg.auto_next_on_eof, cfg.shuffle_mode)
                };
                let action = resolve_eof_action(
                    repeat_mode,
                    auto_next,
                    self.current_playlist.len(),
                    self.current_playlist_index,
                    shuffle_mode,
                );
                if action == EofAction::RepeatCurrent {
                    self.eof_handled = false;
                    let _ = player.seek(0.0);
                    let _ = player.play();
                } else {
                    eof_action_to_run = Some(action);
                }
            }
        }
        match eof_action_to_run {
            Some(EofAction::AdvanceNext) => self.play_next(),
            Some(EofAction::StopAtEnd) => {
                self.eof_handled = true;
                if let Some(player) = &mut self.embedded_player {
                    let _ = player.pause();
                }
                self.save_resume_position();
                self.worker.pause_sync();
            }
            _ => {}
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
                    if self.selected_collection.is_some() {
                        self.refresh_active_collection();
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
                        "⚠",
                        &format!("AI script failed for '{}'", stem),
                        Color32::from_rgb(248, 113, 113),
                    );
                    self.status_message = Some((format!("AI script generation failed for '{stem}': {message}"), Instant::now()));
                }
            }
        }

        // Poll async file picker results (media, subtitle, or funscript)
        while let Ok(res) = self.file_dialog_rx.try_recv() {
            match res {
                PickerResult::Media(file_path) => {
                    self.play_video_path(&file_path);
                    self.app_mode = AppMode::Player;
                    let name = file_path.file_name().unwrap_or_default().to_string_lossy();
                    self.osd.show_toast("📂", &format!("Opened {name}"), COLOR_CYAN);
                }
                PickerResult::Subtitle(sub_path) => {
                    let name = sub_path.file_name().unwrap_or_default().to_string_lossy().to_string();
                    if let Some(player) = &mut self.embedded_player {
                        match player.add_external_subtitle(&sub_path) {
                            Ok(()) => self.osd.show_toast("💬", &format!("Loaded subtitle: {name}"), COLOR_CYAN),
                            Err(e) => self.osd.show_toast("⚠", &format!("Subtitle load error: {e}"), Color32::from_rgb(248, 113, 113)),
                        }
                    }
                }
                PickerResult::Funscript(script_path) => {
                    if let Some(ref vid_path) = self.worker.get_metrics().current_video_path {
                        let s_name = script_path.file_name().unwrap_or_default().to_string_lossy().to_string();
                        match self.worker.set_active_primary_script(vid_path, &script_path) {
                            Ok(()) => {
                                {
                                    let mut cfg = self.config.write();
                                    cfg.selected_scripts.insert(vid_path.clone(), script_path);
                                    let _ = cfg.save();
                                }
                                self.osd.show_toast("⚡", &format!("Attached {s_name}"), COLOR_EMERALD);
                                self.set_status(format!("Attached funscript: {s_name}"));
                            }
                            Err(e) => {
                                self.osd.show_toast("⚠", &format!("Script error: {e}"), Color32::from_rgb(248, 113, 113));
                            }
                        }
                    }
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
                    if is_media_file(&p) {
                        videos.push(p);
                    } else if let Some(ext) = p.extension().and_then(|s| s.to_str()).map(|s| s.to_lowercase()) {
                        if ext == "funscript" {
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
                self.set_status(format!("🎬 Loaded dropped media: {}", vid.file_name().and_then(|n| n.to_str()).unwrap_or("media")));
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
            .frame(Frame::none().fill(canvas_fill))
            .show(ctx, |ui| {
                match self.app_mode {
                    AppMode::Player => {
                        let (aspect_mode, shuffle_mode, repeat_mode) = {
                            let cfg = self.config.read();
                            (cfg.aspect_ratio, cfg.shuffle_mode, cfg.repeat_mode)
                        };
                        let running_ai_video = self.ai_generator.get_running_video();
                        let events = PlayerView::render(
                            ctx,
                            ui,
                            cur_secs,
                            dur_secs,
                            self.volume,
                            self.last_volume_hud,
                            self.watermark_hud,
                            self.is_fullscreen,
                            aspect_mode,
                            &mut self.embedded_player,
                            self.gl.as_deref(),
                            &metrics,
                            &mpv_stat,
                            &intiface_stat,
                            is_panic,
                            shuffle_mode,
                            repeat_mode,
                            self.calibration_drawer_open,
                            &mut self.osd,
                            &self.thumbnails,
                            running_ai_video.as_ref(),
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
                            &mut self.selected_collection,
                        );
                        for event in events {
                            self.handle_library_event(event);
                        }
                    }
                    AppMode::Settings => {
                        let back_label = match self.previous_app_mode {
                            AppMode::Player => "◀ Back to Player",
                            _ => "◀ Back to Library",
                        };
                        let events = SettingsView::render(
                            ctx,
                            ui,
                            &mut self.settings_view_state,
                            &self.config,
                            &intiface_stat,
                            &self.thumbnails,
                            &metrics,
                            &mpv_stat,
                            back_label,
                        );
                        for event in events {
                            self.handle_settings_event(ctx, event);
                        }
                    }
                }
            });

        let is_rebinding = self.app_mode == AppMode::Settings
            && self.settings_view_state.rebinding_action.is_some();

        // File Explorer & Navigation Keyboard Shortcuts in Library Mode
        if self.app_mode == AppMode::Library && !ctx.wants_keyboard_input() && !is_rebinding {
            let alt_down = ctx.input(|i| i.modifiers.alt);
            let ctrl_down = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
            let bindings = self.config.read().effective_keybindings();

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
            } else if action_pressed(ctx, &bindings, "EditPath")
                && !self.filter_only_favorites
                && self.selected_playlist.is_none()
                && self.selected_collection.is_none()
                && !self.library_view_state.editing_path
            {
                let cur = self.library.get_state().current_dir;
                self.library_view_state.path_edit_buf = cur.to_string_lossy().to_string();
                self.library_view_state.editing_path = true;
                self.library_view_state.focus_path_input = true;
            }
        }

        // Keyboard Shortcuts (respecting active mode, exact modifiers, and user keybindings)
        if !ctx.wants_keyboard_input() && !is_rebinding {
            let (bindings, preset, seek_step) = {
                let cfg = self.config.read();
                (
                    cfg.effective_keybindings(),
                    cfg.keymap_preset,
                    cfg.seek_step_secs.clamp(1.0, 60.0),
                )
            };
            let ctrl_down = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
            let has_any_mod = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command || i.modifiers.alt || i.modifiers.shift);

            // Global: Emergency Panic Stop
            if action_pressed(ctx, &bindings, "PanicStop") {
                self.worker.toggle_panic();
                let is_p = self.worker.is_panic();
                self.osd.show_toast(
                    if is_p { "⛔" } else { "▶" },
                    if is_p { "EMERGENCY STOP ENGAGED — HARDWARE HALTED" } else { "Hardware Resumed" },
                    if is_p { Color32::from_rgb(239, 68, 68) } else { Color32::from_rgb(74, 222, 128) },
                );
            }

            // Global: Open File
            if action_pressed(ctx, &bindings, "OpenFile") {
                self.open_file_dialog_async(ctx);
            }

            // Global: Ctrl + (= / Plus / - / 0) UI Scale Zoom
            if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)) {
                let new_scale = {
                    let mut cfg = self.config.write();
                    cfg.ui_scale = clamp_ui_scale(((cfg.ui_scale + 0.10) * 20.0).round() / 20.0);
                    let _ = cfg.save();
                    cfg.ui_scale
                };
                ctx.set_pixels_per_point(new_scale);
                self.last_applied_scale = new_scale;
                self.osd.show_toast("🔍", &format!("UI Scale: {:.0}%", new_scale * 100.0), COLOR_CYAN);
            } else if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::Minus)) {
                let new_scale = {
                    let mut cfg = self.config.write();
                    cfg.ui_scale = clamp_ui_scale(((cfg.ui_scale - 0.10) * 20.0).round() / 20.0);
                    let _ = cfg.save();
                    cfg.ui_scale
                };
                ctx.set_pixels_per_point(new_scale);
                self.last_applied_scale = new_scale;
                self.osd.show_toast("🔍", &format!("UI Scale: {:.0}%", new_scale * 100.0), COLOR_CYAN);
            } else if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::Num0)) {
                {
                    let mut cfg = self.config.write();
                    cfg.ui_scale = 1.0;
                    let _ = cfg.save();
                }
                ctx.set_pixels_per_point(1.0);
                self.last_applied_scale = 1.0;
                self.osd.show_toast("🔍", "UI Scale: 100% (Reset)", COLOR_CYAN);
            }

            // Global: F12 Diagnostics Log Console
            if !has_any_mod && ctx.input(|i| i.key_pressed(egui::Key::F12)) {
                self.show_debug_console = !self.show_debug_console;
            }

            // Global: Escape dismisses overlays/drawers/fullscreen/mode
            if !has_any_mod && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                if self.show_queue_drawer {
                    self.show_queue_drawer = false;
                } else if self.calibration_drawer_open {
                    self.calibration_drawer_open = false;
                } else if self.ai_dialog_open {
                    self.ai_dialog_open = false;
                } else if self.is_fullscreen {
                    self.toggle_fullscreen(ctx);
                    self.osd.show_toast("⛶", "Windowed", Color32::WHITE);
                } else if self.app_mode == AppMode::Settings {
                    if self.previous_app_mode == AppMode::Library {
                        self.enter_library_mode();
                    } else {
                        self.app_mode = self.previous_app_mode;
                    }
                } else if self.app_mode == AppMode::Player {
                    self.enter_library_mode();
                }
            }

            // Global: Unmodified L switches Library <-> Player when a session exists
            if !has_any_mod && ctx.input(|i| i.key_pressed(egui::Key::L)) {
                match self.app_mode {
                    AppMode::Player | AppMode::Settings => self.enter_library_mode(),
                    AppMode::Library if metrics.current_video_path.is_some() || mpv_stat.is_active => {
                        self.app_mode = AppMode::Player;
                    }
                    _ => {}
                }
            }

            // Player-only playback hotkeys (never misfire in Library or Settings)
            if self.app_mode == AppMode::Player {
                if action_pressed(ctx, &bindings, "PlayPause") {
                    self.toggle_pause();
                    let p = self.worker.get_metrics().is_playing;
                    self.osd.show_toast(if p { "▶" } else { "⏸" }, if p { "Playing" } else { "Paused" }, COLOR_CYAN);
                }
                if action_pressed(ctx, &bindings, "Fullscreen")
                    || (!has_any_mod && ctx.input(|i| i.key_pressed(egui::Key::F11)))
                {
                    self.toggle_fullscreen(ctx);
                    self.osd.show_toast("⛶", if self.is_fullscreen { "Fullscreen" } else { "Windowed" }, Color32::WHITE);
                }
                if action_pressed(ctx, &bindings, "ToggleQueue") {
                    self.show_queue_drawer = !self.show_queue_drawer;
                }
                if action_pressed(ctx, &bindings, "CycleAspectRatio") {
                    self.handle_player_event(ctx, PlayerEvent::CycleAspectRatio);
                }
                if action_pressed(ctx, &bindings, "Mute") {
                    self.toggle_mute();
                }
                if action_pressed(ctx, &bindings, "ClearLoop") {
                    self.handle_player_event(ctx, PlayerEvent::ClearLoop);
                }
                if action_pressed(ctx, &bindings, "SetLoopA") {
                    let cur = self.mpv.get_status().position_secs;
                    self.handle_player_event(ctx, PlayerEvent::SetLoopA(cur));
                }
                if action_pressed(ctx, &bindings, "SetLoopB") {
                    let cur = self.mpv.get_status().position_secs;
                    self.handle_player_event(ctx, PlayerEvent::SetLoopB(cur));
                }
                if action_pressed(ctx, &bindings, "SyncOffsetMinus") {
                    let off = {
                        let mut cfg = self.config.write();
                        cfg.global_offset_ms = (cfg.global_offset_ms - 10).clamp(-500, 500);
                        let _ = cfg.save();
                        cfg.global_offset_ms
                    };
                    self.osd.show_toast("⚡", &format!("Sync Offset: -10ms ({off}ms)"), COLOR_CYAN);
                }
                if action_pressed(ctx, &bindings, "SyncOffsetPlus") {
                    let off = {
                        let mut cfg = self.config.write();
                        cfg.global_offset_ms = (cfg.global_offset_ms + 10).clamp(-500, 500);
                        let _ = cfg.save();
                        cfg.global_offset_ms
                    };
                    self.osd.show_toast("⚡", &format!("Sync Offset: +10ms ({off}ms)"), COLOR_CYAN);
                }
                if action_pressed(ctx, &bindings, "FrameStepBack") {
                    self.handle_player_event(ctx, PlayerEvent::FrameStepBack);
                }
                if action_pressed(ctx, &bindings, "FrameStepForward") {
                    self.handle_player_event(ctx, PlayerEvent::FrameStepForward);
                }
                if action_pressed(ctx, &bindings, "ToggleRepeat") {
                    self.handle_player_event(ctx, PlayerEvent::CycleRepeatMode);
                }
                if action_pressed(ctx, &bindings, "Screenshot") {
                    self.handle_player_event(ctx, PlayerEvent::TakeScreenshot);
                }
                if action_pressed(ctx, &bindings, "NextTrack") {
                    self.play_next();
                    self.osd.show_toast("⏭", "Next Media", Color32::WHITE);
                }
                if action_pressed(ctx, &bindings, "PrevTrack") {
                    self.play_prev();
                    self.osd.show_toast("⏮", "Previous Media", Color32::WHITE);
                }

                // Volume up / down from user keybindings
                if action_pressed(ctx, &bindings, "VolumeUp") {
                    self.adjust_volume(5.0);
                    self.osd.show_toast("🔊", &format!("Volume {:.0}%", self.volume), Color32::WHITE);
                }
                if action_pressed(ctx, &bindings, "VolumeDown") {
                    self.adjust_volume(-5.0);
                    self.osd.show_toast("🔉", &format!("Volume {:.0}%", self.volume), Color32::WHITE);
                }

                // Seek backward / forward (+ VLC Ctrl/Alt multi-step and MPV Up/Down +-60s)
                let step = if preset == KeymapPreset::Vlc { 3.0 } else { seek_step };
                if action_pressed(ctx, &bindings, "SeekBackward") {
                    self.seek_relative(-step);
                    self.osd.show_toast("⏪", &format!("-{step:.0}s Seek"), Color32::from_rgb(56, 189, 248));
                } else if preset == KeymapPreset::Vlc {
                    let alt_down = ctx.input(|i| i.modifiers.alt);
                    if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                        self.seek_relative(-60.0);
                        self.osd.show_toast("⏪", "-60s Seek", Color32::from_rgb(56, 189, 248));
                    } else if alt_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                        self.seek_relative(-10.0);
                        self.osd.show_toast("⏪", "-10s Seek", Color32::from_rgb(56, 189, 248));
                    }
                }
                if action_pressed(ctx, &bindings, "SeekForward") {
                    self.seek_relative(step);
                    self.osd.show_toast("⏩", &format!("+{step:.0}s Seek"), Color32::from_rgb(56, 189, 248));
                } else if preset == KeymapPreset::Vlc {
                    let alt_down = ctx.input(|i| i.modifiers.alt);
                    if ctrl_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                        self.seek_relative(60.0);
                        self.osd.show_toast("⏩", "+60s Seek", Color32::from_rgb(56, 189, 248));
                    } else if alt_down && ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                        self.seek_relative(10.0);
                        self.osd.show_toast("⏩", "+10s Seek", Color32::from_rgb(56, 189, 248));
                    }
                }
                if preset == KeymapPreset::Mpv && !has_any_mod {
                    if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp))
                        && bindings.get("VolumeUp").map(String::as_str) != Some("Up")
                    {
                        self.seek_relative(60.0);
                        self.osd.show_toast("⏩", "+60s Seek", Color32::from_rgb(56, 189, 248));
                    }
                    if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown))
                        && bindings.get("VolumeDown").map(String::as_str) != Some("Down")
                    {
                        self.seek_relative(-60.0);
                        self.osd.show_toast("⏪", "-60s Seek", Color32::from_rgb(56, 189, 248));
                    }
                }
            }
        }

        // Overlays & Dialogs
        if CalibrationDrawer::render(
            ctx,
            &mut self.calibration_drawer_open,
            &mut self.right_drawer_tab,
            &self.intiface,
            &self.config,
            &self.worker,
            &metrics,
            &mut self.embedded_player,
        ) {
            self.open_settings();
        }

        self.render_queue_drawer(ctx);

        self.render_ai_generator_dialog(ctx);

        self.debug_console.render(ctx, &mut self.show_debug_console);

        // Global OSD toast notifications across all modes (Player & Library)
        let top_offset = if self.app_mode == AppMode::Player {
            let top_margin = if self.is_fullscreen { 20.0 } else { 12.0 };
            top_margin + 44.0 + 14.0
        } else {
            24.0
        };
        self.osd.render_toasts(ctx, ctx.screen_rect(), top_offset);

        // Subtle unobtrusive bottom-right status pill in Library/Settings modes
        let status_active = if let Some((ref msg, ts)) = self.status_message {
            let elapsed = ts.elapsed().as_secs_f32();
            if elapsed < 4.5 {
                if self.app_mode != AppMode::Player {
                    let alpha = if elapsed > 3.7 {
                        ((4.5 - elapsed) / 0.8).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let bottom_y = if metrics.current_video_path.is_some() || mpv_stat.is_active {
                        -80.0
                    } else {
                        -14.0
                    };
                    egui::Area::new(egui::Id::new("funsync_status_pill"))
                        .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, bottom_y])
                        .interactable(false)
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            Frame::none()
                                .fill(Color32::from_rgba_unmultiplied(12, 18, 30, (220.0 * alpha) as u8))
                                .stroke(egui::Stroke::new(
                                    1.0_f32,
                                    Color32::from_rgba_unmultiplied(0, 240, 255, (70.0 * alpha) as u8),
                                ))
                                .rounding(egui::Rounding::same(8.0))
                                .inner_margin(egui::Margin::symmetric(10.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(msg)
                                            .size(11.0)
                                            .color(Color32::from_rgba_unmultiplied(226, 232, 240, (240.0 * alpha) as u8)),
                                    );
                                });
                        });
                }
                true
            } else {
                self.status_message = None;
                false
            }
        } else {
            false
        };

        // Adaptive repaint cadence: 60Hz during active playback/animations/scanning, 4Hz idle
        let is_playing_video = self.app_mode == AppMode::Player && !mpv_stat.paused;
        let animating_vol = self.last_volume_hud.map_or(false, |(t, _)| t.elapsed().as_secs_f32() < 1.6);
        let animating_wm = self.watermark_hud.map_or(false, |(t, _)| t.elapsed().as_secs_f32() < 0.55);
        let needs_fast_repaint = is_playing_video
            || self.ai_generator.is_running()
            || self.ai_generator.queue_len() > 0
            || self.library.get_state().is_scanning
            || self.calibration_drawer_open
            || self.is_scrubbing
            || self.pending_canvas_click.is_some()
            || !self.osd.toasts.is_empty()
            || animating_vol
            || animating_wm
            || status_active;
        let interval_ms = if needs_fast_repaint { 16 } else { 250 };
        ctx.request_repaint_after(std::time::Duration::from_millis(interval_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;

    #[test]
    fn test_parse_keybinding_spec_modifiers_and_alternatives() {
        let panic = parse_keybinding_spec("Shift+Escape / X");
        assert_eq!(panic.len(), 2);
        assert_eq!(
            panic[0],
            KeyCombo {
                key: egui::Key::Escape,
                ctrl: false,
                alt: false,
                shift: true,
            }
        );
        assert_eq!(
            panic[1],
            KeyCombo {
                key: egui::Key::X,
                ctrl: false,
                alt: false,
                shift: false,
            }
        );

        let open = parse_keybinding_spec("Ctrl+O");
        assert_eq!(
            open,
            vec![KeyCombo {
                key: egui::Key::O,
                ctrl: true,
                alt: false,
                shift: false,
            }]
        );

        let loop_keys = parse_keybinding_spec("[");
        assert_eq!(
            loop_keys,
            vec![KeyCombo {
                key: egui::Key::OpenBracket,
                ctrl: false,
                alt: false,
                shift: false,
            }]
        );
    }

    #[test]
    fn test_resolve_eof_and_shuffle_repeat_behavior() {
        // 1-track playlist with Repeat Off must stop instead of replaying infinitely
        assert_eq!(
            resolve_eof_action(PlaybackRepeatMode::Off, true, 1, 0, false),
            EofAction::StopAtEnd
        );
        // 1-track playlist with RepeatOne replays itself
        assert_eq!(
            resolve_eof_action(PlaybackRepeatMode::RepeatOne, true, 1, 0, false),
            EofAction::RepeatCurrent
        );
        // Repeat Off advances until the last track, then stops
        assert_eq!(
            resolve_eof_action(PlaybackRepeatMode::Off, true, 3, 1, false),
            EofAction::AdvanceNext
        );
        assert_eq!(
            resolve_eof_action(PlaybackRepeatMode::Off, true, 3, 2, false),
            EofAction::StopAtEnd
        );
        // RepeatAll advances even from last item
        assert_eq!(
            resolve_eof_action(PlaybackRepeatMode::RepeatAll, true, 3, 2, false),
            EofAction::AdvanceNext
        );

        // Shuffle never immediately picks the current track when len > 1
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        for cur in 0..4 {
            for _ in 0..20 {
                let next = pick_next_playlist_index(cur, 4, true, &mut rng);
                assert_ne!(next, cur);
                assert!(next < 4);
            }
        }
    }
}
