use crate::config::{AppConfig, SortOption, ViewMode};
use crate::library::{LibraryManager, LibraryState, MediaItem};
use crate::mpv_controller::MpvStatus;
use crate::sync_worker::LivePlaybackMetrics;
use crate::thumbnails::ThumbnailManager;
use crate::ui::theme::{COLOR_CARD, COLOR_CYAN, COLOR_PANEL};
use crate::ui::timeline::format_time;
use egui::{Color32, Context, Frame, Pos2, Rect, RichText, Rounding, Stroke, Ui, Vec2};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum LibraryEvent {
    PlayItem(MediaItem),
    PlayRandom,
    OpenAiDialog(PathBuf),
    ToggleFavorite(PathBuf),
    AddToPlaylist { video: PathBuf, playlist: String },
    CreatePlaylist(String),
    DeletePlaylist(String),
    AddFolder(PathBuf),
    RemoveFolder(PathBuf),
    RescanLibrary,
    SelectPlaylist(Option<String>),
    SetFilterOnlyFavorites(bool),
    SetFilterOnlyScripts(bool),
    SetSort(SortOption),
    SetViewMode(ViewMode),
    TogglePause,
    SeekAbsolute(f64),
    ReturnToPlayer,
}

pub struct LibraryViewState {
    pub sidebar_expanded: bool,
    pub new_playlist_name: String,
    pub hovered_video: Option<(PathBuf, Instant)>,
}

impl Default for LibraryViewState {
    fn default() -> Self {
        Self {
            sidebar_expanded: true,
            new_playlist_name: String::new(),
            hovered_video: None,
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
    ) -> Vec<LibraryEvent> {
        let mut events = Vec::new();
        let lib_state = library.get_state();
        let cfg = config.read().clone();

        // Check if media is currently loaded/active to show mini player
        let has_active_media = metrics.current_video_path.is_some() || mpv_stat.is_active;

        let available_space = ui.available_rect_before_wrap();
        let mini_bar_h = if has_active_media { 64.0 } else { 0.0 };

        let content_rect = Rect::from_min_max(
            available_space.min,
            Pos2::new(available_space.max.x, available_space.max.y - mini_bar_h),
        );

        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(content_rect), |ui| {
            ui.horizontal(|ui| {
                // 1. Collapsible Sidebar
                if state.sidebar_expanded {
                    egui::SidePanel::left("library_sidebar_panel")
                        .resizable(true)
                        .min_width(200.0)
                        .max_width(360.0)
                        .default_width(250.0)
                        .frame(
                            Frame::none()
                                .fill(COLOR_PANEL)
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 36, 54)))
                                .inner_margin(12.0),
                        )
                        .show_inside(ui, |ui| {
                            // Header with collapse toggle
                            ui.horizontal(|ui| {
                                ui.heading(RichText::new("📁 Library").size(16.0).strong().color(Color32::WHITE));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("◀").on_hover_text("Collapse sidebar").clicked() {
                                        state.sidebar_expanded = false;
                                    }
                                });
                            });

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(8.0);

                            // Section: Playlists
                            ui.label(RichText::new("PLAYLISTS").size(10.5).color(Color32::from_rgb(148, 163, 184)).strong());
                            ui.add_space(4.0);

                            // All Videos
                            let is_all = selected_playlist.is_none() && !*filter_only_favorites;
                            if ui.selectable_label(is_all, RichText::new("🎬 All Videos").strong()).clicked() {
                                *selected_playlist = None;
                                *filter_only_favorites = false;
                                events.push(LibraryEvent::SelectPlaylist(None));
                                events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                            }

                            // Favorites
                            let fav_count = cfg.favorites.len();
                            let fav_label = format!("⭐ Favorites ({})", fav_count);
                            if ui.selectable_label(*filter_only_favorites, RichText::new(fav_label).strong()).clicked() {
                                *filter_only_favorites = true;
                                *selected_playlist = None;
                                events.push(LibraryEvent::SetFilterOnlyFavorites(true));
                                events.push(LibraryEvent::SelectPlaylist(None));
                            }

                            ui.add_space(6.0);

                            // Custom Playlists List
                            let playlist_names: Vec<String> = cfg.playlists.keys().cloned().collect();
                            egui::ScrollArea::vertical()
                                .max_height(140.0)
                                .show(ui, |ui| {
                                    for name in &playlist_names {
                                        let count = cfg.playlists.get(name).map(|v| v.len()).unwrap_or(0);
                                        let is_sel = selected_playlist.as_deref() == Some(name) && !*filter_only_favorites;
                                        ui.horizontal(|ui| {
                                            if ui.selectable_label(is_sel, format!("🎵 {} ({})", name, count)).clicked() {
                                                *selected_playlist = Some(name.clone());
                                                *filter_only_favorites = false;
                                                events.push(LibraryEvent::SelectPlaylist(Some(name.clone())));
                                                events.push(LibraryEvent::SetFilterOnlyFavorites(false));
                                            }
                                            if ui.small_button("✖").on_hover_text("Delete playlist").clicked() {
                                                events.push(LibraryEvent::DeletePlaylist(name.clone()));
                                            }
                                        });
                                    }
                                });

                            // New Playlist Input
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut state.new_playlist_name)
                                        .hint_text("New Playlist...")
                                        .desired_width(120.0),
                                );
                                if ui.button("➕").on_hover_text("Create playlist").clicked() && !state.new_playlist_name.trim().is_empty() {
                                    let name = state.new_playlist_name.trim().to_string();
                                    events.push(LibraryEvent::CreatePlaylist(name));
                                    state.new_playlist_name.clear();
                                }
                            });

                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(8.0);

                            // Section: Watched Folders
                            ui.label(RichText::new("WATCHED FOLDERS").size(10.5).color(Color32::from_rgb(148, 163, 184)).strong());
                            ui.add_space(4.0);

                            if ui.button("➕ Add Folder...").clicked() {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    events.push(LibraryEvent::AddFolder(folder));
                                }
                            }

                            ui.add_space(4.0);
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for folder in &lib_state.watched_folders {
                                    ui.horizontal(|ui| {
                                        let folder_name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("Folder");
                                        ui.label(RichText::new(format!("📁 {}", folder_name)).strong().size(12.0));
                                        if ui.small_button("✖").on_hover_text("Remove folder").clicked() {
                                            events.push(LibraryEvent::RemoveFolder(folder.clone()));
                                        }
                                    });
                                    ui.label(RichText::new(folder.to_string_lossy()).size(10.0).color(Color32::from_rgb(120, 130, 150)));
                                    ui.add_space(3.0);
                                }
                            });

                            ui.add_space(8.0);
                            if ui.button("🔄 Rescan Folders").clicked() {
                                events.push(LibraryEvent::RescanLibrary);
                            }
                        });
                } else {
                    // Collapsed narrow sidebar with expand button
                    ui.allocate_ui(Vec2::new(32.0, ui.available_height()), |ui| {
                        Frame::none()
                            .fill(COLOR_PANEL)
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(26, 36, 54)))
                            .inner_margin(4.0)
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    if ui.button("▶").on_hover_text("Expand sidebar").clicked() {
                                        state.sidebar_expanded = true;
                                    }
                                });
                            });
                    });
                }

                // 2. Main Media Browser Area
                ui.vertical(|ui| {
                    // Modern Toolbar
                    ui.horizontal_wrapped(|ui| {
                        // Search bar
                        ui.label(RichText::new("🔍").size(14.0));
                        ui.add(
                            egui::TextEdit::singleline(search_query)
                                .hint_text("Search library videos...")
                                .desired_width(220.0),
                        );
                        if !search_query.is_empty() {
                            if ui.small_button("✖").clicked() {
                                search_query.clear();
                            }
                        }

                        ui.separator();

                        // Filter Pills
                        if ui.selectable_label(*filter_only_scripts, "⚡ Scripts Only").clicked() {
                            *filter_only_scripts = !*filter_only_scripts;
                            events.push(LibraryEvent::SetFilterOnlyScripts(*filter_only_scripts));
                        }

                        if ui.selectable_label(*filter_only_favorites, "⭐ Favorites").clicked() {
                            *filter_only_favorites = !*filter_only_favorites;
                            events.push(LibraryEvent::SetFilterOnlyFavorites(*filter_only_favorites));
                        }

                        ui.separator();

                        // Sort dropdown
                        let cur_sort = cfg.sort_by;
                        egui::ComboBox::from_id_salt("lib_sort_by_combo")
                            .selected_text(format!("↕ {}", cur_sort.display_name()))
                            .show_ui(ui, |ui| {
                                for &opt in &SortOption::ALL {
                                    if ui.selectable_label(cur_sort == opt, opt.display_name()).clicked() {
                                        events.push(LibraryEvent::SetSort(opt));
                                    }
                                }
                            });

                        ui.separator();

                        // View mode switcher (Grid / List)
                        let cur_view = cfg.view_mode;
                        if ui.selectable_label(cur_view == ViewMode::Grid, "⊞ Grid").clicked() {
                            events.push(LibraryEvent::SetViewMode(ViewMode::Grid));
                        }
                        if ui.selectable_label(cur_view == ViewMode::List, "☰ List").clicked() {
                            events.push(LibraryEvent::SetViewMode(ViewMode::List));
                        }

                        ui.separator();

                        // Shuffle play button
                        let shuffle_btn = egui::Button::new(
                            RichText::new("🔀 Shuffle Play")
                                .color(COLOR_CYAN)
                                .strong()
                                .size(12.0),
                        )
                        .fill(Color32::from_rgba_unmultiplied(0, 240, 255, 20))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 240, 255, 60)))
                        .rounding(Rounding::same(8.0));

                        if ui.add(shuffle_btn).clicked() {
                            events.push(LibraryEvent::PlayRandom);
                        }
                    });

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Filter items
                    let active_items = get_filtered_items(&lib_state, &cfg, search_query, *filter_only_scripts, *filter_only_favorites, selected_playlist);

                    if active_items.is_empty() {
                        ui.centered_and_justified(|ui| {
                            if lib_state.watched_folders.is_empty() {
                                ui.label(
                                    RichText::new("No media folders added yet.\nClick '+ Add Folder' on the left sidebar to add your video library.")
                                        .color(Color32::GRAY)
                                        .size(14.0),
                                );
                            } else {
                                ui.label(RichText::new("No videos matching your search filter.").color(Color32::GRAY).size(14.0));
                            }
                        });
                    } else {
                        match cfg.view_mode {
                            ViewMode::Grid => {
                                render_grid(ctx, ui, state, &active_items, &cfg, thumbnails, &mut events);
                            }
                            ViewMode::List => {
                                render_list(ctx, ui, state, &active_items, &cfg, thumbnails, &mut events);
                            }
                        }
                    }
                });
            });
        });

        // 3. Floating Mini-Player Bar when media is active
        if has_active_media {
            let mini_w = (available_space.width() - 40.0).clamp(400.0, 1100.0);
            let mini_rect = Rect::from_center_size(
                Pos2::new(available_space.center().x, available_space.max.y - 36.0),
                Vec2::new(mini_w, 56.0),
            );

            let painter = ui.painter();
            painter.rect_filled(mini_rect, 14.0, Color32::from_rgba_unmultiplied(12, 16, 26, 240));
            painter.rect_stroke(mini_rect, 14.0, Stroke::new(1.0_f32, Color32::from_white_alpha(45)));

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(mini_rect.shrink(8.0)), |mini_ui| {
                mini_ui.horizontal_centered(|ui| {
                    // Play / Pause button
                    let play_icon = if mpv_stat.paused { "▶" } else { "⏸" };
                    let play_btn = egui::Button::new(RichText::new(play_icon).color(Color32::WHITE).size(15.0).strong())
                        .fill(Color32::from_rgb(2, 132, 199))
                        .rounding(Rounding::same(8.0));

                    if ui.add(play_btn).clicked() {
                        events.push(LibraryEvent::TogglePause);
                    }

                    ui.add_space(4.0);

                    // Title & Timecode
                    let cur_secs = mpv_stat.position_secs.max(0.0);
                    let dur_secs = if mpv_stat.duration_secs > 0.0 { mpv_stat.duration_secs } else { (metrics.duration_ms as f64 / 1000.0).max(1.0) };
                    let time_str = format!("{} / {}", format_time(cur_secs), format_time(dur_secs));

                    let title_w = (ui.available_width() - 440.0).max(80.0);
                    ui.allocate_ui_with_layout(Vec2::new(title_w, ui.available_height()), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&metrics.current_title).strong().size(13.0).color(Color32::WHITE)).truncate());
                    });

                    ui.label(RichText::new(time_str).size(11.0).color(Color32::from_rgb(148, 163, 184)));

                    // Mini Scrub Bar
                    let progress = (cur_secs / dur_secs).clamp(0.0, 1.0) as f32;
                    let (bar_rect, bar_resp) = ui.allocate_exact_size(Vec2::new(100.0, 8.0), egui::Sense::click_and_drag());
                    ui.painter().rect_filled(bar_rect, 4.0, Color32::from_rgb(30, 41, 59));
                    let fill_w = bar_rect.width() * progress;
                    ui.painter().rect_filled(Rect::from_min_max(bar_rect.min, Pos2::new(bar_rect.min.x + fill_w, bar_rect.max.y)), 4.0, COLOR_CYAN);
                    if bar_resp.clicked() || bar_resp.dragged() {
                        if let Some(pos) = bar_resp.interact_pointer_pos() {
                            let pct = ((pos.x - bar_rect.min.x) / bar_rect.width()).clamp(0.0, 1.0);
                            events.push(LibraryEvent::SeekAbsolute(pct as f64 * dur_secs));
                        }
                    }

                    // Right Actions
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let open_btn = egui::Button::new(
                            RichText::new("🎬 Cinema Player ↗").color(Color32::WHITE).strong().size(12.0)
                        )
                        .fill(Color32::from_rgb(3, 105, 161))
                        .stroke(Stroke::new(1.0_f32, COLOR_CYAN))
                        .rounding(Rounding::same(10.0));

                        if ui.add(open_btn).on_hover_text("Open Cinema Player View").clicked() {
                            events.push(LibraryEvent::ReturnToPlayer);
                        }

                        // Mini motor gauges
                        let e1_pct = (metrics.edge_m1_power * 100.0).round() as u8;
                        let e2_pct = (metrics.edge_m2_power * 100.0).round() as u8;
                        let g1_pct = (metrics.gush_m1_power * 100.0).round() as u8;
                        ui.label(RichText::new(format!("E1:{}% E2:{}% G:{}%", e1_pct, e2_pct, g1_pct)).size(10.5).color(Color32::from_rgb(0, 240, 255)));
                    });
                });
            });
        }

        events
    }
}

fn get_filtered_items(
    lib_state: &LibraryState,
    cfg: &AppConfig,
    query: &str,
    filter_scripts: bool,
    filter_favs: bool,
    selected_playlist: &Option<String>,
) -> Vec<MediaItem> {
    let q = query.to_lowercase();
    let mut filtered: Vec<MediaItem> = lib_state
        .items
        .iter()
        .filter(|item| {
            let matches_q = q.is_empty() || item.title.to_lowercase().contains(&q);
            let matches_script = !filter_scripts
                || item.primary_funscript.is_some()
                || item.edge_funscript.is_some()
                || item.gush_funscript.is_some();
            let matches_fav = !filter_favs || cfg.favorites.contains(&item.video_path);

            let matches_playlist = match selected_playlist {
                Some(name) => cfg
                    .playlists
                    .get(name)
                    .map(|list| list.contains(&item.video_path))
                    .unwrap_or(false),
                None => true,
            };

            matches_q && matches_script && matches_fav && matches_playlist
        })
        .cloned()
        .collect();

    LibraryManager::sort_items(&mut filtered, cfg.sort_by);
    filtered
}

fn render_grid(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut LibraryViewState,
    items: &[MediaItem],
    cfg: &AppConfig,
    thumbnails: &Arc<ThumbnailManager>,
    events: &mut Vec<LibraryEvent>,
) {
    let available_width = ui.available_width().max(200.0);
    let min_card_width = 240.0;
    let spacing = 12.0;
    let cols = (((available_width + spacing) / (min_card_width + spacing)).floor() as usize).max(1);
    let card_width = ((available_width - (cols as f32 - 1.0) * spacing) / cols as f32).max(min_card_width);
    let img_height = (card_width * 0.5625).clamp(110.0, 190.0);
    let card_height = img_height + 96.0;

    egui::ScrollArea::vertical().show(ui, |ui| {
        for chunk in items.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                for (i, item) in chunk.iter().enumerate() {
                    thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

                    ui.vertical(|ui| {
                        Frame::none()
                            .fill(COLOR_CARD)
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.set_width(card_width);
                                ui.set_height(card_height);

                                // Thumbnail Area
                                let img_rect_size = Vec2::new(card_width - 4.0, img_height);
                                let (rect, resp) = ui.allocate_exact_size(img_rect_size, egui::Sense::click());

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

                                let tex = if is_hovered && hover_elapsed.as_millis() > 100 {
                                    thumbnails.get_hover_texture(ctx, &item.video_path, hover_elapsed)
                                } else {
                                    thumbnails.get_poster_texture(ctx, &item.video_path)
                                };

                                if let Some(texture) = tex {
                                    ui.painter().image(
                                        texture.id(),
                                        rect,
                                        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    ui.painter().rect_filled(rect, 6.0, Color32::from_rgb(25, 25, 30));
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "🎬 Video",
                                        egui::FontId::proportional(14.0),
                                        Color32::GRAY,
                                    );
                                }

                                // Duration pill
                                if let Some(dur) = item.duration_secs {
                                    let dur_str = format_time(dur);
                                    let dur_pos = Pos2::new(rect.max.x - 6.0, rect.max.y - 6.0);
                                    let dur_rect = Rect::from_min_max(
                                        Pos2::new(dur_pos.x - 38.0, dur_pos.y - 15.0),
                                        dur_pos,
                                    );
                                    ui.painter().rect_filled(dur_rect, 4.0, Color32::from_black_alpha(200));
                                    ui.painter().text(
                                        dur_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        dur_str,
                                        egui::FontId::monospace(10.0),
                                        Color32::WHITE,
                                    );
                                }

                                if resp.clicked() {
                                    events.push(LibraryEvent::PlayItem(item.clone()));
                                }

                                ui.add_space(4.0);

                                // Title
                                let title_label = ui.add(
                                    egui::Label::new(RichText::new(&item.title).size(13.0).strong().color(Color32::WHITE))
                                        .truncate(),
                                );
                                title_label.on_hover_text(&item.title);

                                // Badges
                                ui.horizontal(|ui| {
                                    if item.available_funscripts.len() > 1 {
                                        ui.label(RichText::new(format!("[⚡ {} Scripts]", item.available_funscripts.len())).size(10.0).color(Color32::from_rgb(52, 211, 153)).strong());
                                    } else if item.primary_funscript.is_some() {
                                        ui.label(RichText::new("[⚡ Script]").size(10.0).color(Color32::from_rgb(52, 211, 153)).strong());
                                    }
                                    if item.edge_funscript.is_some() {
                                        ui.label(RichText::new("[Edge]").size(10.0).color(Color32::from_rgb(245, 158, 11)).strong());
                                    }
                                    if item.gush_funscript.is_some() {
                                        ui.label(RichText::new("[Gush]").size(10.0).color(Color32::from_rgb(244, 63, 94)).strong());
                                    }
                                });

                                ui.add_space(4.0);

                                // Action Buttons
                                ui.horizontal(|ui| {
                                    if ui.button(RichText::new("▶ Play").strong()).clicked() {
                                        events.push(LibraryEvent::PlayItem(item.clone()));
                                    }

                                    if ui.button(RichText::new("✨ AI").color(COLOR_CYAN)).on_hover_text("Generate beat-synced funscript with AI").clicked() {
                                        events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
                                    }

                                    let is_fav = cfg.favorites.contains(&item.video_path);
                                    let fav_icon = if is_fav { "★" } else { "☆" };
                                    let fav_col = if is_fav { Color32::GOLD } else { Color32::GRAY };
                                    if ui.button(RichText::new(fav_icon).color(fav_col)).clicked() {
                                        events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
                                    }

                                    // Add to Playlist dropdown
                                    let mut add_to_playlist = None;
                                    egui::ComboBox::from_id_salt(format!("grid_card_pl_{}_{}", chunk.len(), i))
                                        .selected_text("+ List")
                                        .show_ui(ui, |ui| {
                                            for (pl_name, _) in &cfg.playlists {
                                                if ui.selectable_label(false, pl_name).clicked() {
                                                    add_to_playlist = Some(pl_name.clone());
                                                }
                                            }
                                        });

                                    if let Some(target_pl) = add_to_playlist {
                                        events.push(LibraryEvent::AddToPlaylist {
                                            video: item.video_path.clone(),
                                            playlist: target_pl,
                                        });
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

fn render_list(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut LibraryViewState,
    items: &[MediaItem],
    cfg: &AppConfig,
    thumbnails: &Arc<ThumbnailManager>,
    events: &mut Vec<LibraryEvent>,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (i, item) in items.iter().enumerate() {
            thumbnails.ensure_thumbnails(ctx, &item.video_path, item.duration_secs);

            Frame::none()
                .fill(COLOR_CARD)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                .rounding(Rounding::same(8.0))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // Small Thumbnail (80x50)
                        let img_size = Vec2::new(80.0, 50.0);
                        let (rect, resp) = ui.allocate_exact_size(img_size, egui::Sense::click());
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

                        let tex = if is_hovered && hover_elapsed.as_millis() > 100 {
                            thumbnails.get_hover_texture(ctx, &item.video_path, hover_elapsed)
                        } else {
                            thumbnails.get_poster_texture(ctx, &item.video_path)
                        };

                        if let Some(texture) = tex {
                            ui.painter().image(
                                texture.id(),
                                rect,
                                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(25, 25, 30));
                        }

                        if resp.clicked() {
                            events.push(LibraryEvent::PlayItem(item.clone()));
                        }

                        ui.add_space(8.0);

                        // Metadata Column
                        let meta_w = (ui.available_width() - 300.0).max(100.0);
                        ui.allocate_ui_with_layout(Vec2::new(meta_w, ui.available_height()), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            ui.add(egui::Label::new(RichText::new(&item.title).size(14.0).strong().color(Color32::WHITE)).truncate())
                                .on_hover_text(&item.title);
                            ui.horizontal(|ui| {
                                if let Some(dur) = item.duration_secs {
                                    ui.label(RichText::new(format_time(dur)).size(11.0).color(Color32::from_rgb(148, 163, 184)));
                                }
                                let size_mb = item.file_size_bytes as f64 / (1024.0 * 1024.0);
                                ui.label(RichText::new(format!("{:.1} MB", size_mb)).size(11.0).color(Color32::GRAY));

                                if item.available_funscripts.len() > 1 {
                                    ui.label(RichText::new(format!("[⚡ {} Scripts]", item.available_funscripts.len())).size(10.0).color(Color32::from_rgb(52, 211, 153)).strong());
                                } else if item.primary_funscript.is_some() {
                                    ui.label(RichText::new("[Script]").size(10.0).color(Color32::from_rgb(52, 211, 153)).strong());
                                }
                                if item.edge_funscript.is_some() {
                                    ui.label(RichText::new("[Edge]").size(10.0).color(Color32::from_rgb(245, 158, 11)).strong());
                                }
                                if item.gush_funscript.is_some() {
                                    ui.label(RichText::new("[Gush]").size(10.0).color(Color32::from_rgb(244, 63, 94)).strong());
                                }
                            });
                        });

                        // Right Actions
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(RichText::new("▶ Play").strong()).clicked() {
                                events.push(LibraryEvent::PlayItem(item.clone()));
                            }

                            if ui.button(RichText::new("✨ AI").color(COLOR_CYAN)).on_hover_text("Generate beat-synced funscript with AI").clicked() {
                                events.push(LibraryEvent::OpenAiDialog(item.video_path.clone()));
                            }

                            let is_fav = cfg.favorites.contains(&item.video_path);
                            let fav_icon = if is_fav { "★" } else { "☆" };
                            let fav_col = if is_fav { Color32::GOLD } else { Color32::GRAY };
                            if ui.button(RichText::new(fav_icon).color(fav_col)).clicked() {
                                events.push(LibraryEvent::ToggleFavorite(item.video_path.clone()));
                            }

                            let mut add_to_playlist = None;
                            egui::ComboBox::from_id_salt(format!("list_card_pl_{}", i))
                                .selected_text("+ List")
                                .show_ui(ui, |ui| {
                                    for (pl_name, _) in &cfg.playlists {
                                        if ui.selectable_label(false, pl_name).clicked() {
                                            add_to_playlist = Some(pl_name.clone());
                                        }
                                    }
                                });

                            if let Some(target_pl) = add_to_playlist {
                                events.push(LibraryEvent::AddToPlaylist {
                                    video: item.video_path.clone(),
                                    playlist: target_pl,
                                });
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
    });
}
