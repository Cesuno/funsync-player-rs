use crate::ai_generator::{AiGenerator, AiJobParams, AiJobState, AiStylePreset};
use crate::config::{AppConfig, SortOption, ViewMode};
use crate::embedded_player::EmbeddedPlayer;
use crate::intiface::IntifaceClient;
use crate::library::{LibraryManager, MediaItem};
use crate::mpv_controller::MpvController;
use crate::sync_worker::SyncWorker;
use crate::thumbnails::ThumbnailManager;
use crate::vibration_mapper::{MotorConfig, VibrationMode};
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use parking_lot::RwLock;
use rand::Rng;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// Texture UV coordinates for libmpv OpenGL FBO rendering into egui.
/// Horizontal axis: 0.0 -> 1.0 (unmirrored left-to-right).
/// Vertical axis: 1.0 -> 0.0 (vertically inverted to align OpenGL bottom-left origin with egui top-left origin).
const VIDEO_TEXTURE_UV: egui::Rect = egui::Rect::from_min_max(egui::pos2(0.0, 1.0), egui::pos2(1.0, 0.0));

#[derive(PartialEq, Eq, Clone, Copy)]
enum ActiveTab {
    Library,
    Calibration,
    NowPlaying,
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
    use_embedded_player: bool,
    current_playlist: Vec<PathBuf>,
    current_playlist_index: usize,
    volume: f64,
    last_volume_hud: Option<(Instant, f64)>,
    is_fullscreen: bool,
    last_mouse_pos: Option<egui::Pos2>,
    last_mouse_activity: Instant,
    active_tab: ActiveTab,
    search_query: String,
    filter_only_scripts: bool,
    filter_only_favorites: bool,
    selected_playlist: Option<String>,
    new_playlist_name: String,
    hovered_video: Option<(PathBuf, Instant)>,
    status_message: Option<(String, Instant)>,
    ai_generator: Arc<AiGenerator>,
    ai_dialog_open: bool,
    ai_dialog_video: Option<PathBuf>,
    ai_dialog_variant: String,
    ai_dialog_preset: AiStylePreset,
    ai_dialog_params: AiJobParams,
    intiface_dialog_open: bool,
    pub osd: crate::ui::osd::OsdController,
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
                    eprintln!("⚠️ Failed to initialize embedded libmpv player: {e}. Falling back to external MPV.");
                    None
                }
            }
        } else {
            None
        };

        let use_embedded_player = embedded_player.is_some();

        crate::ui::theme::setup_custom_theme(&cc.egui_ctx);

        Self {
            config,
            library,
            mpv,
            intiface,
            worker,
            thumbnails,
            gl,
            embedded_player,
            use_embedded_player,
            current_playlist: Vec::new(),
            current_playlist_index: 0,
            volume: 100.0,
            last_volume_hud: None,
            is_fullscreen: false,
            last_mouse_pos: None,
            last_mouse_activity: Instant::now(),
            active_tab: ActiveTab::Library,
            search_query: String::new(),
            filter_only_scripts: false,
            filter_only_favorites: false,
            selected_playlist: None,
            new_playlist_name: String::new(),
            hovered_video: None,
            status_message: None,
            ai_generator: Arc::new(AiGenerator::new()),
            ai_dialog_open: false,
            ai_dialog_video: None,
            ai_dialog_variant: "ai".to_string(),
            ai_dialog_preset: AiStylePreset::Balanced,
            ai_dialog_params: AiJobParams::default(),
            intiface_dialog_open: false,
            osd: crate::ui::osd::OsdController::new(),
        }
    }

    pub fn open_ai_generator_dialog(&mut self, video_path: PathBuf) {
        let mut params = AiJobParams::new_for_video(&video_path, "ai");
        AiStylePreset::Balanced.apply_to_params(&mut params);
        self.ai_dialog_video = Some(video_path);
        self.ai_dialog_variant = "ai".to_string();
        self.ai_dialog_preset = AiStylePreset::Balanced;
        self.ai_dialog_params = params;
        self.ai_dialog_open = true;
        self.ai_generator.reset_state();
    }

    fn play_video_path(&mut self, video_path: &Path) {
        let state = self.library.get_state();
        if let Some(item) = state.items.iter().find(|it| it.video_path == video_path) {
            self.play_media_item(&item.clone());
        } else {
            let stem = video_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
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

        let mut filtered: Vec<MediaItem> = lib_state
            .items
            .into_iter()
            .filter(|item| {
                let matches_q = q.is_empty() || item.title.to_lowercase().contains(&q);
                let matches_script = !self.filter_only_scripts
                    || item.primary_funscript.is_some()
                    || item.edge_funscript.is_some()
                    || item.gush_funscript.is_some();
                let matches_fav = !self.filter_only_favorites || cfg.favorites.contains(&item.video_path);

                let matches_playlist = match &self.selected_playlist {
                    Some(name) => cfg
                        .playlists
                        .get(name)
                        .map(|list| list.contains(&item.video_path))
                        .unwrap_or(false),
                    None => true,
                };

                matches_q && matches_script && matches_fav && matches_playlist
            })
            .collect();

        LibraryManager::sort_items(&mut filtered, cfg.sort_by);
        filtered
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
        self.last_mouse_activity = Instant::now();
    }

    fn play_media_item(&mut self, item: &MediaItem) {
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

        if self.use_embedded_player {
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
                self.active_tab = ActiveTab::NowPlaying;
                self.set_status(format!("Playing '{}' (Embedded Hardware VA-API/NVDEC)", item.title));
            } else {
                let _ = self.worker.play_playlist(&self.current_playlist, self.current_playlist_index);
                self.active_tab = ActiveTab::NowPlaying;
                self.set_status(format!("Playing '{}' in MPV window", item.title));
            }
        } else {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.pause();
            }
            let res = self.worker.play_playlist(&self.current_playlist, self.current_playlist_index);
            match res {
                Ok(_) => {
                    self.active_tab = ActiveTab::NowPlaying;
                    self.set_status(format!("Playing '{}' in external MPV window", item.title));
                }
                Err(e) => {
                    self.set_status(format!("Error loading video: {e}"));
                }
            }
        }
    }

    fn play_next(&mut self) {
        if self.current_playlist.is_empty() {
            let items = self.get_active_items();
            self.current_playlist = items.iter().map(|it| it.video_path.clone()).collect();
        }

        if self.current_playlist.is_empty() {
            return;
        }

        if self.config.read().shuffle_mode {
            let mut rng = rand::thread_rng();
            self.current_playlist_index = rng.gen_range(0..self.current_playlist.len());
        } else {
            self.current_playlist_index = (self.current_playlist_index + 1) % self.current_playlist.len();
        }

        let target = self.current_playlist[self.current_playlist_index].clone();
        self.worker.update_active_scripts_for_path(&target);

        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.load_file(&target);
                let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                self.set_status(format!("Next: {stem}"));
            }
        } else {
            self.mpv.playlist_next();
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

        self.current_playlist_index = if self.current_playlist_index == 0 {
            self.current_playlist.len() - 1
        } else {
            self.current_playlist_index - 1
        };

        let target = self.current_playlist[self.current_playlist_index].clone();
        self.worker.update_active_scripts_for_path(&target);

        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.load_file(&target);
                let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                self.set_status(format!("Previous: {stem}"));
            }
        } else {
            self.mpv.playlist_prev();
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
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let cur = player.get_time_pos().unwrap_or(0.0);
                let _ = player.seek((cur + offset_secs).max(0.0));
                if player.is_paused() {
                    self.worker.pause_sync();
                }
            }
        } else {
            self.mpv.seek(offset_secs);
            if self.mpv.get_status().paused {
                self.worker.pause_sync();
            }
        }
    }

    fn seek_absolute(&mut self, target_secs: f64) {
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.seek(target_secs.max(0.0));
                if player.is_paused() {
                    self.worker.pause_sync();
                }
            }
        } else {
            self.mpv.seek_absolute(target_secs);
            if self.mpv.get_status().paused {
                self.worker.pause_sync();
            }
        }
    }

    fn toggle_pause(&mut self) {
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.toggle_pause();
                let paused = player.is_paused();
                self.mpv.update_from_embedded(
                    player.get_path(),
                    player.get_time_pos().unwrap_or(0.0),
                    player.get_duration().unwrap_or(0.0),
                    paused,
                    player.get_speed(),
                );
                if paused {
                    self.worker.pause_sync();
                }
            }
        } else {
            let was_paused = self.mpv.get_status().paused;
            self.mpv.toggle_pause();
            if !was_paused {
                self.worker.pause_sync();
            }
        }
    }

    fn set_speed(&mut self, speed: f64) {
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.set_speed(speed);
            }
        } else {
            self.mpv.set_speed(speed);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        self.mpv.set_volume(self.volume as i64);
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let _ = player.set_volume(self.volume);
            }
        }
        self.last_volume_hud = Some((Instant::now(), self.volume));
    }

    fn adjust_volume(&mut self, delta: f64) {
        self.set_volume(self.volume + delta);
    }
}

impl eframe::App for FunsyncApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Continuous repaint for smooth 50Hz meters, animations, and video playback
        ctx.request_repaint_after(std::time::Duration::from_millis(16));

        // Register native OpenGL texture for embedded player on first frame
        if let Some(player) = &mut self.embedded_player {
            if player.egui_texture_id.is_none() {
                let tex_id = frame.register_native_glow_texture(player.framebuffer.texture);
                player.egui_texture_id = Some(tex_id);
            }
        }

        // Mouse position tracking for auto-hiding OSD in fullscreen
        let current_mouse_pos = ctx.input(|i| i.pointer.hover_pos());
        if current_mouse_pos != self.last_mouse_pos && current_mouse_pos.is_some() {
            self.last_mouse_pos = current_mouse_pos;
            self.last_mouse_activity = Instant::now();
        }

        // Apply UI High-DPI Scaling
        let current_scale = self.config.read().ui_scale;
        ctx.set_pixels_per_point(current_scale);

        // Sync player state
        if self.use_embedded_player {
            if let Some(player) = &mut self.embedded_player {
                let cur_pos = player.get_time_pos().unwrap_or(0.0);
                let dur = player.get_duration().unwrap_or(0.0);
                let paused = player.is_paused();
                let spd = player.get_speed();
                let path = player.get_path();
                self.mpv.update_from_embedded(path, cur_pos, dur, paused, spd);

                if player.eof_reached() && self.config.read().auto_next_on_eof {
                    self.play_next();
                }
            }
        } else {
            if let Some(new_path) = self.mpv.take_file_changed() {
                self.worker.update_active_scripts_for_path(&new_path);
                let stem = new_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
                self.set_status(format!("Track changed in MPV: {}", stem));
            }

            if self.mpv.take_eof() {
                if self.config.read().auto_next_on_eof {
                    self.play_next();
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

                let available = crate::library::LibraryManager::discover_funscripts_for_video(vid);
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
                };

                self.play_media_item(&item);
                self.set_status(format!("🎬 Loaded dropped video & paired funscript: {}", vid.file_name().and_then(|n| n.to_str()).unwrap_or("video")));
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

        let show_chrome = !(self.is_fullscreen && self.active_tab == ActiveTab::NowPlaying);

        // Top Navigation & Status Bar
        if show_chrome {
            egui::TopBottomPanel::top("top_header")
                .frame(egui::Frame::none()
                    .fill(Color32::from_rgb(12, 15, 22))
                    .inner_margin(egui::Margin::symmetric(14.0, 6.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 32, 46)))
                )
                .show(ctx, |ui| {
                    let avail_w = ui.available_width();
                    let is_compact = avail_w < 900.0;
                    let is_ultra_compact = avail_w < 680.0;

                    // ROW 1: Utility Bar (Brand, Intiface Hardware Pill, Scale, Mode, Panic Stop)
                    ui.horizontal(|ui| {
                        // Brand & Title
                        ui.horizontal(|ui| {
                            ui.heading(RichText::new("⚡ FunSync").color(Color32::from_rgb(0, 229, 255)).strong().size(17.0));
                            if !is_ultra_compact {
                                ui.heading(RichText::new("Player").color(Color32::WHITE).strong().size(17.0));
                            }
                        });

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Intiface Connection Status Pill Button
                        if crate::ui::haptic_hud::HapticHud::render_status_pill(ui, &intiface_stat, is_compact) {
                            self.intiface_dialog_open = !self.intiface_dialog_open;
                        }

                        if intiface_stat.connected && !is_compact {
                            let edge_online = intiface_stat.edge_device_index.is_some();
                            let edge_txt = if edge_online { "⚡ Edge 2" } else { "⚡ Edge 2 (Off)" };
                            let edge_col = if edge_online { Color32::from_rgb(56, 189, 248) } else { Color32::from_rgb(100, 116, 139) };
                            ui.label(RichText::new(edge_txt).size(11.0).color(edge_col).strong());

                            let gush_online = intiface_stat.gush_device_index.is_some();
                            let gush_txt = if gush_online { "🌸 Gush 2" } else { "🌸 Gush 2 (Off)" };
                            let gush_col = if gush_online { Color32::from_rgb(244, 114, 182) } else { Color32::from_rgb(100, 116, 139) };
                            ui.label(RichText::new(gush_txt).size(11.0).color(gush_col).strong());

                            let scan_label = if intiface_stat.is_scanning { "🔄 Scanning..." } else { "🔍 Scan" };
                            if ui.button(RichText::new(scan_label).size(11.0)).clicked() {
                                self.intiface.start_scanning();
                                self.set_status("Started Bluetooth device scan...");
                            }
                        }

                        // Right-aligned utility actions
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Panic Stop Button
                            let (btn_text, btn_bg, btn_stroke) = if is_panic {
                                (if is_ultra_compact { "⚠️ PAUSED" } else { "⚠️ TOYS PAUSED (Resume)" }, Color32::from_rgb(190, 110, 0), Color32::from_rgb(255, 180, 0))
                            } else {
                                (if is_ultra_compact { "🛑 STOP" } else { "🛑 PANIC STOP [Space]" }, Color32::from_rgb(160, 25, 35), Color32::from_rgb(255, 60, 75))
                            };

                            let panic_btn = egui::Button::new(RichText::new(btn_text).color(Color32::WHITE).strong().size(11.0))
                                .fill(btn_bg)
                                .stroke(Stroke::new(1.0_f32, btn_stroke));
                            if ui.add(panic_btn).clicked() {
                                self.worker.toggle_panic();
                                if self.worker.is_panic() {
                                    self.set_status("Emergency stop engaged! Toys stopped.");
                                } else {
                                    self.set_status("Toys resumed.");
                                }
                            }

                            // Player Mode Switch (Embedded vs External)
                            ui.separator();
                            let mode_icon = if self.use_embedded_player {
                                if is_ultra_compact { "📺" } else if is_compact { "📺 In-App" } else { "📺 In-App Player" }
                            } else {
                                if is_ultra_compact { "🪟" } else if is_compact { "🪟 Window" } else { "🪟 Pop-out Window" }
                            };
                            let mode_btn = ui.selectable_label(self.use_embedded_player, RichText::new(mode_icon).strong());
                            if mode_btn.clicked() {
                                self.use_embedded_player = !self.use_embedded_player;
                                if self.use_embedded_player {
                                    self.mpv.stop_external();
                                    if let Some(target) = self.current_playlist.get(self.current_playlist_index) {
                                        if let Some(p) = &mut self.embedded_player {
                                            let _ = p.load_file(target);
                                        }
                                    }
                                    self.set_status("Switched to Embedded In-App Player");
                                } else {
                                    if let Some(p) = &mut self.embedded_player {
                                        let _ = p.pause();
                                    }
                                    let _ = self.worker.play_playlist(&self.current_playlist, self.current_playlist_index);
                                    self.set_status("Switched to External MPV Window");
                                }
                            }

                            // DPI Scaling selector (hidden if ultra compact to preserve room)
                            if !is_ultra_compact {
                                ui.separator();
                                let scale_text = format!("🔍 {:.0}%", current_scale * 100.0);
                                egui::ComboBox::from_id_salt("ui_scale_combo")
                                    .selected_text(scale_text)
                                    .show_ui(ui, |ui| {
                                        for &s in &[1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5] {
                                            let label = format!("{:.0}%", s * 100.0);
                                            if ui.selectable_label((current_scale - s).abs() < 0.01, label).clicked() {
                                                self.config.write().ui_scale = s;
                                                let _ = self.config.write().save();
                                            }
                                        }
                                    });
                            }
                        });
                    });

                    ui.add_space(3.0);
                    ui.separator();
                    ui.add_space(3.0);

                    // ROW 2: Primary Navigation Tabs & Active Media Indicator
                    ui.horizontal(|ui| {
                        let tabs = if is_compact {
                            [
                                (ActiveTab::Library, "📁 Library"),
                                (ActiveTab::NowPlaying, "🎬 Playing"),
                                (ActiveTab::Calibration, "🎛️ Calibrate"),
                            ]
                        } else {
                            [
                                (ActiveTab::Library, "📁 Media Library"),
                                (ActiveTab::NowPlaying, "🎬 Now Playing"),
                                (ActiveTab::Calibration, "🎛️ Dual Calibration"),
                            ]
                        };

                        for (tab, label) in tabs {
                            let is_active = self.active_tab == tab;
                            let tab_btn = egui::Button::new(
                                RichText::new(label)
                                    .strong()
                                    .color(if is_active { Color32::from_rgb(0, 229, 255) } else { Color32::from_rgb(190, 200, 215) })
                            )
                            .fill(if is_active { Color32::from_rgb(0, 48, 75) } else { Color32::from_rgb(20, 25, 36) })
                            .stroke(if is_active { Stroke::new(1.5_f32, Color32::from_rgb(0, 200, 255)) } else { Stroke::new(1.0_f32, Color32::from_rgb(35, 42, 60)) });

                            if ui.add(tab_btn).clicked() {
                                self.active_tab = tab;
                            }
                        }

                        // Right side of Row 2: active media breadcrumb if loaded
                        if let Some(media_path) = self.current_playlist.get(self.current_playlist_index) {
                            if avail_w > 720.0 {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let filename = media_path.file_name().and_then(|s| s.to_str()).unwrap_or("Media");
                                    let max_chars = if avail_w < 950.0 { 24 } else { 48 };
                                    let disp = if filename.len() > max_chars {
                                        format!("{}...", &filename[..max_chars])
                                    } else {
                                        filename.to_string()
                                    };
                                    ui.label(RichText::new(format!("▶ {}", disp)).size(11.0).color(Color32::from_rgb(148, 163, 184)));
                                });
                            }
                        }
                    });
                });
        }

        // Bottom Status Bar
        if show_chrome {
            egui::TopBottomPanel::bottom("bottom_bar").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some((ref msg, time)) = self.status_message {
                        if time.elapsed().as_secs() < 5 {
                            ui.label(RichText::new(msg).color(Color32::LIGHT_BLUE));
                        }
                    } else if metrics.is_playing {
                        ui.label(RichText::new(format!(
                            "Playing: {} | Pos: {:.1}s | Edge M1: {:.0}% | M2: {:.0}% | Gush: {:.0}%",
                            metrics.current_title,
                            mpv_stat.position_secs,
                            metrics.edge_m1_power * 100.0,
                            metrics.edge_m2_power * 100.0,
                            metrics.gush_m1_power * 100.0
                        )).color(Color32::from_rgb(0, 200, 255)));
                    } else if mpv_stat.is_active {
                        ui.label(RichText::new(format!("Active (Paused: {}) | Ready for playback", mpv_stat.paused)).color(Color32::LIGHT_GRAY));
                    } else {
                        ui.label(RichText::new("Ready | Hardware acceleration: Active (VA-API / NVDEC)").color(Color32::GRAY));
                    }
                });
            });
        }

        // Central Panel based on active tab
        egui::CentralPanel::default().show(ctx, |ui| {
            match self.active_tab {
                ActiveTab::Library => self.render_library_tab(ctx, ui),
                ActiveTab::Calibration => self.render_calibration_tab(ui, &metrics, &intiface_stat),
                ActiveTab::NowPlaying => self.render_now_playing_tab(ctx, ui, &metrics, &mpv_stat),
            }
        });

        // Global Keyboard Shortcuts
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.toggle_pause();
            let p = self.worker.get_metrics().is_playing;
            self.osd.show_toast(if p { "▶" } else { "⏸" }, if p { "Playing" } else { "Paused" }, Color32::from_rgb(0, 240, 255));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F) || i.key_pressed(egui::Key::F11)) {
            self.toggle_fullscreen(ctx);
            self.osd.show_toast("⛶", if self.is_fullscreen { "Fullscreen" } else { "Windowed" }, Color32::WHITE);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.is_fullscreen {
            self.toggle_fullscreen(ctx);
            self.osd.show_toast("⛶", "Windowed", Color32::WHITE);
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
            let mut cfg = self.config.write();
            cfg.shuffle_mode = !cfg.shuffle_mode;
            let sm = cfg.shuffle_mode;
            let _ = cfg.save();
            self.osd.show_toast("🔀", if sm { "Shuffle: ON" } else { "Shuffle: OFF" }, Color32::from_rgb(168, 85, 247));
        }

        // Manual Sync Nudge Hotkeys: [ -10ms, ] +10ms
        if ctx.input(|i| i.key_pressed(egui::Key::OpenBracket)) {
            let mut cfg = self.config.write();
            cfg.global_offset_ms = (cfg.global_offset_ms - 10).clamp(-500, 500);
            let off = cfg.global_offset_ms;
            let _ = cfg.save();
            self.osd.show_toast("⚡", &format!("Sync Nudge: -10ms ({}ms total)", off), Color32::from_rgb(0, 240, 255));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::CloseBracket)) {
            let mut cfg = self.config.write();
            cfg.global_offset_ms = (cfg.global_offset_ms + 10).clamp(-500, 500);
            let off = cfg.global_offset_ms;
            let _ = cfg.save();
            self.osd.show_toast("⚡", &format!("Sync Nudge: +10ms ({}ms total)", off), Color32::from_rgb(0, 240, 255));
        }

        // A/B Loop Hotkeys: I sets A, O sets B, \ clears loop
        let cur_pos = if self.use_embedded_player {
            self.embedded_player.as_ref().and_then(|p| p.get_time_pos()).unwrap_or(0.0)
        } else {
            self.mpv.get_status().position_secs
        };

        if ctx.input(|i| i.key_pressed(egui::Key::I)) {
            self.worker.set_loop_a(cur_pos);
            self.osd.show_toast("🔁", &format!("Set Loop Point A at {}", crate::ui::timeline::format_time(cur_pos)), Color32::from_rgb(245, 158, 11));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::O)) {
            self.worker.set_loop_b(cur_pos);
            self.osd.show_toast("🔁", &format!("Set Loop Point B at {}", crate::ui::timeline::format_time(cur_pos)), Color32::from_rgb(245, 158, 11));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Backslash)) {
            self.worker.clear_loop();
            self.osd.show_toast("↺", "Cleared A/B Loop", Color32::from_rgb(245, 158, 11));
        }

        if self.ai_generator.is_running() {
            ctx.request_repaint();
        }

        self.render_ai_generator_dialog(ctx);
        crate::ui::haptic_hud::HapticHud::render_calibration_drawer(
            ctx,
            &mut self.intiface_dialog_open,
            &self.intiface,
            &self.config,
            &metrics,
        );
    }
}

impl FunsyncApp {
    fn render_library_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let lib_state = self.library.get_state();

        // Left Sidebar: Watched Folders + Playlists
        egui::SidePanel::left("library_sidebar_panel")
            .resizable(true)
            .min_width(180.0)
            .max_width(340.0)
            .default_width(240.0)
            .show_inside(ui, |ui| {
                ui.heading(RichText::new("📁 Playlists").size(16.0).strong());
                ui.add_space(4.0);

                // All Videos Playlist
                let is_all = self.selected_playlist.is_none() && !self.filter_only_favorites;
                if ui.selectable_label(is_all, "🎬 All Videos").clicked() {
                    self.selected_playlist = None;
                    self.filter_only_favorites = false;
                }

                // Favorites Playlist
                let fav_count = self.config.read().favorites.len();
                let fav_label = format!("⭐ Favorites ({})", fav_count);
                if ui.selectable_label(self.filter_only_favorites, fav_label).clicked() {
                    self.filter_only_favorites = true;
                    self.selected_playlist = None;
                }

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                // Custom Playlists
                let playlist_names: Vec<String> = self.config.read().playlists.keys().cloned().collect();
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    let mut to_delete = None;
                    for name in &playlist_names {
                        let count = self.config.read().playlists.get(name).map(|v| v.len()).unwrap_or(0);
                        let is_sel = self.selected_playlist.as_deref() == Some(name) && !self.filter_only_favorites;
                        ui.horizontal(|ui| {
                            if ui.selectable_label(is_sel, format!("🎵 {} ({})", name, count)).clicked() {
                                self.selected_playlist = Some(name.clone());
                                self.filter_only_favorites = false;
                            }
                            if ui.small_button("✖").on_hover_text("Delete playlist").clicked() {
                                to_delete = Some(name.clone());
                            }
                        });
                    }

                    if let Some(del_name) = to_delete {
                        self.config.write().playlists.remove(&del_name);
                        let _ = self.config.write().save();
                        if self.selected_playlist.as_deref() == Some(&del_name) {
                            self.selected_playlist = None;
                        }
                    }
                });

                // Add New Playlist Input
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_playlist_name).hint_text("New Playlist...").desired_width(120.0));
                    if ui.button("➕ Add").clicked() && !self.new_playlist_name.trim().is_empty() {
                        let name = self.new_playlist_name.trim().to_string();
                        self.config.write().playlists.entry(name.clone()).or_default();
                        let _ = self.config.write().save();
                        self.selected_playlist = Some(name);
                        self.new_playlist_name.clear();
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);

                // Watched Folders Section
                ui.heading(RichText::new("📂 Watched Folders").size(15.0).strong());
                ui.label(RichText::new("Folders scanned for videos").size(11.0).color(Color32::from_rgb(130, 140, 160)));
                ui.add_space(6.0);

                if ui.button("➕ Add Folder...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        self.library.add_folder(folder.clone());
                        {
                            let mut cfg = self.config.write();
                            if !cfg.watched_folders.contains(&folder) {
                                cfg.watched_folders.push(folder);
                                let _ = cfg.save();
                            }
                        }
                        self.set_status("Added folder to watched library");
                    }
                }

                ui.add_space(6.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut to_remove = None;
                    for folder in &lib_state.watched_folders {
                        ui.horizontal(|ui| {
                            let folder_name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("Folder");
                            ui.label(RichText::new(format!("📁 {}", folder_name)).strong());
                            if ui.small_button("✖").on_hover_text("Remove folder").clicked() {
                                to_remove = Some(folder.clone());
                            }
                        });
                        ui.label(RichText::new(folder.to_string_lossy()).size(10.0).color(Color32::from_rgb(120, 130, 150)));
                        ui.add_space(4.0);
                    }

                    if let Some(remove_path) = to_remove {
                        self.library.remove_folder(&remove_path);
                        {
                            let mut cfg = self.config.write();
                            cfg.watched_folders.retain(|f| f != &remove_path);
                            let _ = cfg.save();
                        }
                        self.set_status("Removed folder from library");
                    }
                });

                ui.add_space(8.0);
                if ui.button("🔄 Rescan Folders").clicked() {
                    self.library.rescan();
                    self.set_status("Rescanning folders...");
                }
            });

        // Main Area: Toolbar + Video Browser
        ui.vertical(|ui| {
            // Toolbar (wrapped for fluid responsiveness)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("🔍 Search:").size(14.0).strong());
                let edit_resp = ui.add(egui::TextEdit::singleline(&mut self.search_query).hint_text("Filter by title...").desired_width(200.0));
                if !self.search_query.is_empty() {
                    if ui.small_button("✖").clicked() {
                        self.search_query.clear();
                    }
                }
                let _ = edit_resp;

                ui.checkbox(&mut self.filter_only_scripts, "⚡ Funscripts");
                ui.checkbox(&mut self.filter_only_favorites, "⭐ Favorites");

                ui.separator();

                // Sort Dropdown
                let cur_sort = self.config.read().sort_by;
                egui::ComboBox::from_id_salt("sort_by_combo")
                    .selected_text(format!("↕ {}", cur_sort.display_name()))
                    .show_ui(ui, |ui| {
                        for &opt in &SortOption::ALL {
                            if ui.selectable_label(cur_sort == opt, opt.display_name()).clicked() {
                                self.config.write().sort_by = opt;
                                let _ = self.config.write().save();
                            }
                        }
                    });

                ui.separator();

                // View Mode Toggle (Grid vs List)
                let cur_view = self.config.read().view_mode;
                if ui.selectable_label(cur_view == ViewMode::Grid, "⊞ Grid").clicked() {
                    self.config.write().view_mode = ViewMode::Grid;
                    let _ = self.config.write().save();
                }
                if ui.selectable_label(cur_view == ViewMode::List, "☰ List").clicked() {
                    self.config.write().view_mode = ViewMode::List;
                    let _ = self.config.write().save();
                }

                ui.separator();
                if ui.button(RichText::new("🔀 Shuffle Play").color(Color32::from_rgb(0, 229, 255)).strong()).clicked() {
                    self.play_random();
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            let active_items = self.get_active_items();

            if active_items.is_empty() {
                ui.centered_and_justified(|ui| {
                    if lib_state.watched_folders.is_empty() {
                        ui.label(RichText::new("No folders added yet!\nClick '+ Add Folder' on the left to add your videos and funscripts.").color(Color32::GRAY));
                    } else {
                        ui.label(RichText::new("No videos matching your filter found.").color(Color32::GRAY));
                    }
                });
            } else {
                let view_mode = self.config.read().view_mode;
                match view_mode {
                    ViewMode::Grid => self.render_grid_view(ctx, ui, &active_items),
                    ViewMode::List => self.render_list_view(ctx, ui, &active_items),
                }
            }
        });
    }

    fn render_grid_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, items: &[MediaItem]) {
        let available_width = ui.available_width().max(200.0);
        let min_card_width = 220.0;
        let spacing = 12.0;
        let cols = (((available_width + spacing) / (min_card_width + spacing)).floor() as usize).max(1);
        let card_width = ((available_width - (cols as f32 - 1.0) * spacing) / cols as f32).max(min_card_width);
        let img_height = (card_width * 0.5625).clamp(100.0, 180.0);
        let card_height = img_height + 100.0;

        egui::ScrollArea::vertical().show(ui, |ui| {
            for chunk in items.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for (i, item) in chunk.iter().enumerate() {
                        // Request background poster thumbnail generation (deduplicated & instant)
                        self.thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

                        ui.vertical(|ui| {
                            egui::Frame::group(ui.style())
                                .inner_margin(8.0)
                                .show(ui, |ui| {
                                    ui.set_width(card_width);
                                    ui.set_height(card_height);

                                    // Thumbnail / Video Preview Area (responsive 16:9)
                                    let img_rect_size = Vec2::new(card_width - 4.0, img_height);
                                    let (rect, resp) = ui.allocate_exact_size(img_rect_size, egui::Sense::click());

                                    let is_hovered = resp.hovered();
                                    if is_hovered {
                                        // Request hover preview extraction on-demand only
                                        self.thumbnails.ensure_hover_previews(ctx, &item.video_path, item.duration_secs);

                                        if let Some((ref p, _)) = self.hovered_video {
                                            if p != &item.video_path {
                                                self.hovered_video = Some((item.video_path.clone(), Instant::now()));
                                            }
                                        } else {
                                            self.hovered_video = Some((item.video_path.clone(), Instant::now()));
                                        }
                                    }

                                    let hover_elapsed = if is_hovered {
                                        self.hovered_video
                                            .as_ref()
                                            .filter(|(p, _)| p == &item.video_path)
                                            .map(|(_, t)| t.elapsed())
                                            .unwrap_or(std::time::Duration::ZERO)
                                    } else {
                                        std::time::Duration::ZERO
                                    };

                                    let tex = if is_hovered && hover_elapsed.as_millis() > 100 {
                                        self.thumbnails.get_hover_texture(ctx, &item.video_path, hover_elapsed)
                                    } else {
                                        self.thumbnails.get_poster_texture(ctx, &item.video_path)
                                    };

                                    if let Some(texture) = tex {
                                        ui.painter().image(
                                            texture.id(),
                                            rect,
                                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(25, 25, 30));
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "Video",
                                            egui::FontId::proportional(14.0),
                                            Color32::GRAY,
                                        );
                                    }

                                    // Duration overlay badge on thumbnail
                                    if let Some(dur) = item.duration_secs {
                                        let dur_str = format_time(dur);
                                        let dur_pos = egui::pos2(rect.max.x - 6.0, rect.max.y - 6.0);
                                        ui.painter().text(
                                            dur_pos,
                                            egui::Align2::RIGHT_BOTTOM,
                                            dur_str,
                                            egui::FontId::monospace(10.0),
                                            Color32::WHITE,
                                        );
                                    }

                                    if resp.clicked() {
                                        self.play_media_item(item);
                                    }

                                    ui.add_space(4.0);

                                    // Title with tooltip
                                    let title_label = ui.add(
                                        egui::Label::new(RichText::new(&item.title).size(13.0).strong())
                                            .truncate()
                                    );
                                    title_label.on_hover_text(&item.title);

                                    // Badges row
                                    ui.horizontal(|ui| {
                                        if item.available_funscripts.len() > 1 {
                                            ui.label(RichText::new(format!("[⚡ {} Scripts]", item.available_funscripts.len())).size(10.0).color(Color32::from_rgb(0, 220, 150)).strong());
                                        } else if item.primary_funscript.is_some() {
                                            ui.label(RichText::new("[Script]").size(10.0).color(Color32::from_rgb(0, 220, 150)).strong());
                                        }
                                        if item.edge_funscript.is_some() {
                                            ui.label(RichText::new("[Edge]").size(10.0).color(Color32::from_rgb(255, 180, 50)).strong());
                                        }
                                        if item.gush_funscript.is_some() {
                                            ui.label(RichText::new("[Gush]").size(10.0).color(Color32::from_rgb(255, 100, 200)).strong());
                                        }
                                    });

                                    ui.add_space(4.0);

                                    // Action buttons: Play, AI Script, Favorite, Playlist
                                    ui.horizontal(|ui| {
                                        if ui.button(RichText::new("Play").strong()).clicked() {
                                            self.play_media_item(item);
                                        }

                                        if ui.button(RichText::new("✨ AI").color(Color32::from_rgb(0, 229, 255))).on_hover_text("Generate beat-synced funscript with AI").clicked() {
                                            self.open_ai_generator_dialog(item.video_path.clone());
                                        }

                                        let is_fav = self.config.read().favorites.contains(&item.video_path);
                                        let fav_text = if is_fav { "★" } else { "☆" };
                                        let fav_color = if is_fav { Color32::GOLD } else { Color32::GRAY };
                                        if ui.button(RichText::new(fav_text).color(fav_color)).clicked() {
                                            let mut cfg = self.config.write();
                                            if is_fav {
                                                cfg.favorites.remove(&item.video_path);
                                            } else {
                                                cfg.favorites.insert(item.video_path.clone());
                                            }
                                            let _ = cfg.save();
                                        }

                                        // Playlist popup
                                        let mut add_to_playlist = None;
                                        egui::ComboBox::from_id_salt(format!("card_pl_{}_{}", chunk.len(), i))
                                            .selected_text("+ List")
                                            .show_ui(ui, |ui| {
                                                let playlists = self.config.read().playlists.clone();
                                                for (pl_name, _) in &playlists {
                                                    if ui.selectable_label(false, pl_name).clicked() {
                                                        add_to_playlist = Some(pl_name.clone());
                                                    }
                                                }
                                            });

                                        if let Some(target_pl) = add_to_playlist {
                                            let mut added = false;
                                            {
                                                let mut cfg = self.config.write();
                                                let list = cfg.playlists.entry(target_pl.clone()).or_default();
                                                if !list.contains(&item.video_path) {
                                                    list.push(item.video_path.clone());
                                                    let _ = cfg.save();
                                                    added = true;
                                                }
                                            }
                                            if added {
                                                self.set_status(format!("Added to '{}'", target_pl));
                                            }
                                        }
                                    });
                                });
                        });
                    }
                });
                ui.add_space(spacing);
            }
        });
    }

    fn render_list_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, items: &[MediaItem]) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                self.thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // Small Thumbnail (80x50)
                        let img_size = Vec2::new(80.0, 50.0);
                        let (rect, resp) = ui.allocate_exact_size(img_size, egui::Sense::click());
                        let is_hovered = resp.hovered();

                        if is_hovered {
                            self.thumbnails.ensure_hover_previews(ctx, &item.video_path, item.duration_secs);
                        }

                        let hover_elapsed = if is_hovered {
                            if let Some((ref p, t)) = self.hovered_video {
                                if p == &item.video_path {
                                    t.elapsed()
                                } else {
                                    std::time::Duration::ZERO
                                }
                            } else {
                                self.hovered_video = Some((item.video_path.clone(), Instant::now()));
                                std::time::Duration::ZERO
                            }
                        } else {
                            std::time::Duration::ZERO
                        };

                        let tex = if is_hovered && hover_elapsed.as_millis() > 100 {
                            self.thumbnails.get_hover_texture(ctx, &item.video_path, hover_elapsed)
                        } else {
                            self.thumbnails.get_poster_texture(ctx, &item.video_path)
                        };

                        if let Some(texture) = tex {
                            ui.painter().image(
                                texture.id(),
                                rect,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().rect_filled(rect, 2.0, Color32::from_rgb(25, 25, 30));
                        }

                        if resp.clicked() {
                            self.play_media_item(item);
                        }

                        ui.add_space(8.0);

                        // Metadata Column with bounded width to prevent overlapping right action buttons
                        let meta_w = (ui.available_width() - 290.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(meta_w, ui.available_height()),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.add(egui::Label::new(RichText::new(&item.title).size(14.0).strong()).truncate())
                                    .on_hover_text(&item.title);
                                ui.horizontal(|ui| {
                                    if let Some(dur) = item.duration_secs {
                                        ui.label(RichText::new(format_time(dur)).size(11.0).color(Color32::LIGHT_GRAY));
                                    }
                                    let size_mb = item.file_size_bytes as f64 / (1024.0 * 1024.0);
                                    ui.label(RichText::new(format!("{:.1} MB", size_mb)).size(11.0).color(Color32::GRAY));

                                    if item.available_funscripts.len() > 1 {
                                        ui.label(RichText::new(format!("[⚡ {} Scripts]", item.available_funscripts.len())).size(10.0).color(Color32::from_rgb(0, 220, 150)).strong());
                                    } else if item.primary_funscript.is_some() {
                                        ui.label(RichText::new("[Script]").size(10.0).color(Color32::from_rgb(0, 220, 150)).strong());
                                    }
                                    if item.edge_funscript.is_some() {
                                        ui.label(RichText::new("[Edge]").size(10.0).color(Color32::from_rgb(255, 180, 50)).strong());
                                    }
                                    if item.gush_funscript.is_some() {
                                        ui.label(RichText::new("[Gush]").size(10.0).color(Color32::from_rgb(255, 100, 200)).strong());
                                    }
                                    if item.subtitle_path.is_some() {
                                        ui.label(RichText::new("[Subtitles]").size(10.0).color(Color32::LIGHT_GRAY));
                                    }
                                });
                            },
                        );

                        // Right-aligned actions: Play, Favorite, Playlist
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(RichText::new("Play in MPV").color(Color32::WHITE).strong()).clicked() {
                                self.play_media_item(item);
                            }

                            if ui.button(RichText::new("✨ AI").color(Color32::from_rgb(0, 229, 255)))
                                .on_hover_text("Generate beat-synced funscript with AI")
                                .clicked()
                            {
                                self.open_ai_generator_dialog(item.video_path.clone());
                            }

                            let is_fav = self.config.read().favorites.contains(&item.video_path);
                            let fav_text = if is_fav { "★" } else { "☆" };
                            let fav_color = if is_fav { Color32::GOLD } else { Color32::GRAY };
                            if ui.button(RichText::new(fav_text).color(fav_color)).clicked() {
                                let mut cfg = self.config.write();
                                if is_fav {
                                    cfg.favorites.remove(&item.video_path);
                                } else {
                                    cfg.favorites.insert(item.video_path.clone());
                                }
                                let _ = cfg.save();
                            }

                            let mut add_to_playlist = None;
                            egui::ComboBox::from_id_salt(format!("list_pl_{}", i))
                                .selected_text("+ List")
                                .show_ui(ui, |ui| {
                                    let playlists = self.config.read().playlists.clone();
                                    for (pl_name, _) in &playlists {
                                        if ui.selectable_label(false, pl_name).clicked() {
                                            add_to_playlist = Some(pl_name.clone());
                                        }
                                    }
                                });

                            if let Some(target_pl) = add_to_playlist {
                                let mut added = false;
                                {
                                    let mut cfg = self.config.write();
                                    let list = cfg.playlists.entry(target_pl.clone()).or_default();
                                    if !list.contains(&item.video_path) {
                                        list.push(item.video_path.clone());
                                        let _ = cfg.save();
                                        added = true;
                                    }
                                }
                                if added {
                                    self.set_status(format!("Added to '{}'", target_pl));
                                }
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });
    }

    fn render_calibration_tab(
        &mut self,
        ui: &mut egui::Ui,
        metrics: &crate::sync_worker::LivePlaybackMetrics,
        intiface_stat: &crate::intiface::IntifaceState,
    ) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading(RichText::new("Dual-Device Motor Calibration (Edge 2 & Gush 2)").size(18.0));
            ui.label(RichText::new("Assign connected toys, select vibration translation modes, and fine-tune latency offsets in real time.")
                .color(Color32::GRAY));
            ui.add_space(6.0);

            // Hardware Device Mapping Header Bar
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Hardware Toy Assignment:").strong());

                    // Edge 2 Assignment Selector
                    ui.label("Edge 2:");
                    let edge_text = match intiface_stat.edge_device_index {
                        Some(idx) => {
                            let name = intiface_stat.devices.iter().find(|d| d.index == idx)
                                .map(|d| d.name.as_str()).unwrap_or("Unknown");
                            format!("#{} ({})", idx, name)
                        }
                        None => "None Detected".to_string(),
                    };

                    egui::ComboBox::from_id_salt("edge_dev_combo")
                        .selected_text(edge_text)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(intiface_stat.user_assigned_edge.is_none(), "Auto-Detect").clicked() {
                                self.intiface.set_user_assigned_edge(None);
                            }
                            for dev in &intiface_stat.devices {
                                let label = format!("#{} {}", dev.index, dev.name);
                                if ui.selectable_label(intiface_stat.user_assigned_edge == Some(dev.index), label).clicked() {
                                    self.intiface.set_user_assigned_edge(Some(dev.index));
                                }
                            }
                        });

                    ui.separator();

                    // Gush 2 Assignment Selector
                    ui.label("Gush 2:");
                    let gush_text = match intiface_stat.gush_device_index {
                        Some(idx) => {
                            let name = intiface_stat.devices.iter().find(|d| d.index == idx)
                                .map(|d| d.name.as_str()).unwrap_or("Unknown");
                            format!("#{} ({})", idx, name)
                        }
                        None => "None Detected".to_string(),
                    };

                    egui::ComboBox::from_id_salt("gush_dev_combo")
                        .selected_text(gush_text)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(intiface_stat.user_assigned_gush.is_none(), "Auto-Detect").clicked() {
                                self.intiface.set_user_assigned_gush(None);
                            }
                            for dev in &intiface_stat.devices {
                                let label = format!("#{} {}", dev.index, dev.name);
                                if ui.selectable_label(intiface_stat.user_assigned_gush == Some(dev.index), label).clicked() {
                                    self.intiface.set_user_assigned_gush(Some(dev.index));
                                }
                            }
                        });

                    ui.separator();
                    if ui.button("🔄 Rescan Bluetooth Toys").clicked() {
                        self.intiface.start_scanning();
                        self.set_status("Scanning for Bluetooth devices via Intiface...");
                    }
                });

                if intiface_stat.devices.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Note: No devices reported by Intiface Central. Ensure Intiface is running on ws://127.0.0.1:12345 with toys connected, then click Rescan.").color(Color32::from_rgb(255, 180, 50)));
                    });
                }
            });

            ui.add_space(10.0);

            let mut cfg = self.config.read().clone();
            let mut changed = false;

            let render_m1 = |ui: &mut egui::Ui, cfg: &mut AppConfig, worker: &Arc<SyncWorker>| -> bool {
                let mut c = false;
                ui.group(|ui| {
                    ui.heading(RichText::new("Lovense Edge 2").color(Color32::from_rgb(0, 200, 255)));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Motor 1: Head (Prostate Tip)").strong());
                        if cfg.edge_m1.inverted {
                            ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(format!("Live Output: {:.0}%", metrics.edge_m1_power * 100.0));
                    ui.add(egui::ProgressBar::new(metrics.edge_m1_power).animate(true).fill(Color32::from_rgb(0, 200, 255)));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    c |= Self::render_motor_controls(ui, &mut cfg.edge_m1, 0, 0, worker);
                });
                c
            };

            let render_m2 = |ui: &mut egui::Ui, cfg: &mut AppConfig, worker: &Arc<SyncWorker>| -> bool {
                let mut c = false;
                ui.group(|ui| {
                    ui.heading(RichText::new("Lovense Edge 2").color(Color32::from_rgb(0, 200, 255)));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Motor 2: Base (Body / Arm)").strong());
                        if cfg.edge_m2.inverted {
                            ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(format!("Live Output: {:.0}%", metrics.edge_m2_power * 100.0));
                    ui.add(egui::ProgressBar::new(metrics.edge_m2_power).animate(true).fill(Color32::from_rgb(0, 200, 255)));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    c |= Self::render_motor_controls(ui, &mut cfg.edge_m2, 0, 1, worker);
                });
                c
            };

            let render_m3 = |ui: &mut egui::Ui, cfg: &mut AppConfig, worker: &Arc<SyncWorker>| -> bool {
                let mut c = false;
                ui.group(|ui| {
                    ui.heading(RichText::new("Lovense Gush 2").color(Color32::from_rgb(255, 100, 200)));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Motor 1: Stroker Vibration").strong());
                        if cfg.gush_m1.inverted {
                            ui.label(RichText::new("🔄 Inverted").size(11.0).color(Color32::from_rgb(255, 170, 0)));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(format!("Live Output: {:.0}%", metrics.gush_m1_power * 100.0));
                    ui.add(egui::ProgressBar::new(metrics.gush_m1_power).animate(true).fill(Color32::from_rgb(255, 100, 200)));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    c |= Self::render_motor_controls(ui, &mut cfg.gush_m1, 1, 0, worker);
                });
                c
            };

            let avail_w = ui.available_width();
            if avail_w < 780.0 {
                changed |= render_m1(ui, &mut cfg, &self.worker);
                ui.add_space(8.0);
                changed |= render_m2(ui, &mut cfg, &self.worker);
                ui.add_space(8.0);
                changed |= render_m3(ui, &mut cfg, &self.worker);
            } else if avail_w < 1120.0 {
                ui.columns(2, |cols| {
                    changed |= render_m1(&mut cols[0], &mut cfg, &self.worker);
                    changed |= render_m2(&mut cols[1], &mut cfg, &self.worker);
                });
                ui.add_space(8.0);
                changed |= render_m3(ui, &mut cfg, &self.worker);
            } else {
                ui.columns(3, |columns| {
                    changed |= render_m1(&mut columns[0], &mut cfg, &self.worker);
                    changed |= render_m2(&mut columns[1], &mut cfg, &self.worker);
                    changed |= render_m3(&mut columns[2], &mut cfg, &self.worker);
                });
            }

            if changed {
                *self.config.write() = cfg.clone();
                let _ = cfg.save();
            }

            ui.add_space(12.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Calibration Tips:").strong());
                    ui.label("Click 'Test Buzz (0.4s)' under any motor to verify physical toy reaction. Adjust offsets in real time while video is playing to achieve perfect sync.");
                });
            });

            ui.add_space(10.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.heading(RichText::new("✨ AI Funscript Generator Engine").size(15.0).color(Color32::from_rgb(0, 229, 255)));
                ui.label(RichText::new("External audio-funscript-ai tool used to generate 50Hz funscripts from video audio tracks.")
                    .size(11.0).color(Color32::GRAY));
                ui.add_space(6.0);

                let cur_dir = self.config.read().ai_generator_dir.clone();
                let infer_exists = cur_dir.join("infer.py").exists();

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Engine Path:").strong());
                    ui.label(RichText::new(cur_dir.to_string_lossy()).color(if infer_exists { Color32::LIGHT_GRAY } else { Color32::from_rgb(255, 120, 120) }));
                });

                ui.horizontal(|ui| {
                    if infer_exists {
                        ui.label(RichText::new("✅ Engine Ready (infer.py located)").size(11.0).color(Color32::from_rgb(0, 255, 160)));
                    } else {
                        ui.label(RichText::new("⚠️ infer.py not found in this directory!").size(11.0).color(Color32::from_rgb(255, 180, 50)));
                    }

                    if ui.button("📁 Choose Folder...").clicked() {
                        if let Some(folder) = rfd::FileDialog::new().set_directory(&cur_dir).pick_folder() {
                            let mut cfg = self.config.write();
                            cfg.ai_generator_dir = folder;
                            let _ = cfg.save();
                        }
                    }

                    if ui.button("↺ Reset Default").clicked() {
                        let mut cfg = self.config.write();
                        cfg.ai_generator_dir = AppConfig::default().ai_generator_dir;
                        let _ = cfg.save();
                    }
                });
            });

            ui.add_space(10.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.heading(RichText::new("🎨 Video Picture Quality & Color Calibration").size(15.0).color(Color32::from_rgb(0, 229, 255)));
                ui.label(RichText::new("Hardware shader controls for contrast, brightness, shadow gamma curve, and anti-banding (deband) filter.")
                    .size(11.0).color(Color32::GRAY));
                ui.add_space(6.0);

                let mut pic_changed = false;
                let mut bright = self.config.read().video_brightness;
                let mut contrast = self.config.read().video_contrast;
                let mut gamma = self.config.read().video_gamma;
                let mut sat = self.config.read().video_saturation;
                let mut deband = self.config.read().video_deband;

                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        ui.label(RichText::new(format!("Brightness: {:+.0}", bright)).strong());
                        pic_changed |= ui.add(egui::Slider::new(&mut bright, -50.0..=50.0).step_by(1.0).text("Level")).changed();

                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Contrast: {:+.0}", contrast)).strong());
                        pic_changed |= ui.add(egui::Slider::new(&mut contrast, -50.0..=50.0).step_by(1.0).text("Ratio")).changed();
                    });

                    cols[1].vertical(|ui| {
                        ui.label(RichText::new(format!("Gamma (Shadow Curve): {:+.0}", gamma)).strong());
                        pic_changed |= ui.add(egui::Slider::new(&mut gamma, -50.0..=50.0).step_by(1.0).text("Gamma")).changed();

                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Saturation: {:+.0}", sat)).strong());
                        pic_changed |= ui.add(egui::Slider::new(&mut sat, -50.0..=50.0).step_by(1.0).text("Color")).changed();
                    });
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let deband_label = if ui.available_width() < 600.0 { "✨ Deband Filter" } else { "✨ Deband Filter (Removes banding & artifacts)" };
                    pic_changed |= ui.checkbox(&mut deband, deband_label).changed();

                    ui.separator();
                    if ui.button("↺ Reset Picture Defaults").clicked() {
                        bright = 0.0;
                        contrast = 0.0;
                        gamma = 0.0;
                        sat = 0.0;
                        deband = true;
                        pic_changed = true;
                    }
                });

                if pic_changed {
                    {
                        let mut cfg = self.config.write();
                        cfg.video_brightness = bright;
                        cfg.video_contrast = contrast;
                        cfg.video_gamma = gamma;
                        cfg.video_saturation = sat;
                        cfg.video_deband = deband;
                        let _ = cfg.save();
                    }
                    if let Some(player) = &self.embedded_player {
                        player.set_brightness(bright);
                        player.set_contrast(contrast);
                        player.set_gamma(gamma);
                        player.set_saturation(sat);
                        player.set_deband(deband);
                    }
                }
            });
        });
    }

    fn render_motor_controls(
        ui: &mut egui::Ui,
        motor: &mut MotorConfig,
        dev_type: u8,
        actuator_idx: u32,
        worker: &Arc<SyncWorker>,
    ) -> bool {
        let mut changed = false;

        ui.horizontal_wrapped(|ui| {
            changed |= ui.checkbox(&mut motor.enabled, "Enabled").changed();
            changed |= ui.checkbox(&mut motor.mute, "Mute").changed();
            changed |= ui.checkbox(&mut motor.solo, "Solo").changed();
            changed |= ui
                .checkbox(&mut motor.inverted, "Invert")
                .on_hover_text("Invert funscript position (0% ↔ 100%) and stroke direction (Up ↔ Down) for this motor")
                .changed();
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Vibration Mode:").strong());
            if motor.inverted {
                ui.label(RichText::new("(Inverted)").size(11.0).color(Color32::from_rgb(255, 170, 0)));
            }
        });
        egui::ComboBox::from_id_salt(format!("mode_{}_{}", dev_type, actuator_idx))
            .selected_text(motor.mode.display_name())
            .show_ui(ui, |ui| {
                for m in &VibrationMode::ALL {
                    if ui.selectable_value(&mut motor.mode, *m, m.display_name()).clicked() {
                        changed = true;
                    }
                }
            });

        ui.label(RichText::new(motor.mode.description()).size(10.0).color(Color32::GRAY));

        ui.add_space(6.0);
        ui.label(RichText::new(format!("Latency Offset: {} ms", motor.offset_ms)).strong());
        ui.horizontal(|ui| {
            if ui.small_button("-50ms").clicked() { motor.offset_ms -= 50; changed = true; }
            if ui.small_button("-10ms").clicked() { motor.offset_ms -= 10; changed = true; }
            if ui.small_button("+10ms").clicked() { motor.offset_ms += 10; changed = true; }
            if ui.small_button("+50ms").clicked() { motor.offset_ms += 50; changed = true; }
            if ui.small_button("Reset").clicked() { motor.offset_ms = 0; changed = true; }
        });
        changed |= ui.add(egui::Slider::new(&mut motor.offset_ms, -500..=500).text("ms")).changed();

        ui.add_space(6.0);
        ui.label(RichText::new("Intensity Limits:").strong());
        changed |= ui.add(egui::Slider::new(&mut motor.floor, 0.0..=0.40).text("Floor (Min Threshold)")).changed();
        changed |= ui.add(egui::Slider::new(&mut motor.ceiling, 0.40..=1.0).text("Ceiling (Max Cap)")).changed();

        ui.add_space(6.0);
        ui.label(RichText::new("Response Curve (Gamma):").strong());
        changed |= ui.add(egui::Slider::new(&mut motor.gamma, 0.5..=2.5).text("Curve")).changed();

        ui.add_space(6.0);
        ui.label(RichText::new("Smooth Transitions & Easing:").strong());
        changed |= ui.checkbox(&mut motor.smooth_curves, "Smooth Stroke S-Curves (Cosine easing)").changed();
        changed |= ui.add(egui::Slider::new(&mut motor.smoothing_ms, 0..=300).text("Glide / Smoothing (ms)")).changed();
        ui.label(RichText::new("Glides motor intensity smoothly between changes to eliminate jumpy clicks.").size(10.0).color(Color32::GRAY));

        ui.add_space(6.0);
        ui.label(RichText::new("Physical Rotor Inertia & Extrema Sync:").strong());
        changed |= ui.add(egui::Slider::new(&mut motor.pre_spin_ms, 0..=100).text("Pre-Spin / Inertia Lead (ms)")).changed();
        ui.label(RichText::new("Pre-spins motor ahead of high-speed strokes so the mechanical rotor reaches peak RPM on time.").size(10.0).color(Color32::GRAY));
        changed |= ui.checkbox(&mut motor.extrema_sync, "Extrema-Synchronized Pacing (Lock BLE packets to stroke crests)").changed();
        ui.label(RichText::new("Aligns Bluetooth packet transmissions to stroke turnarounds, eliminating off-peak quantization jitter.").size(10.0).color(Color32::GRAY));

        ui.add_space(8.0);
        if ui.button(RichText::new("Test Buzz (0.4s)").strong().color(Color32::from_rgb(0, 200, 255))).clicked() {
            worker.test_pulse_motor(dev_type, actuator_idx);
        }

        changed
    }

    fn render_now_playing_tab(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        metrics: &crate::sync_worker::LivePlaybackMetrics,
        mpv_stat: &crate::mpv_controller::MpvStatus,
    ) {
        if metrics.current_video_path.is_none() && !mpv_stat.is_active {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("No video currently active!\nSelect a video from the 'Media Library' tab to start.").color(Color32::GRAY));
            });
            return;
        }

        let cur_secs = mpv_stat.position_secs.max(0.0);
        let dur_secs = if mpv_stat.duration_secs > 0.0 {
            mpv_stat.duration_secs
        } else {
            (metrics.duration_ms as f64 / 1000.0).max(1.0)
        };
        let progress = (cur_secs / dur_secs).clamp(0.0, 1.0) as f32;

        // If in Fullscreen Mode
        if self.is_fullscreen {
            let screen_rect = ui.available_rect_before_wrap();
            let painter = ui.painter();
            painter.rect_filled(screen_rect, 0.0, Color32::BLACK);

            // Compute video dimensions with aspect ratio preservation
            let aspect = if let Some(player) = &self.embedded_player {
                player.video_aspect_ratio()
            } else {
                16.0 / 9.0
            };

            let mut vid_w = screen_rect.width();
            let mut vid_h = vid_w / aspect;
            if vid_h > screen_rect.height() {
                vid_h = screen_rect.height();
                vid_w = vid_h * aspect;
            }

            let video_rect = egui::Rect::from_center_size(screen_rect.center(), egui::vec2(vid_w, vid_h));

            // Render hardware-accelerated video frame to FBO
            if let Some(gl) = &self.gl {
                if let Some(player) = &mut self.embedded_player {
                    let p_w = (video_rect.width() * ctx.pixels_per_point()).round() as u32;
                    let p_h = (video_rect.height() * ctx.pixels_per_point()).round() as u32;
                    let _ = player.render_frame(gl, p_w, p_h);
                }
            }

            // Draw video texture (using VIDEO_TEXTURE_UV to unmirror on both X and Y axes)
            if let Some(player) = &self.embedded_player {
                if let Some(tex_id) = player.egui_texture_id {
                    painter.image(
                        tex_id,
                        video_rect,
                        VIDEO_TEXTURE_UV,
                        Color32::WHITE,
                    );
                }
            }

            // Fullscreen mouse wheel scroll controls volume
            let scroll_delta_y = ui.input(|i| i.raw_scroll_delta.y);
            if scroll_delta_y.abs() > 0.5 {
                self.adjust_volume(scroll_delta_y.signum() as f64 * 5.0);
            }

            // Render floating Volume HUD overlay if active
            if let Some((hud_time, hud_vol)) = self.last_volume_hud {
                render_volume_hud(&painter, video_rect, hud_time, hud_vol);
            }

            // Fullscreen video click & double-click interaction
            let click_resp = ui.interact(screen_rect, ui.id().with("fs_click"), egui::Sense::click());
            if click_resp.double_clicked() {
                self.toggle_fullscreen(ctx);
            } else if click_resp.clicked() {
                self.toggle_pause();
            }

            // Auto-hiding glassmorphic OSD with smooth fade on mouse idle
            let osd_alpha = self.osd.update(ctx, metrics.is_playing, true, true);
            self.osd.render_drag_drop_overlay(ctx, video_rect);
            self.osd.render_toasts(ctx, video_rect);

            if osd_alpha > 0.0 {
                let osd_w = (screen_rect.width() - 80.0).clamp(400.0, 1100.0);
                let osd_h = 106.0;
                let osd_rect = egui::Rect::from_center_size(
                    egui::pos2(screen_rect.center().x, screen_rect.max.y - osd_h / 2.0 - 24.0),
                    egui::vec2(osd_w, osd_h),
                );

                let bg_a = (215.0 * osd_alpha) as u8;
                let stroke_a = (55.0 * osd_alpha) as u8;
                painter.rect_filled(osd_rect, 12.0, Color32::from_rgba_unmultiplied(12, 15, 24, bg_a));
                painter.rect_stroke(osd_rect, 12.0, Stroke::new(1.0_f32, Color32::from_white_alpha(stroke_a)));

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(osd_rect.shrink(10.0)), |osd_ui| {
                    self.render_heatmap_scrub(osd_ui, metrics, cur_secs, dur_secs, progress);
                    osd_ui.add_space(4.0);
                    self.render_controls_row(osd_ui, mpv_stat, metrics, ctx, true);
                });
            }

            return;
        }

        // Windowed Mode: Title + Embedded video canvas + Funscript Heatmap + Controls + Motor Gauges
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(RichText::new(&metrics.current_title).size(18.0).strong());

                if metrics.available_scripts.len() > 1 {
                    let cur_name = metrics.current_primary_script_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Select Script");

                    let mut switch_to: Option<PathBuf> = None;
                    egui::ComboBox::from_id_salt("player_script_selector")
                        .selected_text(format!("⚡ {}", cur_name))
                        .show_ui(ui, |ui| {
                            for script in &metrics.available_scripts {
                                let s_name = script.file_name().and_then(|s| s.to_str()).unwrap_or("script.funscript");
                                let is_current = metrics.current_primary_script_path.as_ref() == Some(script);
                                let tag = if s_name.ends_with(".ai.funscript") {
                                    "✨ AI Generated"
                                } else if s_name.ends_with(".edge.funscript") {
                                    "⚡ Edge"
                                } else if s_name.ends_with(".gush.funscript") {
                                    "⚡ Gush"
                                } else {
                                    "⚡ Primary"
                                };
                                let display_label = format!("{} ({})", s_name, tag);
                                if ui.selectable_label(is_current, display_label).clicked() {
                                    switch_to = Some(script.clone());
                                }
                            }
                        });

                    if let Some(new_script) = switch_to {
                        if let Some(ref vid_path) = metrics.current_video_path {
                            let _ = self.worker.set_active_primary_script(vid_path, &new_script);
                            {
                                let mut cfg = self.config.write();
                                cfg.selected_scripts.insert(vid_path.clone(), new_script.clone());
                                let _ = cfg.save();
                            }
                            self.set_status(format!("Switched active funscript to {}", new_script.file_name().unwrap_or_default().to_string_lossy()));
                        }
                    }
                } else if metrics.has_primary_script {
                    let script_name = metrics.current_primary_script_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Funscript Active");
                    ui.label(RichText::new(format!("⚡ {}", script_name)).color(Color32::from_rgb(0, 220, 150)).strong());
                }

                if let Some(ref vid_path) = metrics.current_video_path {
                    if ui.button(RichText::new("✨ AI Generate").color(Color32::from_rgb(0, 229, 255)))
                        .on_hover_text("Generate a beat-synced funscript for this video")
                        .clicked()
                    {
                        self.open_ai_generator_dialog(vid_path.clone());
                    }
                }

                ui.menu_button(RichText::new("🎨 Picture").color(Color32::from_rgb(200, 220, 255)), |ui| {
                    ui.set_min_width(220.0);
                    ui.heading(RichText::new("Video Picture Tuning").size(14.0));
                    ui.label(RichText::new("Adjust brightness, contrast, and compression filters in real time.").size(10.0).color(Color32::GRAY));
                    ui.add_space(4.0);

                    let mut pic_changed = false;
                    let mut bright = self.config.read().video_brightness;
                    let mut contrast = self.config.read().video_contrast;
                    let mut gamma = self.config.read().video_gamma;
                    let mut sat = self.config.read().video_saturation;
                    let mut deband = self.config.read().video_deband;

                    ui.label(format!("Brightness: {:+.0}", bright));
                    pic_changed |= ui.add(egui::Slider::new(&mut bright, -50.0..=50.0).step_by(1.0)).changed();

                    ui.label(format!("Contrast: {:+.0}", contrast));
                    pic_changed |= ui.add(egui::Slider::new(&mut contrast, -50.0..=50.0).step_by(1.0)).changed();

                    ui.label(format!("Gamma (Shadow Curve): {:+.0}", gamma));
                    pic_changed |= ui.add(egui::Slider::new(&mut gamma, -50.0..=50.0).step_by(1.0)).changed();

                    ui.label(format!("Saturation: {:+.0}", sat));
                    pic_changed |= ui.add(egui::Slider::new(&mut sat, -50.0..=50.0).step_by(1.0)).changed();

                    ui.add_space(4.0);
                    pic_changed |= ui.checkbox(&mut deband, "✨ Anti-Banding Filter").changed();

                    ui.add_space(4.0);
                    if ui.button("↺ Reset Defaults").clicked() {
                        bright = 0.0;
                        contrast = 0.0;
                        gamma = 0.0;
                        sat = 0.0;
                        deband = true;
                        pic_changed = true;
                    }

                    if pic_changed {
                        {
                            let mut cfg = self.config.write();
                            cfg.video_brightness = bright;
                            cfg.video_contrast = contrast;
                            cfg.video_gamma = gamma;
                            cfg.video_saturation = sat;
                            cfg.video_deband = deband;
                            let _ = cfg.save();
                        }
                        if let Some(player) = &self.embedded_player {
                            player.set_brightness(bright);
                            player.set_contrast(contrast);
                            player.set_gamma(gamma);
                            player.set_saturation(sat);
                            player.set_deband(deband);
                        }
                    }
                });
            });
            ui.add_space(4.0);

            // Video Player Display Canvas (Responsive height)
            let avail_w = ui.available_width();
            let avail_h = ui.available_height();
            let max_video_h = (avail_h * 0.58).clamp(180.0, 720.0);

            let aspect = if let Some(player) = &self.embedded_player {
                player.video_aspect_ratio()
            } else {
                16.0 / 9.0
            };

            let mut vid_w = avail_w;
            let mut vid_h = vid_w / aspect;
            if vid_h > max_video_h {
                vid_h = max_video_h;
                vid_w = vid_h * aspect;
            }

            let (canvas_rect, response) = ui.allocate_exact_size(egui::vec2(avail_w, vid_h), egui::Sense::click());
            let video_rect = egui::Rect::from_center_size(canvas_rect.center(), egui::vec2(vid_w, vid_h));

            if self.use_embedded_player && self.embedded_player.is_some() {
                // Render OpenGL Framebuffer
                if let Some(gl) = &self.gl {
                    if let Some(player) = &mut self.embedded_player {
                        let p_w = (video_rect.width() * ctx.pixels_per_point()).round() as u32;
                        let p_h = (video_rect.height() * ctx.pixels_per_point()).round() as u32;
                        let _ = player.render_frame(gl, p_w, p_h);
                    }
                }

                let painter = ui.painter();
                // Letterbox background
                painter.rect_filled(canvas_rect, 6.0, Color32::from_rgb(10, 10, 14));

                // Paint video texture (using VIDEO_TEXTURE_UV to unmirror on both X and Y axes)
                if let Some(player) = &self.embedded_player {
                    if let Some(tex_id) = player.egui_texture_id {
                        painter.image(
                            tex_id,
                            video_rect,
                            VIDEO_TEXTURE_UV,
                            Color32::WHITE,
                        );
                    }
                }

                // Mouse wheel scroll over video frame controls volume
                if response.hovered() {
                    let scroll_delta_y = ui.input(|i| i.raw_scroll_delta.y);
                    if scroll_delta_y.abs() > 0.5 {
                        self.adjust_volume(scroll_delta_y.signum() as f64 * 5.0);
                    }
                }

                // Render floating Volume HUD overlay if active
                if let Some((hud_time, hud_vol)) = self.last_volume_hud {
                    render_volume_hud(&painter, video_rect, hud_time, hud_vol);
                }

                if response.double_clicked() {
                    self.toggle_fullscreen(ctx);
                } else if response.clicked() {
                    self.toggle_pause();
                }

                // Overlay hint on hover
                if response.hovered() {
                    let hint_rect = egui::Rect::from_min_max(
                        egui::pos2(video_rect.min.x + 8.0, video_rect.min.y + 8.0),
                        egui::pos2(video_rect.min.x + 360.0, video_rect.min.y + 32.0),
                    );
                    painter.rect_filled(hint_rect, 4.0, Color32::from_black_alpha(190));
                    painter.text(
                        egui::pos2(hint_rect.min.x + 8.0, hint_rect.min.y + 5.0),
                        egui::Align2::LEFT_TOP,
                        "Click: Play/Pause | Scroll: Volume | Double-click / F: Fullscreen",
                        egui::FontId::proportional(11.0),
                        Color32::WHITE,
                    );
                }

                let _ = self.osd.update(ctx, metrics.is_playing, false, response.hovered());
                self.osd.render_drag_drop_overlay(ctx, video_rect);
                self.osd.render_toasts(ctx, video_rect);
            } else {
                // External MPV Window Placeholder
                let painter = ui.painter();
                painter.rect_filled(canvas_rect, 6.0, Color32::from_rgb(18, 22, 30));
                painter.rect_stroke(canvas_rect, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(35, 42, 60)));
                painter.text(
                    canvas_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Video is running in external MPV window\n(Click 'Player: In-App' in header to embed inside this window)",
                    egui::FontId::proportional(14.0),
                    Color32::LIGHT_GRAY,
                );
            }

            ui.add_space(6.0);

            // Heatmap Seekbar & Timeline
            self.render_heatmap_scrub(ui, metrics, cur_secs, dur_secs, progress);

            ui.add_space(6.0);

            // Playback Controls Row
            self.render_controls_row(ui, mpv_stat, metrics, ctx, false);

            ui.add_space(10.0);

            // Real-Time Motor Outputs (Responsive 1/2/3 column layout)
            ui.heading(RichText::new("⚡ Real-Time Motor Outputs (50Hz Sync)").size(15.0).strong());
            let card_1 = |ui: &mut egui::Ui| {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("⚡ Edge 2: Tip (Shaft)").strong().color(Color32::from_rgb(0, 229, 255)));
                        ui.label(RichText::new(format!("• {:.0}%", metrics.edge_m1_power * 100.0)).strong().color(Color32::from_rgb(0, 229, 255)));
                    });
                    ui.add_space(2.0);
                    ui.add(egui::ProgressBar::new(metrics.edge_m1_power).animate(true).fill(Color32::from_rgb(0, 229, 255)));
                });
            };

            let card_2 = |ui: &mut egui::Ui| {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("⚡ Edge 2: Base").strong().color(Color32::from_rgb(41, 121, 255)));
                        ui.label(RichText::new(format!("• {:.0}%", metrics.edge_m2_power * 100.0)).strong().color(Color32::from_rgb(41, 121, 255)));
                    });
                    ui.add_space(2.0);
                    ui.add(egui::ProgressBar::new(metrics.edge_m2_power).animate(true).fill(Color32::from_rgb(41, 121, 255)));
                });
            };

            let card_3 = |ui: &mut egui::Ui| {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("🌸 Gush 2: Motor 1").strong().color(Color32::from_rgb(255, 45, 117)));
                        ui.label(RichText::new(format!("• {:.0}%", metrics.gush_m1_power * 100.0)).strong().color(Color32::from_rgb(255, 45, 117)));
                    });
                    ui.add_space(2.0);
                    ui.add(egui::ProgressBar::new(metrics.gush_m1_power).animate(true).fill(Color32::from_rgb(255, 45, 117)));
                });
            };

            let avail_w = ui.available_width();
            if avail_w < 680.0 {
                card_1(ui);
                ui.add_space(4.0);
                card_2(ui);
                ui.add_space(4.0);
                card_3(ui);
            } else if avail_w < 1020.0 {
                ui.columns(2, |cols| {
                    card_1(&mut cols[0]);
                    card_2(&mut cols[1]);
                });
                ui.add_space(4.0);
                card_3(ui);
            } else {
                ui.columns(3, |cols| {
                    card_1(&mut cols[0]);
                    card_2(&mut cols[1]);
                    card_3(&mut cols[2]);
                });
            }
        });
    }

    fn render_heatmap_scrub(
        &mut self,
        ui: &mut egui::Ui,
        metrics: &crate::sync_worker::LivePlaybackMetrics,
        cur_secs: f64,
        dur_secs: f64,
        _progress: f32,
    ) {
        let cache_secs = self.embedded_player.as_ref().and_then(|p| p.get_demuxer_cache_time());
        let timeline = crate::ui::timeline::TimelineWidget::new(cur_secs, dur_secs, metrics)
            .buffer_secs(cache_secs)
            .track_height(34.0);

        let action = timeline.show(ui);
        if action.drag_started {
            self.worker.set_scrubbing(true);
        }
        if let Some(seek_s) = action.seek_to_sec {
            self.seek_absolute(seek_s);
        }
        if let Some(loop_a) = action.set_loop_a {
            self.worker.set_loop_a(loop_a);
            self.set_status(format!("Set Loop Point A at {}", crate::ui::timeline::format_time(loop_a)));
        }
        if let Some(loop_b) = action.set_loop_b {
            self.worker.set_loop_b(loop_b);
            self.set_status(format!("Set Loop Point B at {}", crate::ui::timeline::format_time(loop_b)));
        }
        if action.clear_loop {
            self.worker.clear_loop();
            self.set_status("Cleared A/B Loop");
        }
        if action.drag_stopped {
            self.worker.set_scrubbing(false);
        }

        // Timeline controls row: time indicators and quick A/B loop buttons
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::ui::timeline::format_time(cur_secs)).size(12.0).strong().color(Color32::from_rgb(0, 240, 255)));

            // Quick A/B loop buttons
            ui.add_space(8.0);
            if ui.small_button("[A]").on_hover_text("Set Loop Point A (Hotkey: I)").clicked() {
                self.worker.set_loop_a(cur_secs);
                self.set_status(format!("Set Loop Point A at {}", crate::ui::timeline::format_time(cur_secs)));
            }
            if ui.small_button("[B]").on_hover_text("Set Loop Point B (Hotkey: O)").clicked() {
                self.worker.set_loop_b(cur_secs);
                self.set_status(format!("Set Loop Point B at {}", crate::ui::timeline::format_time(cur_secs)));
            }
            if metrics.a_b_loop.is_some() {
                if ui.small_button("↺ Clear").on_hover_text("Clear A/B Loop (Hotkey: \\)").clicked() {
                    self.worker.clear_loop();
                    self.set_status("Cleared A/B Loop");
                }
            }

            if ui.available_width() > 120.0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let remaining = (dur_secs - cur_secs).max(0.0);
                    ui.label(RichText::new(format!("-{}", crate::ui::timeline::format_time(remaining))).size(12.0).color(Color32::from_rgb(148, 163, 184)));
                    ui.label(RichText::new(format!(" / {}", crate::ui::timeline::format_time(dur_secs))).size(12.0).color(Color32::from_rgb(100, 116, 139)));
                });
            }
        });
    }

    fn render_controls_row(
        &mut self,
        ui: &mut egui::Ui,
        mpv_stat: &crate::mpv_controller::MpvStatus,
        metrics: &crate::sync_worker::LivePlaybackMetrics,
        ctx: &egui::Context,
        is_fullscreen: bool,
    ) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(RichText::new("⏮ Prev [P]").strong()).clicked() {
                self.play_prev();
            }

            if ui.button("⏪ -5s").clicked() {
                self.seek_relative(-5.0);
            }

            let (play_btn_label, play_bg, play_stroke) = if mpv_stat.paused {
                ("▶ Play [Space]", Color32::from_rgb(0, 110, 160), Color32::from_rgb(0, 220, 255))
            } else {
                ("⏸ Pause [Space]", Color32::from_rgb(130, 70, 0), Color32::from_rgb(255, 170, 0))
            };

            let play_btn = egui::Button::new(RichText::new(play_btn_label).color(Color32::WHITE).strong())
                .fill(play_bg)
                .stroke(Stroke::new(1.0_f32, play_stroke));
            if ui.add(play_btn).clicked() {
                self.toggle_pause();
            }

            if ui.button("⏩ +5s").clicked() {
                self.seek_relative(5.0);
            }

            if ui.button(RichText::new("Next ⏭ [N]").strong()).clicked() {
                self.play_next();
            }

            ui.separator();

            // Volume control
            let vol_icon = if self.volume <= 0.0 { "🔇" } else if self.volume < 50.0 { "🔉" } else { "🔊" };
            ui.label(RichText::new(vol_icon).size(14.0));
            let mut vol = self.volume;
            let vol_label = format!("{:.0}%", vol);
            if ui.add(egui::Slider::new(&mut vol, 0.0..=100.0).show_value(false).text(vol_label)).changed() {
                self.set_volume(vol);
            }

            ui.separator();

            let mut is_shuffle = self.config.read().shuffle_mode;
            let shuffle_color = if is_shuffle { Color32::from_rgb(0, 230, 150) } else { Color32::GRAY };
            if ui.selectable_label(is_shuffle, RichText::new("🔀 [S]").color(shuffle_color)).clicked() {
                is_shuffle = !is_shuffle;
                self.config.write().shuffle_mode = is_shuffle;
                let _ = self.config.write().save();
            }

            ui.separator();
            ui.label("⚡ Speed:");
            for &spd in &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
                if ui.selectable_label((mpv_stat.speed - spd).abs() < 0.05, format!("{}x", spd)).clicked() {
                    self.set_speed(spd);
                }
            }

            ui.separator();

            let fs_label = if is_fullscreen { "⛶ Exit (Esc)" } else { "⛶ Fullscreen (F)" };
            if ui.button(RichText::new(fs_label).strong()).clicked() {
                self.toggle_fullscreen(ctx);
            }

            if is_fullscreen {
                // Mini motor status in OSD
                ui.separator();
                ui.label(RichText::new(format!("Edge1: {:.0}%", metrics.edge_m1_power * 100.0)).size(11.0).color(Color32::from_rgb(0, 229, 255)));
                ui.label(RichText::new(format!("Edge2: {:.0}%", metrics.edge_m2_power * 100.0)).size(11.0).color(Color32::from_rgb(41, 121, 255)));
                ui.label(RichText::new(format!("Gush: {:.0}%", metrics.gush_m1_power * 100.0)).size(11.0).color(Color32::from_rgb(255, 45, 117)));
            }

            if metrics.available_scripts.len() > 1 {
                ui.separator();
                let cur_name = metrics.current_primary_script_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("Script");

                let mut switch_to: Option<PathBuf> = None;
                egui::ComboBox::from_id_salt(if is_fullscreen { "osd_script_combo" } else { "ctrl_script_combo" })
                    .selected_text(format!("⚡ {}", cur_name))
                    .show_ui(ui, |ui| {
                        for script in &metrics.available_scripts {
                            let s_name = script.file_name().and_then(|s| s.to_str()).unwrap_or("script.funscript");
                            let is_current = metrics.current_primary_script_path.as_ref() == Some(script);
                            let tag = if s_name.ends_with(".ai.funscript") {
                                "✨ AI"
                            } else if s_name.ends_with(".edge.funscript") {
                                "⚡ Edge"
                            } else if s_name.ends_with(".gush.funscript") {
                                "⚡ Gush"
                            } else {
                                "⚡ Primary"
                            };
                            let display_label = format!("{} ({})", s_name, tag);
                            if ui.selectable_label(is_current, display_label).clicked() {
                                switch_to = Some(script.clone());
                            }
                        }
                    });

                if let Some(new_script) = switch_to {
                    if let Some(ref vid_path) = metrics.current_video_path {
                        let _ = self.worker.set_active_primary_script(vid_path, &new_script);
                        {
                            let mut cfg = self.config.write();
                            cfg.selected_scripts.insert(vid_path.clone(), new_script.clone());
                            let _ = cfg.save();
                        }
                        self.set_status(format!("Switched active funscript to {}", new_script.file_name().unwrap_or_default().to_string_lossy()));
                    }
                }
            }
        });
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
                                ui.label(RichText::new("Output Funscript File:").strong());
                                
                                let prev_variant = self.ai_dialog_variant.clone();
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut self.ai_dialog_variant, "ai".to_string(), "Dedicated AI Script (.ai.funscript)");
                                    ui.radio_value(&mut self.ai_dialog_variant, "primary".to_string(), "Primary Script (.funscript)");
                                });

                                if self.ai_dialog_variant != prev_variant {
                                    self.ai_dialog_params = AiJobParams::new_for_video(&video_path, &self.ai_dialog_variant);
                                    self.ai_dialog_preset.apply_to_params(&mut self.ai_dialog_params);
                                }

                                let out_name = self.ai_dialog_params.output_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                                let file_exists = self.ai_dialog_params.output_path.exists();
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Destination:").size(11.0).color(Color32::GRAY));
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
                                ui.colored_label(Color32::from_rgb(255, 100, 100), format!("⚠️ Engine script not found at {}. Check Calibration tab.", ai_dir.display()));
                            }

                            ui.horizontal(|ui| {
                                let btn_resp = ui.add_enabled(
                                    engine_ok,
                                    egui::Button::new(RichText::new("✨ Start AI Generation").color(Color32::BLACK).strong())
                                        .fill(Color32::from_rgb(0, 229, 255)),
                                );

                                if btn_resp.clicked() {
                                    let library = self.library.clone();
                                    let worker = self.worker.clone();
                                    let config = self.config.clone();
                                    let on_success = move |vid: PathBuf, out: PathBuf| {
                                        library.rescan();
                                        let _ = worker.set_active_primary_script(&vid, &out);
                                        let mut cfg = config.write();
                                        cfg.selected_scripts.insert(vid, out);
                                        let _ = cfg.save();
                                    };

                                    if let Err(e) = self.ai_generator.start_generation(self.ai_dialog_params.clone(), ai_dir, on_success) {
                                        self.set_status(format!("Failed to start AI generation: {}", e));
                                    }
                                }

                                if ui.button("Cancel").clicked() {
                                    close_dialog = true;
                                }
                            });
                        });
                    }
                    AiJobState::Running { started_at, ref status_msg, .. } => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(12.0);
                            ui.add(egui::Spinner::new().size(36.0));
                            ui.add_space(12.0);
                            ui.heading(RichText::new("Analyzing Audio & Generating Beat Funscript...").color(Color32::WHITE));
                            ui.label(RichText::new(status_msg).color(Color32::from_rgb(0, 229, 255)));
                            let elapsed = started_at.elapsed().as_secs_f32();
                            ui.label(RichText::new(format!("Elapsed: {:.1}s", elapsed)).color(Color32::LIGHT_GRAY));
                            ui.add_space(8.0);
                            ui.label(RichText::new("Extracting 50Hz audio envelope & onset cadence in background...").size(11.0).color(Color32::GRAY));
                            ui.add_space(12.0);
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

fn render_volume_hud(painter: &egui::Painter, video_rect: egui::Rect, hud_time: Instant, hud_vol: f64) {
    let elapsed = hud_time.elapsed().as_secs_f32();
    if elapsed < 1.5 {
        let alpha = ((1.5 - elapsed) / 0.3).clamp(0.0, 1.0);
        let hud_w = 170.0;
        let hud_h = 40.0;
        let hud_rect = egui::Rect::from_center_size(
            egui::pos2(video_rect.center().x, video_rect.min.y + 40.0),
            egui::vec2(hud_w, hud_h),
        );
        let bg_col = Color32::from_black_alpha((220.0 * alpha) as u8);
        painter.rect_filled(hud_rect, 8.0, bg_col);
        painter.rect_stroke(hud_rect, 8.0, Stroke::new(1.0_f32, Color32::from_white_alpha((70.0 * alpha) as u8)));

        let text_col = Color32::from_white_alpha((255.0 * alpha) as u8);
        let vol_icon = if hud_vol <= 0.0 { "🔇" } else if hud_vol < 50.0 { "🔉" } else { "🔊" };
        painter.text(
            egui::pos2(hud_rect.min.x + 14.0, hud_rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{} {:.0}%", vol_icon, hud_vol),
            egui::FontId::proportional(14.0),
            text_col,
        );

        let bar_bg = egui::Rect::from_min_max(
            egui::pos2(hud_rect.min.x + 85.0, hud_rect.center().y - 4.0),
            egui::pos2(hud_rect.max.x - 14.0, hud_rect.center().y + 4.0),
        );
        painter.rect_filled(bar_bg, 3.0, Color32::from_black_alpha((160.0 * alpha) as u8));
        let fill_w = bar_bg.width() * (hud_vol as f32 / 100.0).clamp(0.0, 1.0);
        let bar_fill = egui::Rect::from_min_max(bar_bg.min, egui::pos2(bar_bg.min.x + fill_w, bar_bg.max.y));
        painter.rect_filled(bar_fill, 3.0, Color32::from_rgba_unmultiplied(0, 220, 255, (255.0 * alpha) as u8));
    }
}

fn format_time(seconds: f64) -> String {
    let s = seconds.floor() as i64;
    let m = s / 60;
    let sec = s % 60;
    format!("{:02}:{:02}", m, sec)
}
