use crate::config::{AppConfig, SortOption, ViewMode};
use crate::library::{
    get_mounted_drives, get_system_places, FolderItem, LibraryManager, LibraryState, MediaItem,
};
use crate::mpv_controller::MpvStatus;
use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use crate::ui::theme::{
    badge_pill, pill_button, segmented_button, COLOR_AMBER, COLOR_CARD, COLOR_CARD_HOVER_BORDER,
    COLOR_CYAN, COLOR_EMERALD, COLOR_PANEL, COLOR_ROSE, COLOR_SURFACE_HOVER, COLOR_TEXT_MUTED,
};
use crate::ui::timeline::format_time;
use egui::{
    Align, Align2, Color32, Context, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    Rounding, Sense, Stroke, Ui, Vec2,
};
use parking_lot::RwLock;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum LibraryEvent {
    PlayItem(MediaItem),
    PlayRandom,
    OpenAiDialog(PathBuf),
    ToggleFavorite(PathBuf),
    AddToPlaylist { video: PathBuf, playlist: String },
    RemoveFromPlaylist { video: PathBuf, playlist: String },
    CreatePlaylist(String),
    DeletePlaylist(String),
    SelectPlaylist(Option<String>),
    CreateCollection(String),
    DeleteCollection(String),
    SelectCollection(Option<String>),
    AddFoldersToCollection { collection: String, folders: Vec<PathBuf> },
    RemoveFolderFromCollection { collection: String, folder: PathBuf },
    SetCollectionIncludeSubfolders { collection: String, include_subfolders: bool },
    RevealInFileManager(PathBuf),
    SetFilterOnlyFavorites(bool),
    SetFilterOnlyScripts(bool),
    SetSort(SortOption),
    SetViewMode(ViewMode),
    TogglePause,
    SeekAbsolute(f64),
    ReturnToPlayer,
    NavigateTo(PathBuf),
    NavigateUp,
    NavigateBack,
    NavigateForward,
    RefreshCurrentDir,
    PinFolder(PathBuf),
    UnpinFolder(PathBuf),
    SetShowHidden(bool),
    OpenSettings,
    GenerateMissingAiScripts(Vec<PathBuf>),
}

pub struct LibraryViewState {
    pub sidebar_expanded: bool,
    pub new_playlist_name: String,
    pub show_new_playlist_input: bool,
    pub new_collection_name: String,
    pub show_new_collection_input: bool,
    pub hovered_video: Option<(PathBuf, Instant)>,
    pub editing_path: bool,
    pub focus_path_input: bool,
    pub path_edit_buf: String,
    pub cached_filter_key: Option<u64>,
    pub cached_filtered_items: Vec<MediaItem>,
}

impl Default for LibraryViewState {
    fn default() -> Self {
        Self {
            sidebar_expanded: true,
            new_playlist_name: String::new(),
            show_new_playlist_input: false,
            new_collection_name: String::new(),
            show_new_collection_input: false,
            hovered_video: None,
            editing_path: false,
            focus_path_input: false,
            path_edit_buf: String::new(),
            cached_filter_key: None,
            cached_filtered_items: Vec::new(),
        }
    }
}

pub struct LibraryView;

impl LibraryView {
    pub fn render(
        ctx: &Context,
        ui: &mut Ui,
        state: &mut LibraryViewState,
        library: &Arc<LibraryManager>,
        config: &Arc<RwLock<AppConfig>>,
        thumbnails: &Arc<ThumbnailManager>,
        metrics: &LivePlaybackMetrics,
        mpv_stat: &MpvStatus,
        search_query: &mut String,
        filter_only_scripts: &mut bool,
        filter_only_favorites: &mut bool,
        selected_playlist: &mut Option<String>,
        selected_collection: &mut Option<String>,
    ) -> Vec<LibraryEvent> {
        let mut events = Vec::new();
        let lib_state = library.get_state();
        let cfg = config.read().clone();

        let has_active_media = metrics.current_video_path.is_some() || mpv_stat.is_active;

        // 1. Luxury Floating Mini-Player Dock (carves bottom of ui if media is active)
        if has_active_media {
            egui::TopBottomPanel::bottom("library_mini_player_panel")
                .frame(
                    Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(10, 14, 24, 248))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 38, 58)))
                        .inner_margin(Margin::symmetric(16.0, 9.0)),
                )
                .show_inside(ui, |ui| {
                    render_mini_player_dock(ui, metrics, mpv_stat, &mut events);
                });
        }

        // 2. Navigation Sidebar & Management Rail
        if state.sidebar_expanded {
            egui::SidePanel::left("library_sidebar_panel")
                .resizable(true)
                .min_width(210.0)
                .max_width(360.0)
                .default_width(250.0)
                .frame(
                    Frame::none()
                        .fill(COLOR_PANEL)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 36, 54)))
                        .inner_margin(Margin::symmetric(14.0, 12.0)),
                )
                .show_inside(ui, |ui| {
                    render_expanded_sidebar(
                        ui,
                        state,
                        &lib_state,
                        &cfg,
                        filter_only_scripts,
                        filter_only_favorites,
                        selected_playlist,
                        selected_collection,
                        &mut events,
                    );
                });
        } else {
            egui::SidePanel::left("library_sidebar_collapsed")
                .resizable(false)
                .exact_width(46.0)
                .frame(
                    Frame::none()
                        .fill(COLOR_PANEL)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 36, 54)))
                        .inner_margin(Margin::symmetric(6.0, 10.0)),
                )
                .show_inside(ui, |ui| {
                    render_collapsed_rail(
                        ui,
                        state,
                        filter_only_scripts,
                        filter_only_favorites,
                        selected_playlist,
                        selected_collection,
                        &mut events,
                    );
                });
        }

        // 3. Central Media Browser (takes all remaining space)
        Frame::none()
            .inner_margin(Margin {
                left: 14.0,
                right: 14.0,
                top: 10.0,
                bottom: 8.0,
            })
            .show(ui, |ui| {
                if ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::L))
                    && !*filter_only_favorites
                    && selected_playlist.is_none()
                    && selected_collection.is_none()
                {
                    state.path_edit_buf = lib_state.current_dir.to_string_lossy().to_string();
                    state.editing_path = true;
                    state.focus_path_input = true;
                }

                let active_folders = get_filtered_folders(
                    &lib_state,
                    search_query,
                    *filter_only_favorites,
                    selected_playlist,
                    selected_collection,
                );
                let active_items = get_filtered_items_cached(
                    library,
                    state,
                    &lib_state,
                    &cfg,
                    search_query,
                    *filter_only_scripts,
                    *filter_only_favorites,
                    selected_playlist,
                    selected_collection,
                );

                // Hero Title & Header Toolbar
                render_header_toolbar(
                    ui,
                    state,
                    library,
                    &lib_state,
                    &active_folders,
                    &active_items,
                    &cfg,
                    search_query,
                    filter_only_scripts,
                    filter_only_favorites,
                    selected_playlist,
                    selected_collection,
                    &mut events,
                );

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                if let Some(ref col_name) = *selected_collection {
                    if let Some(col) = cfg.get_monitored_collection(col_name) {
                        render_monitored_collection_bar(
                            ui,
                            col,
                            &lib_state.current_dir,
                            &mut events,
                        );
                        ui.add_space(8.0);
                    }
                }

                let browsing_regular_dir = !*filter_only_favorites
                    && selected_playlist.is_none()
                    && selected_collection.is_none();

                if browsing_regular_dir && lib_state.error_message.is_some() {
                    if let Some(ref err) = lib_state.error_message {
                        render_error_state(ui, err, &mut events);
                    }
                } else if active_folders.is_empty() && active_items.is_empty() {
                    render_empty_state(
                        ui,
                        &lib_state,
                        &cfg,
                        search_query,
                        filter_only_scripts,
                        filter_only_favorites,
                        selected_playlist,
                        selected_collection,
                        &mut events,
                    );
                } else {
                    match cfg.view_mode {
                        ViewMode::Grid => {
                            render_grid(
                                ctx,
                                ui,
                                state,
                                &active_folders,
                                &active_items,
                                &cfg,
                                thumbnails,
                                selected_playlist.as_deref(),
                                &mut events,
                            );
                        }
                        ViewMode::List => {
                            render_list(
                                ctx,
                                ui,
                                state,
                                &active_folders,
                                &active_items,
                                &cfg,
                                thumbnails,
                                selected_playlist.as_deref(),
                                &mut events,
                            );
                        }
                    }
                }
            });

        events
    }
}

// ---------------------------------------------------------------------------
// 1. Mini-Player Dock
// ---------------------------------------------------------------------------

fn render_mini_player_dock(
    ui: &mut Ui,
    metrics: &LivePlaybackMetrics,
    mpv_stat: &MpvStatus,
    events: &mut Vec<LibraryEvent>,
) {
    ui.horizontal_centered(|ui| {
        // Play / Pause glowing button
        let play_icon = if mpv_stat.paused { "▶" } else { "⏸" };
        let play_btn = egui::Button::new(
            RichText::new(play_icon).color(Color32::WHITE).size(13.0).strong(),
        )
        .fill(Color32::from_rgb(2, 132, 199))
        .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
        .rounding(Rounding::same(7.0));

        if ui.add_sized([28.0, 26.0], play_btn).clicked() {
            events.push(LibraryEvent::TogglePause);
        }

        ui.add_space(8.0);

        // Title and Timecode
        let cur_secs = mpv_stat.position_secs.max(0.0);
        let dur_secs = if mpv_stat.duration_secs > 0.0 {
            mpv_stat.duration_secs
        } else {
            (metrics.duration_ms as f64 / 1000.0).max(1.0)
        };
        let time_str = format!("{} / {}", format_time(cur_secs), format_time(dur_secs));

        let title_w = (ui.available_width() * 0.22).clamp(80.0, 220.0);
        ui.allocate_ui_with_layout(
            Vec2::new(title_w, ui.available_height()),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&metrics.current_title)
                            .strong()
                            .size(12.5)
                            .color(Color32::WHITE),
                    )
                    .truncate(),
                );
            },
        );

        ui.add_space(4.0);
        ui.label(RichText::new(time_str).size(11.5).color(COLOR_TEXT_MUTED));

        ui.add_space(10.0);

        // Micro Scrub Bar - dynamically expands to fill remaining central space
        let progress = (cur_secs / dur_secs).clamp(0.0, 1.0) as f32;
        let scrub_width = (ui.available_width() - 320.0).clamp(160.0, 480.0);
        let (bar_rect, bar_resp) =
            ui.allocate_exact_size(Vec2::new(scrub_width, 16.0), Sense::click_and_drag());

        let bg_bar_col = Color32::from_rgb(28, 38, 56);
        let track_y = bar_rect.center().y;
        let track_rect = Rect::from_min_max(
            Pos2::new(bar_rect.min.x, track_y - 3.0),
            Pos2::new(bar_rect.max.x, track_y + 3.0),
        );
        ui.painter().rect_filled(track_rect, 3.0, bg_bar_col);
        let fill_w = track_rect.width() * progress;
        ui.painter().rect_filled(
            Rect::from_min_max(track_rect.min, Pos2::new(track_rect.min.x + fill_w, track_rect.max.y)),
            3.0,
            COLOR_CYAN,
        );

        let handle_pos = Pos2::new(track_rect.min.x + fill_w, track_y);
        let handle_r = if bar_resp.hovered() || bar_resp.dragged() { 5.5 } else { 4.0 };
        ui.painter().circle_filled(handle_pos, handle_r, Color32::WHITE);

        if bar_resp.clicked() || bar_resp.dragged() {
            if let Some(pos) = bar_resp.interact_pointer_pos() {
                let pct = ((pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0);
                events.push(LibraryEvent::SeekAbsolute(pct as f64 * dur_secs));
            }
        }

        // Right side: Telemetry & Return to Cinema Player
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let open_btn = egui::Button::new(
                RichText::new("🎬 Cinema Player ↗")
                    .color(Color32::WHITE)
                    .strong()
                    .size(11.5),
            )
            .fill(Color32::from_rgb(3, 105, 161))
            .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
            .rounding(Rounding::same(7.0));

            if ui.add(open_btn).on_hover_text("Return to Cinema Player View").clicked() {
                events.push(LibraryEvent::ReturnToPlayer);
            }

            ui.add_space(8.0);

            // Hardware Telemetry Badges with descriptive tooltips
            let e1_pct = (metrics.edge_m1_power * 100.0).round() as u8;
            let e2_pct = (metrics.edge_m2_power * 100.0).round() as u8;
            let g1_pct = (metrics.gush_m1_power * 100.0).round() as u8;

            badge_pill(
                ui,
                &format!("G:{}%", g1_pct),
                Color32::from_rgba_unmultiplied(244, 63, 94, 35),
                COLOR_ROSE,
            )
            .on_hover_text("Gush / Valve Actuator Power");

            badge_pill(
                ui,
                &format!("E2:{}%", e2_pct),
                Color32::from_rgba_unmultiplied(245, 158, 11, 35),
                COLOR_AMBER,
            )
            .on_hover_text("Edge Motor 2 (Secondary) Power");

            badge_pill(
                ui,
                &format!("E1:{}%", e1_pct),
                Color32::from_rgba_unmultiplied(0, 240, 255, 35),
                COLOR_CYAN,
            )
            .on_hover_text("Edge Motor 1 (Primary) Power");
        });
    });
}

// ---------------------------------------------------------------------------
// 2. Sidebar & Collapsed Rail
// ---------------------------------------------------------------------------

fn render_expanded_sidebar(
    ui: &mut Ui,
    state: &mut LibraryViewState,
    lib_state: &LibraryState,
    cfg: &AppConfig,
    _filter_only_scripts: &mut bool,
    filter_only_favorites: &mut bool,
    selected_playlist: &mut Option<String>,
    selected_collection: &mut Option<String>,
    events: &mut Vec<LibraryEvent>,
) {
    // Header & Brand
    ui.horizontal(|ui| {
        ui.heading(RichText::new("📂 File Explorer").size(16.0).strong().color(Color32::WHITE));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(RichText::new("◀").size(12.0)).on_hover_text("Collapse sidebar").clicked() {
                state.sidebar_expanded = false;
            }
        });
    });

    let sidebar_sub = if *filter_only_favorites {
        format!("Favorites • {} videos", cfg.favorites.len())
    } else if let Some(ref pl) = selected_playlist {
        let cnt = cfg.playlists.get(pl).map(|v| v.len()).unwrap_or(0);
        format!("Playlist '{}' • {} videos", pl, cnt)
    } else if let Some(ref col) = selected_collection {
        format!("Monitored '{}' • {} videos", col, lib_state.collection_items.len())
    } else {
        let current_folder_name = lib_state
            .current_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("/");
        format!(
            "In '{}' • {} items",
            current_folder_name,
            lib_state.items.len() + lib_state.folders.len()
        )
    };
    ui.label(
        RichText::new(sidebar_sub)
            .size(11.0)
            .color(COLOR_TEXT_MUTED),
    );

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .id_salt("sidebar_master_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            // Section 1: Places
            ui.label(RichText::new("QUICK ACCESS").size(10.5).color(COLOR_TEXT_MUTED).strong());
            ui.add_space(4.0);

            let system_places = get_system_places();
            for place in system_places {
                let is_sel = !*filter_only_favorites
                    && selected_playlist.is_none()
                    && selected_collection.is_none()
                    && lib_state.current_dir == place.path;
                let label_text = format!("{} {}", place.icon, place.name);
                if ui
                    .selectable_label(is_sel, RichText::new(label_text).strong().size(12.0))
                    .clicked()
                {
                    *selected_playlist = None;
                    *selected_collection = None;
                    *filter_only_favorites = false;
                    events.push(LibraryEvent::NavigateTo(place.path.clone()));
                    events.push(LibraryEvent::SelectPlaylist(None));
                    events.push(LibraryEvent::SelectCollection(None));
                    events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                }
            }

            // Section 2: Drives & Mounts (if any detected)
            let drives = get_mounted_drives();
            if !drives.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(RichText::new("DRIVES & MEDIA").size(10.5).color(COLOR_TEXT_MUTED).strong());
                ui.add_space(4.0);
                for drive in drives {
                    let is_sel = !*filter_only_favorites
                        && selected_playlist.is_none()
                        && selected_collection.is_none()
                        && lib_state.current_dir == drive.path;
                    let label_text = format!("{} {}", drive.icon, drive.name);
                    if ui
                        .selectable_label(is_sel, RichText::new(label_text).strong().size(12.0))
                        .clicked()
                    {
                        *selected_playlist = None;
                        *selected_collection = None;
                        *filter_only_favorites = false;
                        events.push(LibraryEvent::NavigateTo(drive.path.clone()));
                        events.push(LibraryEvent::SelectPlaylist(None));
                        events.push(LibraryEvent::SelectCollection(None));
                        events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                    }
                }
            }

            // Section 3: Pinned Folders
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("PINNED FOLDERS").size(10.5).color(COLOR_TEXT_MUTED).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("➕ Pin Here")
                        .on_hover_text("Pin current folder to quick bookmarks")
                        .clicked()
                    {
                        events.push(LibraryEvent::PinFolder(lib_state.current_dir.clone()));
                    }
                });
            });
            ui.add_space(4.0);

            if cfg.pinned_folders.is_empty() {
                ui.label(
                    RichText::new("No pinned folders")
                        .size(11.0)
                        .color(Color32::from_rgb(100, 115, 135)),
                );
            } else {
                for folder in &cfg.pinned_folders {
                    let name = folder
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_else(|| folder.to_str().unwrap_or("Folder"));
                    let is_sel = !*filter_only_favorites
                        && selected_playlist.is_none()
                        && selected_collection.is_none()
                        && lib_state.current_dir == *folder;

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let btn_label = format!("📌 {}", name);
                        let label_w = (ui.available_width() - 24.0).max(60.0);
                        let sel_btn = ui.add_sized(
                            [label_w, 22.0],
                            egui::SelectableLabel::new(is_sel, RichText::new(btn_label).size(12.0)),
                        );
                        if sel_btn.on_hover_text(folder.to_string_lossy()).clicked() {
                            *selected_playlist = None;
                            *selected_collection = None;
                            *filter_only_favorites = false;
                            events.push(LibraryEvent::NavigateTo(folder.clone()));
                            events.push(LibraryEvent::SelectPlaylist(None));
                            events.push(LibraryEvent::SelectCollection(None));
                            events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                        }

                        let unpin_btn = egui::Button::new(
                            RichText::new("×")
                                .size(13.0)
                                .color(COLOR_TEXT_MUTED),
                        )
                        .frame(false);

                        if ui.add(unpin_btn).on_hover_text("Unpin folder").clicked() {
                            events.push(LibraryEvent::UnpinFolder(folder.clone()));
                        }
                    });
                }
            }

            // Section 4: Collections & Playlists
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(RichText::new("COLLECTIONS").size(10.5).color(COLOR_TEXT_MUTED).strong());
            ui.add_space(4.0);

            // Favorites item (only render badge if fav_count > 0)
            let fav_count = cfg.favorites.len();
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        *filter_only_favorites,
                        RichText::new("⭐ Favorites").strong().size(12.5),
                    )
                    .clicked()
                {
                    *filter_only_favorites = true;
                    *selected_playlist = None;
                    *selected_collection = None;
                    events.push(LibraryEvent::SetFilterOnlyFavorites(true));
                    events.push(LibraryEvent::SelectPlaylist(None));
                    events.push(LibraryEvent::SelectCollection(None));
                }
                if fav_count > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        badge_pill(
                            ui,
                            &fav_count.to_string(),
                            Color32::from_rgba_unmultiplied(245, 158, 11, 40),
                            COLOR_AMBER,
                        );
                    });
                }
            });

            // Monitored Folder Collections Section
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("MONITORED COLLECTIONS").size(10.0).color(COLOR_TEXT_MUTED).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let toggle_label = if state.show_new_collection_input { "×" } else { "➕ New" };
                    if ui
                        .small_button(RichText::new(toggle_label).size(11.0))
                        .on_hover_text("Create a collection that monitors one or more folders")
                        .clicked()
                    {
                        state.show_new_collection_input = !state.show_new_collection_input;
                    }
                });
            });
            ui.add_space(4.0);

            if state.show_new_collection_input {
                ui.horizontal(|ui| {
                    let edit_resp = ui.add(
                        egui::TextEdit::singleline(&mut state.new_collection_name)
                            .hint_text("Collection name...")
                            .desired_width(140.0),
                    );

                    let commit_col =
                        edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.small_button("✔").clicked() || commit_col)
                        && !state.new_collection_name.trim().is_empty()
                    {
                        let name = state.new_collection_name.trim().to_string();
                        *selected_collection = Some(name.clone());
                        *selected_playlist = None;
                        *filter_only_favorites = false;
                        events.push(LibraryEvent::CreateCollection(name));
                        state.new_collection_name.clear();
                        state.show_new_collection_input = false;
                    }
                });
                ui.add_space(4.0);
            }

            if cfg.monitored_collections.is_empty() {
                ui.label(
                    RichText::new("No monitored collections yet")
                        .size(11.0)
                        .color(Color32::from_rgb(100, 115, 135)),
                );
            } else {
                for col in &cfg.monitored_collections {
                    let folder_count = col.folders.len();
                    let is_sel = selected_collection.as_deref() == Some(col.name.as_str())
                        && !*filter_only_favorites
                        && selected_playlist.is_none();

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let btn_label = format!("📂 {}", col.name);
                        let label_w = (ui.available_width() - 50.0).max(60.0);
                        let sel_btn = ui.add_sized(
                            [label_w, 22.0],
                            egui::SelectableLabel::new(is_sel, RichText::new(btn_label).size(12.0)),
                        );
                        let hover_txt = format!(
                            "{} monitored {} • Subfolders: {} • Click to open & refresh",
                            folder_count,
                            if folder_count == 1 { "folder" } else { "folders" },
                            if col.include_subfolders { "On" } else { "Off" }
                        );
                        if sel_btn.on_hover_text(hover_txt).clicked() {
                            *selected_collection = Some(col.name.clone());
                            *selected_playlist = None;
                            *filter_only_favorites = false;
                            events.push(LibraryEvent::SelectCollection(Some(col.name.clone())));
                            events.push(LibraryEvent::SelectPlaylist(None));
                            events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let del_btn = egui::Button::new(
                                RichText::new("×")
                                    .size(13.0)
                                    .color(COLOR_TEXT_MUTED),
                            )
                            .frame(false);
                            if ui
                                .add(del_btn)
                                .on_hover_text("Delete monitored collection")
                                .clicked()
                            {
                                events.push(LibraryEvent::DeleteCollection(col.name.clone()));
                            }
                            badge_pill(
                                ui,
                                &folder_count.to_string(),
                                Color32::from_rgba_unmultiplied(16, 185, 129, 30),
                                COLOR_EMERALD,
                            );
                        });
                    });
                }
            }

            // Playlists Section
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("PLAYLISTS").size(10.0).color(COLOR_TEXT_MUTED).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let toggle_label = if state.show_new_playlist_input { "×" } else { "➕ New" };
                    if ui.small_button(RichText::new(toggle_label).size(11.0)).clicked() {
                        state.show_new_playlist_input = !state.show_new_playlist_input;
                    }
                });
            });
            ui.add_space(4.0);

            if state.show_new_playlist_input {
                ui.horizontal(|ui| {
                    let edit_resp = ui.add(
                        egui::TextEdit::singleline(&mut state.new_playlist_name)
                            .hint_text("Playlist name...")
                            .desired_width(140.0),
                    );

                    let commit_playlist =
                        edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.small_button("✔").clicked() || commit_playlist)
                        && !state.new_playlist_name.trim().is_empty()
                    {
                        let name = state.new_playlist_name.trim().to_string();
                        events.push(LibraryEvent::CreatePlaylist(name));
                        state.new_playlist_name.clear();
                        state.show_new_playlist_input = false;
                    }
                });
                ui.add_space(4.0);
            }

            let mut playlist_names: Vec<String> = cfg.playlists.keys().cloned().collect();
            playlist_names.sort();

            if playlist_names.is_empty() {
                ui.label(
                    RichText::new("No playlists yet")
                        .size(11.0)
                        .color(Color32::from_rgb(100, 115, 135)),
                );
            } else {
                for name in &playlist_names {
                    let count = cfg.playlists.get(name).map(|v| v.len()).unwrap_or(0);
                    let is_sel = selected_playlist.as_deref() == Some(name)
                        && !*filter_only_favorites
                        && selected_collection.is_none();

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let btn_label = format!("🎵 {}", name);
                        let label_w = (ui.available_width() - 50.0).max(60.0);
                        let sel_btn = ui.add_sized(
                            [label_w, 22.0],
                            egui::SelectableLabel::new(is_sel, RichText::new(btn_label).size(12.0)),
                        );
                        if sel_btn.clicked() {
                            *selected_playlist = Some(name.clone());
                            *selected_collection = None;
                            *filter_only_favorites = false;
                            events.push(LibraryEvent::SelectPlaylist(Some(name.clone())));
                            events.push(LibraryEvent::SelectCollection(None));
                            events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let del_btn = egui::Button::new(
                                RichText::new("×")
                                    .size(13.0)
                                    .color(COLOR_TEXT_MUTED),
                            )
                            .frame(false);
                            if ui
                                .add(del_btn)
                                .on_hover_text("Delete playlist")
                                .clicked()
                            {
                                events.push(LibraryEvent::DeletePlaylist(name.clone()));
                            }
                            badge_pill(
                                ui,
                                &count.to_string(),
                                Color32::from_rgb(26, 36, 54),
                                Color32::from_rgb(180, 195, 215),
                            );
                        });
                    });
                }
            }

            // Recent Videos (if any) - full width with clean ellipsis truncation
            if !cfg.recent_files.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(RichText::new("RECENT VIDEOS").size(10.0).color(COLOR_TEXT_MUTED).strong());
                ui.add_space(4.0);

                let recent_btn_w = ui.available_width();
                for recent in cfg.recent_files.iter().take(8) {
                    let stem = recent
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Video");

                    let recent_btn = egui::Button::new(
                        RichText::new(format!("▶ {}", stem))
                            .size(11.0)
                            .color(Color32::from_rgb(180, 200, 225)),
                    )
                    .truncate()
                    .fill(Color32::from_rgb(20, 26, 40))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(32, 44, 68)))
                    .rounding(Rounding::same(5.0));

                    if ui
                        .add_sized([recent_btn_w, 24.0], recent_btn)
                        .on_hover_text(recent.to_string_lossy())
                        .clicked()
                    {
                        if let Some(item) = MediaItem::from_video_path_nonblocking(
                            recent,
                            Some(&cfg.ai_scripts_dir),
                            None,
                        ) {
                            events.push(LibraryEvent::PlayItem(item));
                        }
                    }
                    ui.add_space(2.0);
                }
            }
        });
}

fn render_collapsed_rail(
    ui: &mut Ui,
    state: &mut LibraryViewState,
    filter_only_scripts: &mut bool,
    filter_only_favorites: &mut bool,
    selected_playlist: &mut Option<String>,
    selected_collection: &mut Option<String>,
    events: &mut Vec<LibraryEvent>,
) {
    ui.vertical_centered(|ui| {
        if ui.button(RichText::new("▶").size(14.0)).on_hover_text("Expand sidebar").clicked() {
            state.sidebar_expanded = true;
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(10.0);

        if let Some(user_dirs) = directories::UserDirs::new() {
            if ui.button(RichText::new("🏠").size(16.0)).on_hover_text("Home folder").clicked() {
                *selected_playlist = None;
                *selected_collection = None;
                *filter_only_favorites = false;
                events.push(LibraryEvent::NavigateTo(user_dirs.home_dir().to_path_buf()));
            }

            ui.add_space(6.0);

            if let Some(vids) = user_dirs.video_dir() {
                if ui.button(RichText::new("🎬").size(16.0)).on_hover_text("Videos folder").clicked() {
                    *selected_playlist = None;
                    *selected_collection = None;
                    *filter_only_favorites = false;
                    events.push(LibraryEvent::NavigateTo(vids.to_path_buf()));
                }
                ui.add_space(6.0);
            }
        }

        if ui.button(RichText::new("💾").size(16.0)).on_hover_text("Root filesystem (/)").clicked() {
            *selected_playlist = None;
            *selected_collection = None;
            *filter_only_favorites = false;
            events.push(LibraryEvent::NavigateTo(PathBuf::from("/")));
        }

        ui.add_space(6.0);

        if ui.button(RichText::new("⭐").size(16.0)).on_hover_text("Favorites").clicked() {
            *filter_only_favorites = true;
            *selected_playlist = None;
            *selected_collection = None;
            events.push(LibraryEvent::SetFilterOnlyFavorites(true));
            events.push(LibraryEvent::SelectPlaylist(None));
            events.push(LibraryEvent::SelectCollection(None));
        }

        ui.add_space(6.0);

        if ui.button(RichText::new("⚡").size(16.0)).on_hover_text("Funscripts Only").clicked() {
            *filter_only_scripts = !*filter_only_scripts;
            events.push(LibraryEvent::SetFilterOnlyScripts(*filter_only_scripts));
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(10.0);

        if ui.button(RichText::new("📂").size(14.0)).on_hover_text("Jump to folder...").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                *selected_playlist = None;
                *selected_collection = None;
                *filter_only_favorites = false;
                events.push(LibraryEvent::NavigateTo(folder));
            }
        }

        ui.add_space(6.0);

        if ui.button(RichText::new("⚙").size(14.0)).on_hover_text("Application Settings").clicked() {
            events.push(LibraryEvent::OpenSettings);
        }
    });
}

// ---------------------------------------------------------------------------
// 3. Header Toolbar & Context Info
// ---------------------------------------------------------------------------

fn render_header_toolbar(
    ui: &mut Ui,
    state: &mut LibraryViewState,
    library: &Arc<LibraryManager>,
    lib_state: &LibraryState,
    active_folders: &[FolderItem],
    active_items: &[MediaItem],
    cfg: &AppConfig,
    search_query: &mut String,
    filter_only_scripts: &mut bool,
    filter_only_favorites: &mut bool,
    selected_playlist: &Option<String>,
    selected_collection: &Option<String>,
    events: &mut Vec<LibraryEvent>,
) {
    let (item_count, total_dur, synced_count) = calculate_library_stats(active_items);
    let dur_str = format_total_duration(total_dur);

    // TIER 1: Navigation Buttons + Breadcrumbs / Address Bar on Left, Folder Actions on Right
    ui.horizontal(|ui| {
        // Navigation Buttons (Back, Forward, Up, Refresh)
        let can_back = library.can_navigate_back();
        let back_btn = egui::Button::new(
            RichText::new("◀")
                .size(11.0)
                .color(if can_back { Color32::WHITE } else { Color32::from_rgb(70, 80, 100) }),
        )
        .fill(Color32::from_rgb(20, 26, 40))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(32, 44, 68)))
        .rounding(Rounding::same(5.0));

        if ui.add_enabled(can_back, back_btn).on_hover_text("Go back (Alt+Left)").clicked() {
            events.push(LibraryEvent::NavigateBack);
        }

        let can_fwd = library.can_navigate_forward();
        let fwd_btn = egui::Button::new(
            RichText::new("▶")
                .size(11.0)
                .color(if can_fwd { Color32::WHITE } else { Color32::from_rgb(70, 80, 100) }),
        )
        .fill(Color32::from_rgb(20, 26, 40))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(32, 44, 68)))
        .rounding(Rounding::same(5.0));

        if ui.add_enabled(can_fwd, fwd_btn).on_hover_text("Go forward (Alt+Right)").clicked() {
            events.push(LibraryEvent::NavigateForward);
        }

        let can_up = library.can_navigate_up();
        let up_btn = egui::Button::new(
            RichText::new("⬆")
                .size(11.0)
                .color(if can_up { Color32::WHITE } else { Color32::from_rgb(70, 80, 100) }),
        )
        .fill(Color32::from_rgb(20, 26, 40))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(32, 44, 68)))
        .rounding(Rounding::same(5.0));

        if ui
            .add_enabled(can_up, up_btn)
            .on_hover_text("Up to parent folder (Alt+Up or Backspace)")
            .clicked()
        {
            events.push(LibraryEvent::NavigateUp);
        }

        let ref_btn = egui::Button::new(
            RichText::new("🔄")
                .size(11.0)
                .color(Color32::from_rgb(190, 210, 235)),
        )
        .fill(Color32::from_rgb(20, 26, 40))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(32, 44, 68)))
        .rounding(Rounding::same(5.0));

        if ui.add(ref_btn).on_hover_text("Refresh (F5)").clicked() {
            events.push(LibraryEvent::RefreshCurrentDir);
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        // Center / Breadcrumbs
        if *filter_only_favorites {
            ui.heading(RichText::new("⭐ Favorite Media").size(16.0).strong().color(COLOR_AMBER));
        } else if let Some(ref pl) = selected_playlist {
            ui.heading(RichText::new(format!("🎵 {}", pl)).size(16.0).strong().color(COLOR_CYAN));
        } else if let Some(ref col) = selected_collection {
            ui.heading(RichText::new(format!("📂 {}", col)).size(16.0).strong().color(COLOR_EMERALD));
        } else if state.editing_path {
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 250.0).max(180.0);
                let path_id = ui.id().with("library_path_edit_input");
                let edit_resp = ui.add(
                    egui::TextEdit::singleline(&mut state.path_edit_buf)
                        .id(path_id)
                        .hint_text("Enter directory path...")
                        .desired_width(edit_w),
                );
                if state.focus_path_input {
                    edit_resp.request_focus();
                    state.focus_path_input = false;
                }
                if edit_resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    state.editing_path = false;
                }
                let enter_hit =
                    edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.small_button("✔ Go").clicked() || enter_hit)
                    && !state.path_edit_buf.trim().is_empty()
                {
                    let target = PathBuf::from(state.path_edit_buf.trim());
                    if target.is_dir() {
                        events.push(LibraryEvent::NavigateTo(target));
                        state.editing_path = false;
                    }
                }
                if ui.small_button("×").clicked() {
                    state.editing_path = false;
                }
            });
        } else {
            render_breadcrumbs(ui, state, &lib_state.current_dir, events);
        }

        // Right side: Settings, Shuffle Play, Jump, Pin
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let settings_btn = egui::Button::new(
                RichText::new("⚙ Settings")
                    .size(11.5)
                    .strong()
                    .color(Color32::from_rgb(220, 232, 248)),
            )
            .fill(Color32::from_rgb(24, 32, 50))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(48, 64, 92)))
            .rounding(Rounding::same(6.0));

            if ui
                .add_sized([86.0, 26.0], settings_btn)
                .on_hover_text("Open Application Settings (UI Scale, Theme, Sync, AI, Storage)")
                .clicked()
            {
                events.push(LibraryEvent::OpenSettings);
            }

            ui.add_space(4.0);

            let shuffle_btn = egui::Button::new(
                RichText::new("🔀 Shuffle")
                    .color(COLOR_CYAN)
                    .strong()
                    .size(11.5),
            )
            .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 18))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
            .rounding(Rounding::same(6.0));

            if ui
                .add_sized([82.0, 26.0], shuffle_btn)
                .on_hover_text("Shuffle play video [S]")
                .clicked()
            {
                events.push(LibraryEvent::PlayRandom);
            }

            ui.add_space(4.0);

            let jump_btn = egui::Button::new(
                RichText::new("📂 Jump...").size(11.0).color(Color32::from_rgb(200, 215, 235)),
            )
            .fill(Color32::from_rgb(22, 28, 44))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 50, 72)))
            .rounding(Rounding::same(6.0));

            if ui
                .add_sized([75.0, 26.0], jump_btn)
                .on_hover_text("Open folder picker dialog")
                .clicked()
            {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    events.push(LibraryEvent::NavigateTo(folder));
                }
            }

            if !*filter_only_favorites
                && selected_playlist.is_none()
                && selected_collection.is_none()
            {
                ui.add_space(4.0);
                let is_pinned = cfg.is_folder_pinned(&lib_state.current_dir);
                let pin_label = if is_pinned { "📌 Pinned" } else { "📌 Pin" };
                let (pin_text_col, pin_stroke, pin_fill) = if is_pinned {
                    (COLOR_AMBER, Stroke::new(1.0_f32, COLOR_AMBER), Color32::from_rgba_unmultiplied(245, 158, 11, 20))
                } else {
                    (Color32::from_rgb(180, 200, 225), Stroke::new(1.0_f32, Color32::from_rgb(38, 50, 72)), Color32::from_rgb(22, 28, 44))
                };
                let pin_btn = egui::Button::new(
                    RichText::new(pin_label)
                        .size(11.0)
                        .color(pin_text_col),
                )
                .fill(pin_fill)
                .stroke(pin_stroke)
                .rounding(Rounding::same(6.0));

                if ui
                    .add_sized([72.0, 26.0], pin_btn)
                    .on_hover_text("Pin/unpin current folder in quick bookmarks")
                    .clicked()
                {
                    if is_pinned {
                        events.push(LibraryEvent::UnpinFolder(lib_state.current_dir.clone()));
                    } else {
                        events.push(LibraryEvent::PinFolder(lib_state.current_dir.clone()));
                    }
                }
            }
        });
    });

    ui.add_space(6.0);

    // TIER 2: Search Box, Filter Chips, Sort Dropdown & View Mode with Wrapping
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

        // Search Capsule (with Ctrl+F shortcut focus)
        let search_id = ui.id().with("library_search_input");
        if ui.input(|i| (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::F)) {
            ui.memory_mut(|m| m.request_focus(search_id));
        }

        Frame::none()
            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 25)))
            .rounding(Rounding::same(13.0))
            .inner_margin(Margin::symmetric(9.0, 4.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("🔍").size(11.0).color(Color32::from_rgb(140, 155, 175)));
                    let search_edit = egui::TextEdit::singleline(search_query)
                        .id(search_id)
                        .hint_text("Search files & folders... (Ctrl+F)")
                        .desired_width(155.0)
                        .frame(false);
                    ui.add(search_edit);
                    if !search_query.is_empty() {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").size(11.0).color(Color32::from_rgb(180, 195, 215)),
                                )
                                .frame(false),
                            )
                            .on_hover_text("Clear search")
                            .clicked()
                        {
                            search_query.clear();
                        }
                    }
                });
            });

        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);

        // Filter: Funscripts Only (26.0px)
        if pill_button(ui, "⚡ Funscripts Only", *filter_only_scripts, COLOR_EMERALD).clicked() {
            *filter_only_scripts = !*filter_only_scripts;
            events.push(LibraryEvent::SetFilterOnlyScripts(*filter_only_scripts));
        }

        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);

        // Sort Options
        let cur_sort = cfg.sort_by;
        let sort_btn = egui::Button::new(
            RichText::new(format!("↕ {}", cur_sort.display_name()))
                .color(Color32::from_rgb(200, 215, 235))
                .strong()
                .size(11.5),
        )
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 25)))
        .rounding(Rounding::same(6.0));

        let sort_resp = ui.add_sized([0.0, 26.0], sort_btn);
        let sort_popup_id = ui.id().with("lib_sort_popup");
        if sort_resp.clicked() {
            ui.memory_mut(|mem| mem.toggle_popup(sort_popup_id));
        }
        egui::popup_below_widget(ui, sort_popup_id, &sort_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(140.0);
            for &opt in &SortOption::ALL {
                if ui.selectable_label(cur_sort == opt, opt.display_name()).clicked() {
                    events.push(LibraryEvent::SetSort(opt));
                }
            }
        });

        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);

        // Segmented View Mode Control (26.0px)
        let cur_view = cfg.view_mode;
        if segmented_button(ui, "⊞ Grid", cur_view == ViewMode::Grid).clicked() {
            events.push(LibraryEvent::SetViewMode(ViewMode::Grid));
        }
        if segmented_button(ui, "☰ List", cur_view == ViewMode::List).clicked() {
            events.push(LibraryEvent::SetViewMode(ViewMode::List));
        }

        ui.add_space(4.0);

        // Status Badge Pill with correct pluralization
        let folder_noun = if active_folders.len() == 1 { "folder" } else { "folders" };
        let video_noun = if item_count == 1 { "video" } else { "videos" };
        let stats_txt = if !active_folders.is_empty() {
            format!(
                "{} {} • {} {} ({} • {} synced)",
                active_folders.len(),
                folder_noun,
                item_count,
                video_noun,
                dur_str,
                synced_count
            )
        } else {
            format!("{} {} ({} • {} synced)", item_count, video_noun, dur_str, synced_count)
        };
        badge_pill(
            ui,
            &stats_txt,
            Color32::from_rgb(18, 24, 38),
            Color32::from_rgb(160, 180, 205),
        );

        if lib_state.is_scanning {
            badge_pill(
                ui,
                "⏱ Scanning...",
                Color32::from_rgba_unmultiplied(0, 240, 255, 25),
                COLOR_CYAN,
            );
        }

        let unscripted: Vec<PathBuf> = active_items
            .iter()
            .filter(|i| {
                i.primary_funscript.is_none()
                    && i.edge_funscript.is_none()
                    && i.gush_funscript.is_none()
            })
            .map(|i| i.video_path.clone())
            .collect();
        if !unscripted.is_empty() {
            let batch_btn = egui::Button::new(
                RichText::new(format!("✨ AI Missing ({})", unscripted.len()))
                    .size(11.0)
                    .color(COLOR_CYAN),
            )
            .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 14))
            .stroke(Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(0, 240, 255, 55),
            ))
            .rounding(Rounding::same(6.0));
            if ui
                .add_sized([0.0, 26.0], batch_btn)
                .on_hover_text("Queue AI funscript generation for all unscripted media in this view")
                .clicked()
            {
                events.push(LibraryEvent::GenerateMissingAiScripts(unscripted));
            }
        }
    });
}

fn render_monitored_collection_bar(
    ui: &mut Ui,
    col: &crate::config::MonitoredCollection,
    current_explorer_dir: &Path,
    events: &mut Vec<LibraryEvent>,
) {
    Frame::none()
        .fill(Color32::from_rgb(15, 21, 34))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 44, 68)))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.label(
                    RichText::new("Monitored Folders:")
                        .size(11.0)
                        .strong()
                        .color(COLOR_TEXT_MUTED),
                );

                if col.folders.is_empty() {
                    ui.label(
                        RichText::new("None yet")
                            .size(11.0)
                            .color(Color32::from_rgb(110, 125, 145)),
                    );
                } else {
                    for folder in &col.folders {
                        let exists = folder.is_dir();
                        let name = folder
                            .file_name()
                            .and_then(|n| n.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| folder.to_str().unwrap_or("Folder"));
                        let (icon, stroke_col, text_col) = if exists {
                            ("📁", Color32::from_rgb(42, 60, 90), Color32::from_rgb(215, 228, 245))
                        } else {
                            ("⚠", COLOR_AMBER, COLOR_AMBER)
                        };
                        let tooltip = if exists {
                            folder.to_string_lossy().to_string()
                        } else {
                            format!("Folder not found on disk: {}", folder.display())
                        };

                        Frame::none()
                            .fill(Color32::from_rgb(22, 30, 48))
                            .stroke(Stroke::new(1.0_f32, stroke_col))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(Margin::symmetric(8.0, 3.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.label(RichText::new(format!("{icon} {name}")).size(11.0).color(text_col))
                                        .on_hover_text(tooltip);
                                    let rm_btn = egui::Button::new(
                                        RichText::new("×").size(12.0).color(COLOR_TEXT_MUTED),
                                    )
                                    .frame(false);
                                    if ui
                                        .add(rm_btn)
                                        .on_hover_text("Stop monitoring this folder")
                                        .clicked()
                                    {
                                        events.push(LibraryEvent::RemoveFolderFromCollection {
                                            collection: col.name.clone(),
                                            folder: folder.clone(),
                                        });
                                    }
                                });
                            });
                    }
                }

                ui.add_space(4.0);

                let add_btn = egui::Button::new(
                    RichText::new("➕ Add Folder...")
                        .color(COLOR_CYAN)
                        .strong()
                        .size(11.0),
                )
                .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 18))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
                .rounding(Rounding::same(6.0));

                if ui
                    .add_sized([0.0, 24.0], add_btn)
                    .on_hover_text("Pick one or more folders to monitor in this collection")
                    .clicked()
                {
                    if let Some(folders) = rfd::FileDialog::new().pick_folders() {
                        if !folders.is_empty() {
                            events.push(LibraryEvent::AddFoldersToCollection {
                                collection: col.name.clone(),
                                folders,
                            });
                        }
                    }
                }

                if current_explorer_dir.is_dir() && !col.folders.contains(&current_explorer_dir.to_path_buf()) {
                    let cur_name = current_explorer_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Current");
                    let cur_btn = egui::Button::new(
                        RichText::new(format!("➕ Add '{cur_name}'"))
                            .color(Color32::from_rgb(200, 215, 235))
                            .size(11.0),
                    )
                    .fill(Color32::from_rgb(22, 28, 44))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 50, 72)))
                    .rounding(Rounding::same(6.0));

                    if ui
                        .add_sized([0.0, 24.0], cur_btn)
                        .on_hover_text(format!("Monitor current folder: {}", current_explorer_dir.display()))
                        .clicked()
                    {
                        events.push(LibraryEvent::AddFoldersToCollection {
                            collection: col.name.clone(),
                            folders: vec![current_explorer_dir.to_path_buf()],
                        });
                    }
                }

                let sub_label = if col.include_subfolders {
                    "📂 Subfolders: ON"
                } else {
                    "📂 Subfolders: OFF"
                };
                if pill_button(ui, sub_label, col.include_subfolders, COLOR_EMERALD)
                    .on_hover_text("Toggle scanning subfolders inside monitored folders")
                    .clicked()
                {
                    events.push(LibraryEvent::SetCollectionIncludeSubfolders {
                        collection: col.name.clone(),
                        include_subfolders: !col.include_subfolders,
                    });
                }

                let refresh_btn = egui::Button::new(
                    RichText::new("🔄 Refresh")
                        .color(Color32::from_rgb(200, 215, 235))
                        .size(11.0),
                )
                .fill(Color32::from_rgb(22, 28, 44))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 50, 72)))
                .rounding(Rounding::same(6.0));

                if ui
                    .add_sized([0.0, 24.0], refresh_btn)
                    .on_hover_text("Rescan monitored folders for new or removed videos (F5)")
                    .clicked()
                {
                    events.push(LibraryEvent::RefreshCurrentDir);
                }
            });
        });
}

fn render_breadcrumbs(
    ui: &mut Ui,
    state: &mut LibraryViewState,
    cur_dir: &Path,
    events: &mut Vec<LibraryEvent>,
) {
    let mut components = Vec::new();
    let mut accum = PathBuf::new();

    for comp in cur_dir.components() {
        match comp {
            std::path::Component::RootDir => {
                accum.push("/");
                components.push((accum.clone(), "📁 /".to_string()));
            }
            std::path::Component::Normal(os_str) => {
                accum.push(os_str);
                components.push((accum.clone(), os_str.to_string_lossy().to_string()));
            }
            _ => {}
        }
    }

    if components.is_empty() {
        components.push((PathBuf::from("/"), "📁 /".to_string()));
    }

    let total = components.len();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;

        for (idx, (p, label)) in components.into_iter().enumerate() {
            let is_last = idx == total - 1;

            if is_last {
                ui.label(
                    RichText::new(&label)
                        .strong()
                        .size(13.5)
                        .color(Color32::WHITE),
                );
            } else {
                let btn = egui::Button::new(
                    RichText::new(&label)
                        .size(12.5)
                        .color(Color32::from_rgb(160, 195, 235)),
                )
                .frame(false);

                if ui.add(btn).clicked() {
                    events.push(LibraryEvent::NavigateTo(p));
                }

                ui.label(
                    RichText::new("›")
                        .size(12.0)
                        .color(Color32::from_rgb(100, 120, 145)),
                );
            }
        }

        ui.add_space(4.0);
        let edit_btn = egui::Button::new(
            RichText::new("✏").size(11.0).color(Color32::from_rgb(160, 185, 215)),
        )
        .fill(Color32::from_rgb(20, 26, 40))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 46, 68)))
        .rounding(Rounding::same(5.0));

        if ui
            .add_sized([22.0, 20.0], edit_btn)
            .on_hover_text("Edit path manually (Ctrl+L)")
            .clicked()
        {
            state.path_edit_buf = cur_dir.to_string_lossy().to_string();
            state.editing_path = true;
            state.focus_path_input = true;
        }
    });
}

// ---------------------------------------------------------------------------
// 4. Grid View (Folders + 16:9 Cinematic Video Cards)
// ---------------------------------------------------------------------------

fn render_folders_grid(
    ui: &mut Ui,
    folders: &[FolderItem],
    events: &mut Vec<LibraryEvent>,
) {
    let scrollbar_margin = 14.0_f32;
    let avail_w = (ui.available_width() - scrollbar_margin).max(200.0);
    let spacing = 10.0_f32;
    let min_card_w = 180.0_f32;
    let cols = (((avail_w + spacing) / (min_card_w + spacing)).floor() as usize).clamp(1, 8);
    let card_w = ((avail_w - (cols as f32 - 1.0) * spacing) / cols as f32).floor().max(min_card_w);
    let card_h = 48.0_f32;

    for chunk in folders.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            for folder in chunk {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                let hovered = resp.hovered();

                let bg_col = if hovered {
                    Color32::from_rgb(26, 36, 56)
                } else {
                    Color32::from_rgb(18, 24, 38)
                };
                let stroke_col = if hovered {
                    COLOR_CYAN
                } else {
                    Color32::from_rgb(32, 44, 68)
                };

                ui.painter().rect_filled(rect, 6.0, bg_col);
                ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0_f32, stroke_col));

                let folder_icon_col = if folder.is_hidden {
                    Color32::from_rgba_unmultiplied(245, 158, 11, 140)
                } else {
                    Color32::from_rgb(245, 158, 11)
                };
                let name_col = if folder.is_hidden {
                    Color32::from_rgb(180, 195, 215)
                } else {
                    Color32::WHITE
                };

                // 1. Folder Icon (Left, vertically centered)
                let icon_pos = Pos2::new(rect.min.x + 18.0, rect.center().y);
                ui.painter().text(
                    icon_pos,
                    Align2::CENTER_CENTER,
                    "📁",
                    FontId::proportional(18.0),
                    folder_icon_col,
                );

                // 2. Folder Name (Top right, single-line with ellipsis)
                let max_text_w = (rect.width() - 44.0).max(40.0);
                let mut title_job = egui::text::LayoutJob::simple(
                    folder.name.clone(),
                    FontId::proportional(12.0),
                    name_col,
                    max_text_w,
                );
                title_job.wrap.max_rows = 1;
                title_job.wrap.break_anywhere = true;
                let title_galley = ui.fonts(|f| f.layout_job(title_job));
                let is_elided = title_galley.elided;
                ui.painter().galley(
                    Pos2::new(rect.min.x + 36.0, rect.min.y + 7.0),
                    title_galley,
                    name_col,
                );

                // 3. Subtitle / Video Count (Bottom right, single-line)
                let mut sub_txt = match folder.video_count {
                    Some(0) => "Empty folder".to_string(),
                    Some(1) => "1 video".to_string(),
                    Some(n) => format!("{} videos", n),
                    None => "Folder".to_string(),
                };
                if folder.is_hidden {
                    sub_txt = format!("{} • Hidden", sub_txt);
                }
                let sub_col = if folder.video_count.unwrap_or(0) > 0 {
                    Color32::from_rgb(52, 211, 153)
                } else {
                    COLOR_TEXT_MUTED
                };

                let mut sub_job = egui::text::LayoutJob::simple(
                    sub_txt,
                    FontId::proportional(10.0),
                    sub_col,
                    max_text_w,
                );
                sub_job.wrap.max_rows = 1;
                sub_job.wrap.break_anywhere = true;
                let sub_galley = ui.fonts(|f| f.layout_job(sub_job));
                ui.painter().galley(
                    Pos2::new(rect.min.x + 36.0, rect.min.y + 25.0),
                    sub_galley,
                    sub_col,
                );

                // Show tooltip only if the folder name is truncated/elided
                let resp = if is_elided {
                    resp.on_hover_text(&folder.name)
                } else {
                    resp
                };

                if resp.clicked() {
                    events.push(LibraryEvent::NavigateTo(folder.path.clone()));
                }
            }
        });
        ui.add_space(spacing);
    }
}

fn render_folders_list(
    ui: &mut Ui,
    folders: &[FolderItem],
    events: &mut Vec<LibraryEvent>,
) {
    for folder in folders {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
        let hovered = resp.hovered();

        let bg_col = if hovered {
            COLOR_SURFACE_HOVER
        } else {
            Color32::from_rgb(16, 22, 34)
        };
        let stroke_col = if hovered {
            COLOR_CARD_HOVER_BORDER
        } else {
            Color32::from_rgb(28, 38, 56)
        };

        ui.painter().rect_filled(rect, 6.0, bg_col);
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0_f32, stroke_col));

        let folder_icon_col = if folder.is_hidden {
            Color32::from_rgba_unmultiplied(245, 158, 11, 140)
        } else {
            Color32::from_rgb(245, 158, 11)
        };
        let name_col = if folder.is_hidden {
            Color32::from_rgb(180, 195, 215)
        } else {
            Color32::WHITE
        };

        let icon_pos = Pos2::new(rect.min.x + 18.0, rect.center().y);
        ui.painter().text(
            icon_pos,
            Align2::CENTER_CENTER,
            "📁",
            FontId::proportional(16.0),
            folder_icon_col,
        );

        let name_pos = Pos2::new(rect.min.x + 36.0, rect.center().y);
        ui.painter().text(
            name_pos,
            Align2::LEFT_CENTER,
            &folder.name,
            FontId::proportional(12.5),
            name_col,
        );

        let mut sub_txt = match folder.video_count {
            Some(0) => "Empty folder".to_string(),
            Some(1) => "1 video".to_string(),
            Some(n) => format!("{} videos", n),
            None => "Folder".to_string(),
        };
        if folder.is_hidden {
            sub_txt = format!("{} • Hidden", sub_txt);
        }
        let sub_col = if folder.video_count.unwrap_or(0) > 0 {
            Color32::from_rgb(52, 211, 153)
        } else {
            COLOR_TEXT_MUTED
        };
        let meta_pos = Pos2::new(rect.max.x - 70.0, rect.center().y);
        ui.painter().text(
            meta_pos,
            Align2::RIGHT_CENTER,
            sub_txt,
            FontId::proportional(10.5),
            sub_col,
        );

        let open_btn_pos = Pos2::new(rect.max.x - 16.0, rect.center().y);
        ui.painter().text(
            open_btn_pos,
            Align2::RIGHT_CENTER,
            "➡",
            FontId::proportional(13.0),
            COLOR_CYAN,
        );

        let clicked = resp.clicked();
        resp.on_hover_text(format!(
            "Open folder: {}{}",
            folder.path.display(),
            if folder.is_hidden { " (hidden)" } else { "" }
        ));

        if clicked {
            events.push(LibraryEvent::NavigateTo(folder.path.clone()));
        }

        ui.add_space(3.0);
    }
}

fn render_grid(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut LibraryViewState,
    folders: &[FolderItem],
    items: &[MediaItem],
    cfg: &AppConfig,
    thumbnails: &Arc<ThumbnailManager>,
    selected_playlist: Option<&str>,
    events: &mut Vec<LibraryEvent>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !folders.is_empty() {
                ui.label(
                    RichText::new(format!("📁 Subfolders ({})", folders.len()))
                        .strong()
                        .size(13.0)
                        .color(Color32::from_rgb(180, 200, 225)),
                );
                ui.add_space(4.0);
                render_folders_grid(ui, folders, events);
                ui.add_space(10.0);
            }

            if !items.is_empty() {
                if !folders.is_empty() {
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("🎬 Videos ({})", items.len()))
                            .strong()
                            .size(13.0)
                            .color(Color32::from_rgb(180, 200, 225)),
                    );
                    ui.add_space(4.0);
                }

                let scrollbar_margin = 14.0_f32;
                let available_width = (ui.available_width() - scrollbar_margin).max(220.0);

                let min_card_width = 180.0_f32;
                let spacing = 12.0_f32;
                let card_pad = 6.0_f32;

                let cols = (((available_width + spacing) / (min_card_width + spacing)).floor() as usize).clamp(2, 8);
                let outer_card_width = ((available_width - (cols as f32 - 1.0) * spacing) / cols as f32).floor().max(min_card_width);
                let inner_card_width = outer_card_width - card_pad * 2.0;

                let img_height = (inner_card_width * 9.0 / 16.0).round();
                let card_height = img_height + 76.0;
                let row_stride = card_height + spacing;
                let total_rows = items.chunks(cols).len();

                let start_y = ui.cursor().min.y;
                let clip = ui.clip_rect();
                let first_row = (((clip.min.y - start_y) / row_stride).floor().max(0.0) as usize)
                    .saturating_sub(1);
                let last_row = ((((clip.max.y - start_y) / row_stride).ceil().max(0.0) as usize) + 1)
                    .min(total_rows);

                if first_row > 0 {
                    ui.allocate_space(Vec2::new(1.0, first_row as f32 * row_stride));
                }

                let mut any_card_hovered = false;

                for chunk in items.chunks(cols).skip(first_row).take(last_row.saturating_sub(first_row)) {
                    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = spacing;
                        for item in chunk {
                            thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

                            let hovered = render_grid_card(
                                ctx,
                                ui,
                                state,
                                item,
                                outer_card_width,
                                inner_card_width,
                                card_height,
                                img_height,
                                card_pad,
                                cfg,
                                thumbnails,
                                selected_playlist,
                                events,
                            );
                            if hovered {
                                any_card_hovered = true;
                            }
                        }
                    });
                    ui.add_space(spacing);
                }

                if last_row < total_rows {
                    let rem_rows = total_rows - last_row;
                    ui.allocate_space(Vec2::new(1.0, rem_rows as f32 * row_stride));
                }

                if !any_card_hovered {
                    state.hovered_video = None;
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_grid_card(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut LibraryViewState,
    item: &MediaItem,
    outer_card_width: f32,
    inner_card_width: f32,
    card_height: f32,
    img_height: f32,
    pad: f32,
    cfg: &AppConfig,
    thumbnails: &Arc<ThumbnailManager>,
    selected_playlist: Option<&str>,
    events: &mut Vec<LibraryEvent>,
) -> bool {
    let is_fav = cfg.favorites.contains(&item.video_path);
    let pointer_pos = ctx.input(|i| i.pointer.hover_pos());

    // Allocate exact outer card dimensions
    let (card_rect, card_resp) = ui.allocate_exact_size(
        Vec2::new(outer_card_width, card_height),
        Sense::click(),
    );

    let is_this_hovered = card_resp.hovered()
        || pointer_pos.is_some_and(|p| card_rect.contains(p));

    if is_this_hovered {
        thumbnails.ensure_hover_previews(ctx, &item.video_path, item.duration_secs);
        if let Some((ref p, _)) = state.hovered_video {
            if p != &item.video_path {
                state.hovered_video = Some((item.video_path.clone(), Instant::now()));
            }
        } else {
            state.hovered_video = Some((item.video_path.clone(), Instant::now()));
        }
    }

    let card_bg = if is_this_hovered { COLOR_SURFACE_HOVER } else { COLOR_CARD };
    let card_stroke = if is_this_hovered {
        Stroke::new(1.2_f32, COLOR_CARD_HOVER_BORDER)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgb(28, 38, 56))
    };

    ui.painter().rect_filled(card_rect, 8.0, card_bg);
    ui.painter().rect_stroke(card_rect, 8.0, card_stroke);

    let mut clicked_inner = false;

    // Fixed Geometric Coordinate Slots relative to card_rect.min
    let poster_rect = Rect::from_min_size(
        Pos2::new(card_rect.min.x + pad, card_rect.min.y + pad),
        Vec2::new(inner_card_width, img_height),
    );

    let title_rect = Rect::from_min_size(
        Pos2::new(card_rect.min.x + pad, poster_rect.max.y + 5.0),
        Vec2::new(inner_card_width, 16.0),
    );

    let meta_rect = Rect::from_min_size(
        Pos2::new(card_rect.min.x + pad, poster_rect.max.y + 24.0),
        Vec2::new(inner_card_width, 14.0),
    );

    let buttons_rect = Rect::from_min_size(
        Pos2::new(card_rect.min.x + pad, poster_rect.max.y + 42.0),
        Vec2::new(inner_card_width, 22.0),
    );

    // 1. Poster Rendering
    let hover_elapsed = if is_this_hovered {
        state
            .hovered_video
            .as_ref()
            .filter(|(p, _)| p == &item.video_path)
            .map(|(_, t)| t.elapsed())
            .unwrap_or(std::time::Duration::ZERO)
    } else {
        std::time::Duration::ZERO
    };

    let tex_uv = if is_this_hovered && hover_elapsed.as_millis() > 100 {
        thumbnails.get_hover_texture_uv(ctx, &item.video_path, hover_elapsed)
    } else {
        thumbnails
            .get_poster_texture(ctx, &item.video_path)
            .map(|t| (t, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))))
    };

    if let Some((texture, uv_rect)) = tex_uv {
        ui.painter().image(
            texture.id(),
            poster_rect,
            uv_rect,
            Color32::WHITE,
        );
    } else {
        ui.painter().rect_filled(poster_rect, 4.0, Color32::from_rgb(22, 28, 42));
        let placeholder_icon = if crate::library::is_audio_file(&item.video_path) {
            "🔊"
        } else {
            "🎬"
        };
        ui.painter().text(
            poster_rect.center(),
            Align2::CENTER_CENTER,
            placeholder_icon,
            FontId::proportional(22.0),
            Color32::from_rgb(80, 95, 120),
        );
    }

    // Capability Badges (Top-Left of Poster)
    let mut badge_x = poster_rect.min.x + 5.0;
    let badge_y = poster_rect.min.y + 5.0;
    let badge_h = 15.0;
    if item.available_funscripts.len() > 1 {
        let badge_txt = format!("⚡ {} Scripts", item.available_funscripts.len());
        let b_w = 68.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(16, 185, 129, 220));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, badge_txt, FontId::proportional(9.0), Color32::WHITE);
        badge_x += b_w + 4.0;
    } else if item.primary_funscript.is_some() {
        let b_w = 54.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(16, 185, 129, 220));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "⚡ Script", FontId::proportional(9.0), Color32::WHITE);
        badge_x += b_w + 4.0;
    } else {
        let b_w = 56.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(51, 65, 85, 200));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "Video Only", FontId::proportional(8.5), Color32::from_rgb(203, 213, 225));
        badge_x += b_w + 4.0;
    }
    if item.edge_funscript.is_some() {
        let b_w = 34.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(245, 158, 11, 220));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "Edge", FontId::proportional(9.0), Color32::WHITE);
        badge_x += b_w + 4.0;
    }
    if item.gush_funscript.is_some() {
        let b_w = 34.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(244, 63, 94, 220));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "Gush", FontId::proportional(9.0), Color32::WHITE);
        badge_x += b_w + 4.0;
    }
    if item.is_hidden {
        let b_w = 46.0;
        let b_rect = Rect::from_min_size(Pos2::new(badge_x, badge_y), Vec2::new(b_w, badge_h));
        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(71, 85, 105, 220));
        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "👁 Hidden", FontId::proportional(9.0), Color32::WHITE);
    }

    // Duration Pill (Bottom-Right of Poster)
    if let Some(dur) = item.duration_secs {
        let dur_str = format_time(dur);
        let dur_w = if dur >= 3600.0 { 54.0 } else { 38.0 };
        let dur_h = 16.0;
        let dur_rect = Rect::from_min_max(
            Pos2::new(poster_rect.max.x - dur_w - 5.0, poster_rect.max.y - dur_h - 4.0),
            Pos2::new(poster_rect.max.x - 5.0, poster_rect.max.y - 4.0),
        );
        ui.painter().rect_filled(dur_rect, 3.0, Color32::from_black_alpha(200));
        ui.painter().text(dur_rect.center(), Align2::CENTER_CENTER, dur_str, FontId::monospace(9.5), Color32::WHITE);
    }

    // Resume progress bar (bottom edge of poster)
    if let Some(entry) = cfg.resume_history.get(&item.video_path) {
        if entry.duration_secs > 0.0 && entry.position_secs > 0.0 {
            let frac = (entry.position_secs / entry.duration_secs).clamp(0.0, 1.0) as f32;
            let bar_bg = Rect::from_min_max(
                Pos2::new(poster_rect.min.x, poster_rect.max.y - 3.0),
                Pos2::new(poster_rect.max.x, poster_rect.max.y),
            );
            ui.painter().rect_filled(bar_bg, 0.0, Color32::from_black_alpha(160));
            let bar_fg = Rect::from_min_max(
                Pos2::new(poster_rect.min.x, poster_rect.max.y - 3.0),
                Pos2::new(poster_rect.min.x + frac * poster_rect.width(), poster_rect.max.y),
            );
            ui.painter().rect_filled(bar_fg, 0.0, COLOR_CYAN);
        }
    }

    // Favorite Star (Top-Right of Poster)
    let fav_size = 20.0;
    let fav_rect = Rect::from_min_size(
        Pos2::new(poster_rect.max.x - fav_size - 4.0, poster_rect.min.y + 4.0),
        Vec2::new(fav_size, fav_size),
    );
    let fav_resp = ui.interact(fav_rect, ui.id().with(("card_fav", &item.video_path)), Sense::click());
    if is_fav || fav_resp.hovered() {
        let (star_col, star_icon) = if is_fav {
            (Color32::GOLD, "★")
        } else {
            (Color32::from_rgb(180, 195, 215), "☆")
        };
        ui.painter().circle_filled(fav_rect.center(), 10.0, Color32::from_black_alpha(160));
        ui.painter().text(fav_rect.center(), Align2::CENTER_CENTER, star_icon, FontId::proportional(13.0), star_col);
    }
    if fav_resp.clicked() {
        clicked_inner = true;
        events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
    }

    // Create isolated child UI for card contents so parent row placer is never corrupted
    let mut card_ui = ui.new_child(egui::UiBuilder::new().max_rect(card_rect));

    // 2. Title Line (Fixed Slot)
    card_ui.allocate_new_ui(egui::UiBuilder::new().max_rect(title_rect), |ui| {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let title_lbl = ui.add(
                egui::Label::new(
                    RichText::new(&item.title)
                        .strong()
                        .size(11.5)
                        .color(Color32::WHITE),
                )
                .truncate(),
            );
            title_lbl.on_hover_text(&item.title);
        });
    });

    // 3. Metadata Line (Fixed Slot)
    card_ui.allocate_new_ui(egui::UiBuilder::new().max_rect(meta_rect), |ui| {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let size_str = format_file_size(item.file_size_bytes);
            let meta_text = if let Some(dur) = item.duration_secs {
                format!("{} • {}", format_time(dur), size_str)
            } else {
                format!("{} • Standalone", size_str)
            };
            ui.label(RichText::new(meta_text).size(10.0).color(COLOR_TEXT_MUTED));
        });
    });

    // 4. Action Buttons (Fixed Slot)
    card_ui.allocate_new_ui(egui::UiBuilder::new().max_rect(buttons_rect), |ui| {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let btn_h = 22.0;

            // Play Button
            let extra_w = if selected_playlist.is_some() { 24.0 } else { 0.0 };
            let play_w = (inner_card_width - 38.0 - 52.0 - 8.0 - extra_w).max(36.0);
            let play_btn = egui::Button::new(RichText::new("▶ Play").strong().size(10.0))
                .fill(Color32::from_rgb(2, 132, 199))
                .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
                .rounding(Rounding::same(5.0));
            if ui.add_sized([play_w, btn_h], play_btn).on_hover_text("Play this video").clicked() {
                clicked_inner = true;
                events.push(LibraryEvent::PlayItem(item.clone()));
            }

            // AI Generator Button
            let ai_btn = egui::Button::new(RichText::new("✨ AI").color(COLOR_CYAN).size(9.5).strong())
                .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 18))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
                .rounding(Rounding::same(5.0));
            if ui.add_sized([36.0, btn_h], ai_btn).on_hover_text("Generate beat-synced funscript with AI").clicked() {
                clicked_inner = true;
                events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
            }

            // Add to Playlist Button with Popup Menu
            let list_btn = egui::Button::new(
                RichText::new("+ List")
                    .color(Color32::from_rgb(180, 195, 215))
                    .size(9.5)
                    .strong(),
            )
            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 25)))
            .rounding(Rounding::same(5.0));

            let list_resp = ui.add_sized([48.0, btn_h], list_btn).on_hover_text("Add to playlist");
            let popup_id = ui.id().with(("card_pl_popup", &item.video_path));
            if list_resp.clicked() {
                clicked_inner = true;
                ui.memory_mut(|mem| mem.toggle_popup(popup_id));
            }
            egui::popup_below_widget(ui, popup_id, &list_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(120.0);
                if cfg.playlists.is_empty() {
                    ui.label(RichText::new("No playlists yet").size(10.5).color(Color32::GRAY));
                } else {
                    for (pl_name, _) in &cfg.playlists {
                        if ui.button(format!("🎵 {}", pl_name)).clicked() {
                            events.push(LibraryEvent::AddToPlaylist {
                                video: item.video_path.clone(),
                                playlist: pl_name.clone(),
                            });
                        }
                    }
                }
            });

            // If viewing a playlist, show remove button
            if let Some(pl_name) = selected_playlist {
                let remove_btn = egui::Button::new(
                    RichText::new("×").color(Color32::from_rgb(248, 113, 113)).size(9.5).strong()
                )
                .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 20))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 60)))
                .rounding(Rounding::same(5.0));

                if ui.add_sized([20.0, btn_h], remove_btn).on_hover_text(format!("Remove from playlist '{}'", pl_name)).clicked() {
                    clicked_inner = true;
                    events.push(LibraryEvent::RemoveFromPlaylist {
                        video: item.video_path.clone(),
                        playlist: pl_name.to_string(),
                    });
                }
            }
        });
    });

    // Right-Click Context Menu
    card_resp.context_menu(|ui| {
        ui.set_min_width(160.0);
        if ui.button("▶ Play Video").clicked() {
            events.push(LibraryEvent::PlayItem(item.clone()));
            ui.close_menu();
        }
        let fav_label = if is_fav { "★ Remove from Favorites" } else { "☆ Add to Favorites" };
        if ui.button(fav_label).clicked() {
            events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
            ui.close_menu();
        }
        if ui.button("✨ Generate AI Funscript").clicked() {
            events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
            ui.close_menu();
        }
        if ui.button("📂 Reveal in File Manager").clicked() {
            events.push(LibraryEvent::RevealInFileManager(item.video_path.clone()));
            ui.close_menu();
        }
        if let Some(pl_name) = selected_playlist {
            ui.separator();
            if ui.button(RichText::new(format!("× Remove from \"{}\"", pl_name)).color(Color32::from_rgb(248, 113, 113))).clicked() {
                events.push(LibraryEvent::RemoveFromPlaylist {
                    video: item.video_path.clone(),
                    playlist: pl_name.to_string(),
                });
                ui.close_menu();
            }
        }
    });

    if card_resp.clicked() && !clicked_inner {
        events.push(LibraryEvent::PlayItem(item.clone()));
    }

    is_this_hovered
}

// ---------------------------------------------------------------------------
// 5. List View (Modern Table-Card Rows)
// ---------------------------------------------------------------------------

fn render_list(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut LibraryViewState,
    folders: &[FolderItem],
    items: &[MediaItem],
    cfg: &AppConfig,
    thumbnails: &Arc<ThumbnailManager>,
    selected_playlist: Option<&str>,
    events: &mut Vec<LibraryEvent>,
) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if !folders.is_empty() {
            ui.label(
                RichText::new(format!("📁 Subfolders ({})", folders.len()))
                    .strong()
                    .size(13.0)
                    .color(Color32::from_rgb(180, 200, 225)),
            );
            ui.add_space(4.0);
            render_folders_list(ui, folders, events);
            ui.add_space(8.0);
        }

        if !items.is_empty() {
            if !folders.is_empty() {
                ui.separator();
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("🎬 Videos ({})", items.len()))
                        .strong()
                        .size(13.0)
                        .color(Color32::from_rgb(180, 200, 225)),
                );
                ui.add_space(4.0);
            }

            let row_h = 66.0_f32;
            let spacing = 4.0_f32;
            let row_stride = row_h + spacing;
            let start_y = ui.cursor().min.y;
            let clip = ui.clip_rect();
            let total_items = items.len();
            let first_idx = (((clip.min.y - start_y) / row_stride).floor().max(0.0) as usize)
                .saturating_sub(2);
            let last_idx = ((((clip.max.y - start_y) / row_stride).ceil().max(0.0) as usize) + 2)
                .min(total_items);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                if first_idx > 0 {
                    ui.allocate_space(Vec2::new(1.0, first_idx as f32 * row_stride));
                }

                for (i, item) in items
                    .iter()
                    .enumerate()
                    .skip(first_idx)
                    .take(last_idx.saturating_sub(first_idx))
                {
                thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

                let is_this_hovered = state.hovered_video.as_ref().map(|(p, _)| p == &item.video_path).unwrap_or(false);
                let bg_color = if is_this_hovered {
                    COLOR_SURFACE_HOVER
                } else if i % 2 == 0 {
                    COLOR_CARD
                } else {
                    Color32::from_rgb(16, 22, 34)
                };
                let row_stroke = if is_this_hovered {
                    Stroke::new(1.2_f32, COLOR_CARD_HOVER_BORDER)
                } else {
                    Stroke::new(1.0_f32, Color32::from_rgb(28, 38, 56))
                };

                Frame::none()
                    .fill(bg_color)
                    .stroke(row_stroke)
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 7.0))
                    .show(ui, |ui| {
                        ui.set_min_height(52.0);
                        ui.set_max_height(52.0);
                        ui.horizontal(|ui| {
                            // 16:9 Thumbnail (92x52)
                            let img_size = Vec2::new(92.0, 52.0);
                            let (rect, resp) = ui.allocate_exact_size(img_size, Sense::click());
                            let is_hovered = resp.hovered();

                            if is_hovered {
                                thumbnails.ensure_hover_previews(ctx, &item.video_path, item.duration_secs);
                                if let Some((ref p, _)) = state.hovered_video {
                                    if p != &item.video_path {
                                        state.hovered_video = Some((item.video_path.clone(), Instant::now()));
                                    }
                                } else {
                                    state.hovered_video = Some((item.video_path.clone(), Instant::now()));
                                }
                            }

                            let hover_elapsed = if is_hovered {
                                state
                                    .hovered_video
                                    .as_ref()
                                    .filter(|(p, _)| p == &item.video_path)
                                    .map(|(_, t)| t.elapsed())
                                    .unwrap_or(std::time::Duration::ZERO)
                            } else {
                                std::time::Duration::ZERO
                            };

                            let tex_uv = if is_hovered && hover_elapsed.as_millis() > 100 {
                                thumbnails.get_hover_texture_uv(ctx, &item.video_path, hover_elapsed)
                            } else {
                                thumbnails
                                    .get_poster_texture(ctx, &item.video_path)
                                    .map(|t| (t, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))))
                            };

                            if let Some((texture, uv_rect)) = tex_uv {
                                ui.painter().image(
                                    texture.id(),
                                    rect,
                                    uv_rect,
                                    Color32::WHITE,
                                );
                            } else {
                                ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(22, 28, 42));
                                if crate::library::is_audio_file(&item.video_path) {
                                    ui.painter().text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        "🔊",
                                        FontId::proportional(16.0),
                                        Color32::from_rgb(120, 155, 195),
                                    );
                                }
                            }

                            // Duration pill in thumbnail corner
                            if let Some(dur) = item.duration_secs {
                                let dur_str = format_time(dur);
                                let dur_rect = Rect::from_min_max(
                                    Pos2::new(rect.max.x - 38.0, rect.max.y - 15.0),
                                    Pos2::new(rect.max.x - 3.0, rect.max.y - 3.0),
                                );
                                ui.painter().rect_filled(dur_rect, 3.0, Color32::from_black_alpha(200));
                                ui.painter().text(
                                    dur_rect.center(),
                                    Align2::CENTER_CENTER,
                                    dur_str,
                                    FontId::monospace(9.0),
                                    Color32::WHITE,
                                );
                            }

                            // Resume progress bar on thumbnail
                            if let Some(entry) = cfg.resume_history.get(&item.video_path) {
                                if entry.duration_secs > 0.0 && entry.position_secs > 0.0 {
                                    let frac = (entry.position_secs / entry.duration_secs).clamp(0.0, 1.0) as f32;
                                    let bar_bg = Rect::from_min_max(
                                        Pos2::new(rect.min.x, rect.max.y - 3.0),
                                        Pos2::new(rect.max.x, rect.max.y),
                                    );
                                    ui.painter().rect_filled(bar_bg, 0.0, Color32::from_black_alpha(160));
                                    let bar_fg = Rect::from_min_max(
                                        Pos2::new(rect.min.x, rect.max.y - 3.0),
                                        Pos2::new(rect.min.x + frac * rect.width(), rect.max.y),
                                    );
                                    ui.painter().rect_filled(bar_fg, 0.0, COLOR_CYAN);
                                }
                            }

                            // Row Context Menu
                            resp.context_menu(|ui| {
                                ui.set_min_width(160.0);
                                if ui.button("▶ Play Video").clicked() {
                                    events.push(LibraryEvent::PlayItem(item.clone()));
                                    ui.close_menu();
                                }
                                let is_fav = cfg.favorites.contains(&item.video_path);
                                let fav_label = if is_fav { "★ Remove from Favorites" } else { "☆ Add to Favorites" };
                                if ui.button(fav_label).clicked() {
                                    events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
                                    ui.close_menu();
                                }
                                if ui.button("✨ Generate AI Funscript").clicked() {
                                    events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
                                    ui.close_menu();
                                }
                                if ui.button("📂 Reveal in File Manager").clicked() {
                                    events.push(LibraryEvent::RevealInFileManager(item.video_path.clone()));
                                    ui.close_menu();
                                }
                                if let Some(pl_name) = selected_playlist {
                                    ui.separator();
                                    if ui.button(RichText::new(format!("× Remove from \"{}\"", pl_name)).color(Color32::from_rgb(248, 113, 113))).clicked() {
                                        events.push(LibraryEvent::RemoveFromPlaylist {
                                            video: item.video_path.clone(),
                                            playlist: pl_name.to_string(),
                                        });
                                        ui.close_menu();
                                    }
                                }
                            });

                            if resp.clicked() {
                                events.push(LibraryEvent::PlayItem(item.clone()));
                            }

                            ui.add_space(10.0);

                            // Metadata Column
                            let meta_w = (ui.available_width() - 320.0).max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(meta_w, ui.available_height()),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(&item.title).size(13.5).strong().color(Color32::WHITE))
                                            .truncate(),
                                    )
                                    .on_hover_text(&item.title);

                                    ui.horizontal(|ui| {
                                        if let Some(dur) = item.duration_secs {
                                            ui.label(RichText::new(format_time(dur)).size(11.0).color(COLOR_TEXT_MUTED));
                                        }
                                        let size_str = format_file_size(item.file_size_bytes);
                                        ui.label(RichText::new(size_str).size(11.0).color(Color32::GRAY));

                                        if item.available_funscripts.len() > 1 {
                                            badge_pill(ui, &format!("⚡ {} Scripts", item.available_funscripts.len()), Color32::from_rgba_unmultiplied(16, 185, 129, 35), COLOR_EMERALD);
                                        } else if item.primary_funscript.is_some() {
                                            badge_pill(ui, "⚡ Script", Color32::from_rgba_unmultiplied(16, 185, 129, 35), COLOR_EMERALD);
                                        }
                                        if item.edge_funscript.is_some() {
                                            badge_pill(ui, "Edge", Color32::from_rgba_unmultiplied(245, 158, 11, 35), COLOR_AMBER);
                                        }
                                        if item.gush_funscript.is_some() {
                                            badge_pill(ui, "Gush", Color32::from_rgba_unmultiplied(244, 63, 94, 35), COLOR_ROSE);
                                        }
                                        if item.is_hidden {
                                            badge_pill(ui, "👁 Hidden", Color32::from_rgba_unmultiplied(100, 116, 139, 35), Color32::from_rgb(148, 163, 184));
                                        }
                                    });
                                },
                            );

                            // Right Actions Column
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);

                                let play_btn = egui::Button::new(RichText::new("▶ Play").strong().size(11.5))
                                    .fill(Color32::from_rgb(2, 132, 199))
                                    .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
                                    .rounding(Rounding::same(6.0));
                                if ui.add(play_btn).clicked() {
                                    events.push(LibraryEvent::PlayItem(item.clone()));
                                }

                                let ai_btn = egui::Button::new(RichText::new("✨ AI").color(COLOR_CYAN).size(11.5))
                                    .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 15))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
                                    .rounding(Rounding::same(6.0));
                                if ui.add(ai_btn).on_hover_text("Generate beat-synced funscript with AI").clicked() {
                                    events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
                                }

                                let is_fav = cfg.favorites.contains(&item.video_path);
                                let fav_icon = if is_fav { "★" } else { "☆" };
                                let fav_col = if is_fav { Color32::GOLD } else { Color32::GRAY };
                                if ui.button(RichText::new(fav_icon).color(fav_col).size(13.0)).clicked() {
                                    events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
                                }

                                let list_btn = egui::Button::new(
                                    RichText::new("+ List")
                                        .color(Color32::from_rgb(180, 195, 215))
                                        .strong()
                                        .size(11.5),
                                )
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 12))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 25)))
                                .rounding(Rounding::same(6.0));

                                let list_resp = ui.add(list_btn).on_hover_text("Add to playlist");
                                let popup_id = ui.id().with(("list_row_pl_popup", &item.video_path));
                                if list_resp.clicked() {
                                    ui.memory_mut(|mem| mem.toggle_popup(popup_id));
                                }
                                egui::popup_below_widget(ui, popup_id, &list_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                                    ui.set_min_width(130.0);
                                    if cfg.playlists.is_empty() {
                                        ui.label(RichText::new("No playlists yet").size(11.0).color(Color32::GRAY));
                                    } else {
                                        for (pl_name, _) in &cfg.playlists {
                                            if ui.button(format!("🎵 {}", pl_name)).clicked() {
                                                events.push(LibraryEvent::AddToPlaylist {
                                                    video: item.video_path.clone(),
                                                    playlist: pl_name.clone(),
                                                });
                                            }
                                        }
                                    }
                                });

                                if let Some(pl_name) = selected_playlist {
                                    let remove_btn = egui::Button::new(
                                        RichText::new("×").color(Color32::from_rgb(248, 113, 113)).size(11.0).strong()
                                    )
                                    .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 20))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 60)))
                                    .rounding(Rounding::same(6.0));

                                    if ui.add(remove_btn).on_hover_text(format!("Remove from playlist '{}'", pl_name)).clicked() {
                                        events.push(LibraryEvent::RemoveFromPlaylist {
                                            video: item.video_path.clone(),
                                            playlist: pl_name.to_string(),
                                        });
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(spacing);
                }

                if last_idx < total_items {
                    let rem = total_items - last_idx;
                    ui.allocate_space(Vec2::new(1.0, rem as f32 * row_stride));
                }
            });
        }
    });
}

// ---------------------------------------------------------------------------
// 6. Inviting Empty States & Error Banners
// ---------------------------------------------------------------------------

fn render_error_state(
    ui: &mut Ui,
    error_msg: &str,
    events: &mut Vec<LibraryEvent>,
) {
    ui.centered_and_justified(|ui| {
        Frame::none()
            .fill(Color32::from_rgb(28, 18, 22))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(180, 40, 60)))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::symmetric(32.0, 24.0))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("⚠").size(40.0));
                    ui.add_space(8.0);
                    ui.heading(
                        RichText::new("Could Not Open Directory")
                            .color(Color32::WHITE)
                            .size(17.0)
                            .strong(),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(error_msg)
                            .color(Color32::from_rgb(255, 160, 170))
                            .size(12.0),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui.button("⬆ Go Up").clicked() {
                            events.push(LibraryEvent::NavigateUp);
                        }
                        if let Some(user_dirs) = directories::UserDirs::new() {
                            if ui.button("🏠 Go Home").clicked() {
                                events.push(LibraryEvent::NavigateTo(user_dirs.home_dir().to_path_buf()));
                            }
                        }
                    });
                });
            });
    });
}

fn render_empty_state(
    ui: &mut Ui,
    lib_state: &LibraryState,
    cfg: &AppConfig,
    search_query: &mut String,
    filter_only_scripts: &mut bool,
    filter_only_favorites: &mut bool,
    selected_playlist: &mut Option<String>,
    selected_collection: &mut Option<String>,
    events: &mut Vec<LibraryEvent>,
) {
    ui.centered_and_justified(|ui| {
        Frame::none()
            .fill(Color32::from_rgb(15, 20, 32))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 38, 56)))
            .rounding(Rounding::same(14.0))
            .inner_margin(Margin::symmetric(36.0, 32.0))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    if !search_query.is_empty() || *filter_only_scripts {
                        ui.label(RichText::new("🔍").size(42.0));
                        ui.add_space(8.0);
                        ui.heading(
                            RichText::new("No Matching Videos Found")
                                .color(Color32::WHITE)
                                .size(18.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("No files match your active search or funscript filters.")
                                .color(COLOR_TEXT_MUTED)
                                .size(12.5),
                        );
                        ui.add_space(14.0);
                        let reset_btn = egui::Button::new(
                            RichText::new("Clear Filters").color(COLOR_CYAN).strong().size(12.5),
                        )
                        .fill(Color32::from_rgb(20, 30, 48))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 58, 88)))
                        .rounding(Rounding::same(8.0));

                        if ui.add(reset_btn).clicked() {
                            search_query.clear();
                            *filter_only_scripts = false;
                            events.push(LibraryEvent::SetFilterOnlyScripts(false));
                        }
                    } else if *filter_only_favorites {
                        ui.label(RichText::new("⭐").size(42.0));
                        ui.add_space(8.0);
                        ui.heading(
                            RichText::new("No Favorite Videos Yet")
                                .color(Color32::WHITE)
                                .size(18.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Click the ⭐ on any video card while browsing to add it to your favorites.")
                                .color(COLOR_TEXT_MUTED)
                                .size(12.5),
                        );
                        ui.add_space(14.0);
                        if ui.button("Browse Files").clicked() {
                            *filter_only_favorites = false;
                            events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                        }
                    } else if selected_playlist.is_some() {
                        ui.label(RichText::new("🎵").size(42.0));
                        ui.add_space(8.0);
                        ui.heading(
                            RichText::new("Playlist is Empty")
                                .color(Color32::WHITE)
                                .size(18.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Add videos to this playlist using the '+ List' button on video cards.")
                                .color(COLOR_TEXT_MUTED)
                                .size(12.5),
                        );
                        ui.add_space(14.0);
                        if ui.button("Browse Files").clicked() {
                            *selected_playlist = None;
                            events.push(LibraryEvent::SelectPlaylist(None));
                        }
                    } else if let Some(ref col_name) = *selected_collection {
                        let col_opt = cfg.get_monitored_collection(col_name);
                        let has_folders = col_opt.map(|c| !c.folders.is_empty()).unwrap_or(false);
                        let include_subs = col_opt.map(|c| c.include_subfolders).unwrap_or(true);

                        ui.label(RichText::new("📂").size(44.0));
                        ui.add_space(8.0);
                        if !has_folders {
                            ui.heading(
                                RichText::new("No Monitored Folders Yet")
                                    .color(Color32::WHITE)
                                    .size(18.0)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Add one or more folders to automatically list all videos inside them whenever you open this collection.")
                                    .color(COLOR_TEXT_MUTED)
                                    .size(12.5),
                            );
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                let add_btn = egui::Button::new(
                                    RichText::new("➕ Add Folder to Monitor...")
                                        .color(Color32::WHITE)
                                        .strong()
                                        .size(12.5),
                                )
                                .fill(Color32::from_rgb(2, 132, 199))
                                .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
                                .rounding(Rounding::same(8.0));

                                if ui.add(add_btn).clicked() {
                                    if let Some(folders) = rfd::FileDialog::new().pick_folders() {
                                        if !folders.is_empty() {
                                            events.push(LibraryEvent::AddFoldersToCollection {
                                                collection: col_name.clone(),
                                                folders,
                                            });
                                        }
                                    }
                                }

                                if lib_state.current_dir.is_dir() {
                                    let cur_name = lib_state
                                        .current_dir
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("Current");
                                    if ui.button(format!("➕ Add '{cur_name}'")).clicked() {
                                        events.push(LibraryEvent::AddFoldersToCollection {
                                            collection: col_name.clone(),
                                            folders: vec![lib_state.current_dir.clone()],
                                        });
                                    }
                                }
                            });
                        } else {
                            let folder_cnt = col_opt.map(|c| c.folders.len()).unwrap_or(0);
                            ui.heading(
                                RichText::new("No Videos Found in Monitored Folders")
                                    .color(Color32::WHITE)
                                    .size(18.0)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "Scanned {} monitored {} (subfolders: {}).",
                                    folder_cnt,
                                    if folder_cnt == 1 { "folder" } else { "folders" },
                                    if include_subs { "included" } else { "excluded" }
                                ))
                                .color(COLOR_TEXT_MUTED)
                                .size(12.5),
                            );
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                if !include_subs && ui.button("📂 Enable Subfolders").clicked() {
                                    events.push(LibraryEvent::SetCollectionIncludeSubfolders {
                                        collection: col_name.clone(),
                                        include_subfolders: true,
                                    });
                                }
                                if ui.button("➕ Add Folder...").clicked() {
                                    if let Some(folders) = rfd::FileDialog::new().pick_folders() {
                                        if !folders.is_empty() {
                                            events.push(LibraryEvent::AddFoldersToCollection {
                                                collection: col_name.clone(),
                                                folders,
                                            });
                                        }
                                    }
                                }
                                if ui.button("🔄 Refresh").clicked() {
                                    events.push(LibraryEvent::RefreshCurrentDir);
                                }
                            });
                        }
                    } else {
                        ui.label(RichText::new("📂").size(48.0));
                        ui.add_space(10.0);
                        ui.heading(
                            RichText::new("This Folder is Empty")
                                .color(Color32::WHITE)
                                .size(19.0)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "No supported video files or subfolders found in '{}'",
                                lib_state.current_dir.display()
                            ))
                            .color(COLOR_TEXT_MUTED)
                            .size(12.5),
                        );
                        ui.add_space(16.0);

                        ui.horizontal(|ui| {
                            let up_btn = egui::Button::new(
                                RichText::new("⬆ Go Up").color(Color32::WHITE).strong().size(12.5),
                            )
                            .fill(Color32::from_rgb(2, 132, 199))
                            .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
                            .rounding(Rounding::same(8.0));

                            if ui.add(up_btn).clicked() {
                                events.push(LibraryEvent::NavigateUp);
                            }

                            if let Some(user_dirs) = directories::UserDirs::new() {
                                if let Some(vids) = user_dirs.video_dir() {
                                    if ui.button("🎬 Go to Videos").clicked() {
                                        events.push(LibraryEvent::NavigateTo(vids.to_path_buf()));
                                    }
                                }
                                if ui.button("🏠 Go Home").clicked() {
                                    events.push(LibraryEvent::NavigateTo(user_dirs.home_dir().to_path_buf()));
                                }
                            }

                            if ui.button("📂 Jump to Folder...").clicked() {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    events.push(LibraryEvent::NavigateTo(folder));
                                }
                            }
                        });
                    }
                });
            });
    });
}

// ---------------------------------------------------------------------------
// 7. Filtering & Sorting Helpers
// ---------------------------------------------------------------------------

fn get_filtered_folders(
    lib_state: &LibraryState,
    query: &str,
    filter_favs: bool,
    selected_playlist: &Option<String>,
    selected_collection: &Option<String>,
) -> Vec<FolderItem> {
    if filter_favs || selected_playlist.is_some() || selected_collection.is_some() {
        return Vec::new();
    }
    let q = query.to_lowercase();
    let mut folders: Vec<FolderItem> = lib_state
        .folders
        .iter()
        .filter(|folder| q.is_empty() || folder.name.to_lowercase().contains(&q))
        .cloned()
        .collect();
    folders.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    folders
}

#[allow(clippy::too_many_arguments)]
fn get_filtered_items_cached(
    library: &Arc<LibraryManager>,
    state: &mut LibraryViewState,
    lib_state: &LibraryState,
    cfg: &AppConfig,
    query: &str,
    filter_scripts: bool,
    filter_favs: bool,
    selected_playlist: &Option<String>,
    selected_collection: &Option<String>,
) -> Vec<MediaItem> {
    let mut hasher = DefaultHasher::new();
    lib_state.revision.hash(&mut hasher);
    query.hash(&mut hasher);
    filter_scripts.hash(&mut hasher);
    filter_favs.hash(&mut hasher);
    selected_playlist.hash(&mut hasher);
    selected_collection.hash(&mut hasher);
    std::mem::discriminant(&cfg.sort_by).hash(&mut hasher);
    cfg.ai_scripts_dir.hash(&mut hasher);
    if filter_favs {
        let mut sorted_favs: Vec<&PathBuf> = cfg.favorites.iter().collect();
        sorted_favs.sort();
        sorted_favs.hash(&mut hasher);
    }
    if let Some(ref pl) = selected_playlist {
        cfg.playlists.get(pl).hash(&mut hasher);
    }
    let key = hasher.finish();

    if state.cached_filter_key == Some(key) {
        return state.cached_filtered_items.clone();
    }

    let q = query.to_lowercase();

    let base_items: Vec<MediaItem> = if filter_favs {
        cfg.favorites
            .iter()
            .filter_map(|p| library.resolve_media_item_cached(p))
            .collect()
    } else if let Some(ref pl) = selected_playlist {
        cfg.playlists
            .get(pl)
            .map(|list| {
                list.iter()
                    .filter_map(|p| library.resolve_media_item_cached(p))
                    .collect()
            })
            .unwrap_or_default()
    } else if selected_collection.is_some() {
        lib_state.collection_items.clone()
    } else {
        lib_state.items.clone()
    };

    let mut filtered: Vec<MediaItem> = base_items
        .into_iter()
        .filter(|item| {
            let matches_q = q.is_empty() || item.title.to_lowercase().contains(&q);
            let matches_script = !filter_scripts
                || item.primary_funscript.is_some()
                || item.edge_funscript.is_some()
                || item.gush_funscript.is_some();
            matches_q && matches_script
        })
        .collect();

    LibraryManager::sort_items(&mut filtered, cfg.sort_by);
    state.cached_filter_key = Some(key);
    state.cached_filtered_items = filtered.clone();
    filtered
}

fn calculate_library_stats(items: &[MediaItem]) -> (usize, f64, usize) {
    let count = items.len();
    let mut total_duration = 0.0;
    let mut synced_count = 0;
    for item in items {
        if let Some(dur) = item.duration_secs {
            total_duration += dur;
        }
        if item.primary_funscript.is_some()
            || item.edge_funscript.is_some()
            || item.gush_funscript.is_some()
        {
            synced_count += 1;
        }
    }
    (count, total_duration, synced_count)
}

fn format_total_duration(seconds: f64) -> String {
    let secs = seconds.round() as u64;
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

fn format_file_size(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_folders_grid_no_overlap() {
        let ctx = egui::Context::default();
        let full_output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(1000.0);
                let folders = vec![
                    FolderItem {
                        name: "$RECYCLE.BIN".to_string(),
                        path: PathBuf::from("/test/$RECYCLE.BIN"),
                        video_count: Some(0),
                        is_hidden: true,
                    },
                    FolderItem {
                        name: "msdownld.tmp".to_string(),
                        path: PathBuf::from("/test/msdownld.tmp"),
                        video_count: Some(0),
                        is_hidden: false,
                    },
                    FolderItem {
                        name: "Other".to_string(),
                        path: PathBuf::from("/test/Other"),
                        video_count: Some(0),
                        is_hidden: false,
                    },
                    FolderItem {
                        name: "System Volume Information".to_string(),
                        path: PathBuf::from("/test/System Volume Information"),
                        video_count: Some(0),
                        is_hidden: true,
                    },
                    FolderItem {
                        name: "Torrent".to_string(),
                        path: PathBuf::from("/test/Torrent"),
                        video_count: Some(271),
                        is_hidden: false,
                    },
                    FolderItem {
                        name: "WD_BLACK".to_string(),
                        path: PathBuf::from("/test/WD_BLACK"),
                        video_count: Some(0),
                        is_hidden: false,
                    },
                ];
                let mut events = Vec::new();
                render_folders_grid(ui, &folders, &mut events);
            });
        });

        // Find all Rect shapes painted as card backgrounds (rounding 6.0)
        let mut card_rects = Vec::new();
        for shape in &full_output.shapes {
            if let egui::epaint::Shape::Rect(rect_shape) = &shape.shape {
                if rect_shape.rounding == Rounding::same(6.0)
                    && (rect_shape.fill == Color32::from_rgb(18, 24, 38)
                        || rect_shape.fill == Color32::from_rgb(26, 36, 56))
                {
                    card_rects.push(rect_shape.rect);
                }
            }
        }

        assert_eq!(card_rects.len(), 6, "Expected 6 folder card rects");

        // Verify row 1 (cards 0..5): every card must have min.x >= previous card's max.x
        for i in 0..4 {
            let cur = card_rects[i];
            let next = card_rects[i + 1];
            assert!(
                next.min.x >= cur.max.x + 9.5,
                "Card {} overlaps Card {}! Card {}: {:?}, Card {}: {:?}",
                i + 1,
                i,
                i,
                cur,
                i + 1,
                next
            );
        }
    }

    #[test]
    fn test_video_cards_no_overlap() {
        let ctx = egui::Context::default();
        let cfg = AppConfig::default();
        let thumbnails = ThumbnailManager::new();
        let mut state = LibraryViewState::default();
        let mut events = Vec::new();

        let items = vec![
            MediaItem {
                id: "1".into(),
                title: "Short".into(),
                video_path: PathBuf::from("/v1.mp4"),
                primary_funscript: None,
                edge_funscript: None,
                gush_funscript: None,
                subtitle_path: None,
                file_size_bytes: 1024,
                modified_time_ms: 0,
                duration_secs: Some(60.0),
                available_funscripts: vec![],
                axis_scripts: std::collections::HashMap::new(),
                is_hidden: false,
            },
            MediaItem {
                id: "2".into(),
                title: "A Very Long Video Title That Truncates".into(),
                video_path: PathBuf::from("/v2.mp4"),
                primary_funscript: None,
                edge_funscript: None,
                gush_funscript: None,
                subtitle_path: None,
                file_size_bytes: 2048,
                modified_time_ms: 0,
                duration_secs: Some(120.0),
                available_funscripts: vec![],
                axis_scripts: std::collections::HashMap::new(),
                is_hidden: false,
            },
        ];

        let full_output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(1000.0);
                render_grid(
                    ctx,
                    ui,
                    &mut state,
                    &[],
                    &items,
                    &cfg,
                    &thumbnails,
                    None,
                    &mut events,
                );
            });
        });

        let mut card_rects = Vec::new();
        for shape in &full_output.shapes {
            if let egui::epaint::Shape::Rect(rect_shape) = &shape.shape {
                if rect_shape.rounding == Rounding::same(8.0)
                    && (rect_shape.fill == COLOR_CARD || rect_shape.fill == COLOR_SURFACE_HOVER)
                {
                    card_rects.push(rect_shape.rect);
                }
            }
        }

        assert_eq!(card_rects.len(), 2, "Expected 2 video card rects");
        assert!(
            card_rects[1].min.x >= card_rects[0].max.x + 11.5,
            "Video Card 2 overlaps Video Card 1! Card 0: {:?}, Card 1: {:?}",
            card_rects[0],
            card_rects[1]
        );
    }

    #[test]
    fn test_monitored_collection_view_renders_without_panic() {
        let temp_dir = std::env::temp_dir().join("funsync_test_ui_monitored_col");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let vid = temp_dir.join("clip.mp4");
        std::fs::write(&vid, b"dummy").unwrap();

        let library = LibraryManager::new(temp_dir.clone(), false, None);
        let mut cfg = AppConfig::default();
        cfg.create_monitored_collection("Inbox".to_string());
        cfg.add_folder_to_collection("Inbox", temp_dir.clone());
        library.load_monitored_collection(Some("Inbox"), std::slice::from_ref(&temp_dir), true);

        let config = Arc::new(RwLock::new(cfg));
        let thumbnails = ThumbnailManager::new();
        let metrics = LivePlaybackMetrics::default();
        let mpv_stat = MpvStatus::default();
        let mut state = LibraryViewState::default();
        let mut search = String::new();
        let mut filter_scripts = false;
        let mut filter_favs = false;
        let mut selected_pl: Option<String> = None;
        let mut selected_col: Option<String> = Some("Inbox".to_string());

        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(1100.0);
                let _events = LibraryView::render(
                    ctx,
                    ui,
                    &mut state,
                    &library,
                    &config,
                    &thumbnails,
                    &metrics,
                    &mpv_stat,
                    &mut search,
                    &mut filter_scripts,
                    &mut filter_favs,
                    &mut selected_pl,
                    &mut selected_col,
                );
            });
        });

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
