use crate::app_controller::{
    build_continue_watching_items, calculate_library_stats, filter_and_sort_items,
    format_file_size, format_total_duration, LibrarySidebarSection, MediaFilter,
};
use crate::config::{AppConfig, SortOption, ViewMode};
use crate::library::{
    get_mounted_drives, get_system_places, is_audio_file, LibraryManager, LibraryState, MediaItem,
};
use crate::thumbnails::ThumbnailManager;
use crate::ui::theme::{cropped_texture_from_decoded_image, texture_from_decoded_image};
use crate::ui::timeline::format_time;
use gtk4::gio;
use gtk4::glib;
use gtk4::gdk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// User actions emitted by [`LibraryView`] to the central application window controller.
#[derive(Debug, Clone)]
pub enum LibraryEvent {
    PlayItem {
        item: MediaItem,
        queue: Vec<MediaItem>,
        resume_pos: Option<f64>,
    },
    EnqueueNext(MediaItem),
    OpenFileDialog,
    OpenSettings,
    SelectSection(LibrarySidebarSection),
    NavigateTo(PathBuf),
    NavigateBack,
    NavigateForward,
    NavigateUp,
    Refresh,
    TogglePinFolder(PathBuf),
    CreateCollection(String),
    DeleteCollection(String),
    AddFolderToCollection(String),
    SetCollectionSubfolders(String, bool),
    GenerateMissingAiScripts(String),
    CreatePlaylist(String),
    DeletePlaylist(String),
    AddToPlaylist(String, PathBuf),
    RemoveFromPlaylist(String, PathBuf),
    ToggleFavorite(PathBuf),
    SetViewMode(ViewMode),
    SetSortOption(SortOption),
    OpenAiDialogFor(MediaItem),
    MiniPlayerTogglePause,
    MiniPlayerStop,
    MiniPlayerOpenCinema,
    RevealInFileManager(PathBuf),
}

type LibraryCallback = Rc<RefCell<Option<Box<dyn Fn(LibraryEvent)>>>>;
type ConfirmCallback = Box<dyn FnOnce(&Rc<LibraryView>)>;

#[derive(Clone, PartialEq, Eq)]
struct SidebarSig {
    section: LibrarySidebarSection,
    favorites_count: usize,
    recent_count: usize,
    pinned: Vec<PathBuf>,
    collections: Vec<(String, usize, bool)>,
    playlists: Vec<(String, usize)>,
}

#[derive(Clone, PartialEq)]
struct ContentSig {
    section: LibrarySidebarSection,
    revision: u64,
    dir: PathBuf,
    search_query: String,
    filter: MediaFilter,
    sort_by: SortOption,
    view_mode: ViewMode,
    favorites_len: usize,
    recent_files: Vec<PathBuf>,
    resume_len: usize,
    resume_max_updated: i64,
    collection_sig: Vec<(String, Vec<PathBuf>, bool)>,
    playlist_sig: Vec<(String, Vec<PathBuf>)>,
}

struct PosterSlot {
    video_path: PathBuf,
    picture: gtk4::Picture,
    placeholder: gtk4::Image,
    cached_texture: Rc<RefCell<Option<gdk::MemoryTexture>>>,
    loaded: bool,
}

struct MiniPlayerCache {
    path: PathBuf,
    thumb_loaded: bool,
    title: String,
    sub_text: String,
    paused: bool,
    has_script: bool,
    progress_milli: i32,
}

/// Adwaita NavigationSplitView Library Hub with Home Continue-Watching shelves, folder explorer,
/// storyboard hover scrubbing cards, right-click context popovers, and a floating cinema pill.
pub struct LibraryView {
    split_view: adw::NavigationSplitView,
    sidebar_list: gtk4::ListBox,
    back_btn: gtk4::Button,
    forward_btn: gtk4::Button,
    up_btn: gtk4::Button,
    header_stack: gtk4::Stack,
    breadcrumb_box: gtk4::Box,
    path_entry: gtk4::Entry,
    edit_path_btn: gtk4::ToggleButton,
    search_bar: gtk4::SearchBar,
    search_entry: gtk4::SearchEntry,
    filter_btn: gtk4::MenuButton,
    sort_btn: gtk4::MenuButton,
    view_mode_btn: gtk4::Button,
    pin_folder_btn: gtk4::ToggleButton,
    subheader_stats: gtk4::Label,
    subheader_actions: gtk4::Box,
    content_box: gtk4::Box,

    // Floating Cinema Pill Mini-Player
    mini_revealer: gtk4::Revealer,
    mini_progress: gtk4::ProgressBar,
    mini_thumb: gtk4::Picture,
    mini_placeholder: gtk4::Image,
    mini_title: gtk4::Label,
    mini_sync_badge: gtk4::Box,
    mini_sub: gtk4::Label,
    mini_play_btn: gtk4::Button,
    mini_stop_btn: gtk4::Button,
    mini_open_btn: gtk4::Button,

    active_section: RefCell<LibrarySidebarSection>,
    search_query: RefCell<String>,
    active_filter: Cell<MediaFilter>,
    filter_checks: RefCell<Vec<(MediaFilter, gtk4::Image)>>,
    sort_checks: RefCell<Vec<(SortOption, gtk4::Image)>>,
    sync_guard: Rc<Cell<bool>>,
    on_event: LibraryCallback,

    last_sidebar_sig: RefCell<Option<SidebarSig>>,
    last_content_sig: RefCell<Option<ContentSig>>,
    poster_slots: RefCell<Vec<PosterSlot>>,
    last_mini_state: RefCell<Option<MiniPlayerCache>>,
    last_playlists_snapshot: RefCell<Vec<String>>,
    last_favorites_snapshot: RefCell<HashSet<PathBuf>>,
    thumbnails: Arc<ThumbnailManager>,
    library: Arc<LibraryManager>,
}

impl LibraryView {
    pub fn new(
        initial_cfg: &AppConfig,
        library: Arc<LibraryManager>,
        thumbnails: Arc<ThumbnailManager>,
    ) -> Rc<Self> {
        let sync_guard = Rc::new(Cell::new(false));
        let on_event: LibraryCallback = Rc::new(RefCell::new(None));

        // ===== SIDEBAR PANE =====
        let sidebar_toolbar = adw::ToolbarView::new();
        let sidebar_header = adw::HeaderBar::new();
        sidebar_header.set_title_widget(Some(&gtk4::Label::new(Some("FunSync"))));

        let new_menu_btn = gtk4::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Collection or Playlist")
            .build();
        new_menu_btn.add_css_class("flat");
        sidebar_header.pack_end(&new_menu_btn);
        sidebar_toolbar.add_top_bar(&sidebar_header);

        let sidebar_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        let sidebar_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .build();
        sidebar_list.add_css_class("navigation-sidebar");
        sidebar_scroll.set_child(Some(&sidebar_list));
        sidebar_toolbar.set_content(Some(&sidebar_scroll));

        let sidebar_page = adw::NavigationPage::builder()
            .title("Library")
            .child(&sidebar_toolbar)
            .build();

        // ===== CONTENT PANE =====
        let content_toolbar = adw::ToolbarView::new();
        let header_bar = adw::HeaderBar::new();

        // History buttons
        let nav_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        nav_box.add_css_class("linked");
        let back_btn = gtk4::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Back")
            .build();
        let forward_btn = gtk4::Button::builder()
            .icon_name("go-next-symbolic")
            .tooltip_text("Forward")
            .build();
        let up_btn = gtk4::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Parent Folder")
            .build();
        nav_box.append(&back_btn);
        nav_box.append(&forward_btn);
        nav_box.append(&up_btn);
        header_bar.pack_start(&nav_box);

        // Center Title / Breadcrumb <-> Path Entry Stack
        let title_wrap = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .build();
        let header_stack = gtk4::Stack::builder()
            .hexpand(true)
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .transition_duration(120)
            .build();
        let breadcrumb_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .hexpand(true)
            .build();
        let breadcrumb_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk4::Align::Center)
            .build();
        breadcrumb_scroll.set_child(Some(&breadcrumb_box));
        header_stack.add_named(&breadcrumb_scroll, Some("crumbs"));

        let path_entry = gtk4::Entry::builder()
            .hexpand(true)
            .placeholder_text("Enter directory path...")
            .build();
        header_stack.add_named(&path_entry, Some("entry"));
        header_stack.set_visible_child_name("crumbs");

        let edit_path_btn = gtk4::ToggleButton::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit Path (Ctrl+L)")
            .build();
        edit_path_btn.add_css_class("flat");

        title_wrap.append(&header_stack);
        title_wrap.append(&edit_path_btn);
        header_bar.set_title_widget(Some(&title_wrap));

        // Right Header Actions
        let settings_btn = gtk4::Button::builder()
            .icon_name("preferences-system-symbolic")
            .tooltip_text("Preferences (Ctrl+,)")
            .build();
        let open_file_btn = gtk4::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text("Open Media File (Ctrl+O)")
            .build();
        let view_mode_btn = gtk4::Button::builder()
            .icon_name(match initial_cfg.view_mode {
                ViewMode::Grid => "view-list-symbolic",
                ViewMode::List => "view-grid-symbolic",
            })
            .tooltip_text("Toggle Grid / List View")
            .build();
        let sort_btn = gtk4::MenuButton::builder()
            .icon_name("view-sort-descending-symbolic")
            .tooltip_text("Sort Media")
            .build();
        let filter_btn = gtk4::MenuButton::builder()
            .icon_name("funnel-symbolic")
            .tooltip_text("Filter Script Status")
            .build();
        let search_btn = gtk4::ToggleButton::builder()
            .icon_name("edit-find-symbolic")
            .tooltip_text("Search Library (Ctrl+F)")
            .build();

        header_bar.pack_end(&settings_btn);
        header_bar.pack_end(&open_file_btn);
        header_bar.pack_end(&view_mode_btn);
        header_bar.pack_end(&sort_btn);
        header_bar.pack_end(&filter_btn);
        header_bar.pack_end(&search_btn);
        content_toolbar.add_top_bar(&header_bar);

        // Slide-Down GtkSearchBar
        let search_entry = gtk4::SearchEntry::builder()
            .placeholder_text("Filter videos by title or filename...")
            .width_request(340)
            .build();
        let search_bar = gtk4::SearchBar::builder()
            .child(&search_entry)
            .show_close_button(true)
            .build();
        search_bar.connect_entry(&search_entry);
        search_btn
            .bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();
        content_toolbar.add_top_bar(&search_bar);

        // Main Scrolled Content
        let main_vbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .build();

        // Contextual Subheader Bar (Stats + Pin / Refresh / Collection actions)
        let subheader = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .margin_start(18)
            .margin_end(18)
            .margin_top(10)
            .margin_bottom(4)
            .build();
        let subheader_stats = gtk4::Label::builder()
            .label("Loading...")
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .build();
        subheader_stats.add_css_class("dim-caption");

        let subheader_actions = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let pin_folder_btn = gtk4::ToggleButton::builder()
            .icon_name("bookmark-new-symbolic")
            .tooltip_text("Pin current folder to sidebar")
            .build();
        pin_folder_btn.add_css_class("flat");
        let refresh_btn = gtk4::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Refresh folder")
            .build();
        refresh_btn.add_css_class("flat");

        subheader.append(&subheader_stats);
        subheader.append(&subheader_actions);
        subheader.append(&pin_folder_btn);
        subheader.append(&refresh_btn);
        main_vbox.append(&subheader);

        let content_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        let content_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(18)
            .margin_start(18)
            .margin_end(18)
            .margin_top(8)
            .margin_bottom(24)
            .build();
        content_scroll.set_child(Some(&content_box));

        let content_overlay = gtk4::Overlay::builder()
            .vexpand(true)
            .hexpand(true)
            .build();
        content_overlay.set_child(Some(&content_scroll));

        // Floating Cinema Pill inside GtkRevealer overlaid at the bottom center
        let mini_revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideUp)
            .transition_duration(180)
            .reveal_child(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::End)
            .margin_start(18)
            .margin_end(18)
            .margin_bottom(16)
            .build();

        let mini_pill = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(0)
            .build();
        mini_pill.add_css_class("mini-player-pill");
        mini_pill.set_overflow(gtk4::Overflow::Hidden);

        let mini_progress = gtk4::ProgressBar::builder()
            .fraction(0.0)
            .hexpand(true)
            .build();
        mini_progress.add_css_class("mini-player-progress");
        mini_pill.append(&mini_progress);

        let mini_bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(12)
            .build();
        mini_bar.add_css_class("mini-player-pill-body");

        // Fixed 16:9 thumbnail frame; Picture is unmeasured so portrait/tall posters never bloat the pill.
        let mini_thumb_frame = gtk4::Overlay::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .tooltip_text("Return to Cinema")
            .build();
        mini_thumb_frame.add_css_class("thumb-frame");
        mini_thumb_frame.set_overflow(gtk4::Overflow::Hidden);
        mini_thumb_frame.set_cursor_from_name(Some("pointer"));

        let mini_thumb_spacer = gtk4::Box::builder()
            .width_request(72)
            .height_request(40)
            .hexpand(false)
            .vexpand(false)
            .build();
        let mini_placeholder = gtk4::Image::builder()
            .icon_name("video-x-generic-symbolic")
            .pixel_size(20)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .can_target(false)
            .build();
        mini_placeholder.add_css_class("thumb-placeholder-icon");
        let mini_thumb = gtk4::Picture::builder()
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Fill)
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .can_target(false)
            .build();

        mini_thumb_frame.set_child(Some(&mini_thumb_spacer));
        mini_thumb_frame.add_overlay(&mini_placeholder);
        mini_thumb_frame.set_measure_overlay(&mini_placeholder, false);
        mini_thumb_frame.add_overlay(&mini_thumb);
        mini_thumb_frame.set_measure_overlay(&mini_thumb, false);
        mini_thumb_frame.set_clip_overlay(&mini_thumb, true);

        let mini_text = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        mini_text.set_cursor_from_name(Some("pointer"));

        let mini_title_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let mini_title = gtk4::Label::builder()
            .label("")
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .single_line_mode(true)
            .width_chars(20)
            .max_width_chars(38)
            .build();
        mini_title.add_css_class("heading");

        let mini_sync_badge = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(3)
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        mini_sync_badge.add_css_class("badge-pill");
        mini_sync_badge.add_css_class("badge-script");
        mini_sync_badge.append(&gtk4::Image::from_icon_name("funsync-script-symbolic"));
        mini_sync_badge.append(&gtk4::Label::new(Some("SYNC")));

        mini_title_row.append(&mini_title);
        mini_title_row.append(&mini_sync_badge);

        let mini_sub = gtk4::Label::builder()
            .label("0:00 / 0:00")
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        mini_sub.add_css_class("dim-caption");
        mini_sub.add_css_class("numeric-tabular");
        mini_text.append(&mini_title_row);
        mini_text.append(&mini_sub);

        let mini_play_btn = gtk4::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Play / Pause")
            .valign(gtk4::Align::Center)
            .build();
        mini_play_btn.add_css_class("circular");
        mini_play_btn.add_css_class("mini-play-btn");

        let mini_stop_btn = gtk4::Button::builder()
            .icon_name("media-playback-stop-symbolic")
            .tooltip_text("Stop Playback")
            .valign(gtk4::Align::Center)
            .build();
        mini_stop_btn.add_css_class("circular");
        mini_stop_btn.add_css_class("flat");

        let open_content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk4::Align::Center)
            .build();
        open_content.append(&gtk4::Image::from_icon_name("view-fullscreen-symbolic"));
        open_content.append(&gtk4::Label::new(Some("Return to Cinema")));

        let mini_open_btn = gtk4::Button::builder()
            .child(&open_content)
            .tooltip_text("Return to Cinema")
            .valign(gtk4::Align::Center)
            .build();
        mini_open_btn.add_css_class("suggested-action");
        mini_open_btn.add_css_class("mini-cinema-btn");

        mini_bar.append(&mini_thumb_frame);
        mini_bar.append(&mini_text);
        mini_bar.append(&mini_play_btn);
        mini_bar.append(&mini_stop_btn);
        mini_bar.append(&mini_open_btn);
        mini_pill.append(&mini_bar);
        mini_revealer.set_child(Some(&mini_pill));

        content_overlay.add_overlay(&mini_revealer);
        content_overlay.set_measure_overlay(&mini_revealer, false);
        main_vbox.append(&content_overlay);

        content_toolbar.set_content(Some(&main_vbox));
        let content_page = adw::NavigationPage::builder()
            .title("Media")
            .child(&content_toolbar)
            .build();

        let split_view = adw::NavigationSplitView::builder()
            .min_sidebar_width(230.0)
            .max_sidebar_width(290.0)
            .sidebar_width_fraction(0.24)
            .sidebar(&sidebar_page)
            .content(&content_page)
            .build();

        let initial_section = if initial_cfg.resume_history.is_empty() {
            LibrarySidebarSection::Folder(initial_cfg.get_initial_dir())
        } else {
            LibrarySidebarSection::Home
        };

        let view = Rc::new(Self {
            split_view,
            sidebar_list,
            back_btn,
            forward_btn,
            up_btn,
            header_stack,
            breadcrumb_box,
            path_entry,
            edit_path_btn,
            search_bar,
            search_entry,
            filter_btn,
            sort_btn,
            view_mode_btn,
            pin_folder_btn,
            subheader_stats,
            subheader_actions,
            content_box,
            mini_revealer,
            mini_progress,
            mini_thumb,
            mini_placeholder,
            mini_title,
            mini_sync_badge,
            mini_sub,
            mini_play_btn,
            mini_stop_btn,
            mini_open_btn: mini_open_btn.clone(),
            active_section: RefCell::new(initial_section),
            search_query: RefCell::new(String::new()),
            active_filter: Cell::new(MediaFilter::All),
            filter_checks: RefCell::new(Vec::new()),
            sort_checks: RefCell::new(Vec::new()),
            sync_guard,
            on_event,
            last_sidebar_sig: RefCell::new(None),
            last_content_sig: RefCell::new(None),
            poster_slots: RefCell::new(Vec::new()),
            last_mini_state: RefCell::new(None),
            last_playlists_snapshot: RefCell::new(Vec::new()),
            last_favorites_snapshot: RefCell::new(initial_cfg.favorites.clone()),
            thumbnails,
            library,
        });

        view.setup_menus(new_menu_btn);
        view.wire_signals(
            settings_btn,
            open_file_btn,
            refresh_btn,
            mini_open_btn,
            mini_thumb_frame,
            mini_text,
        );
        view
    }

    pub fn widget(&self) -> &adw::NavigationSplitView {
        &self.split_view
    }

    pub fn active_section(&self) -> LibrarySidebarSection {
        self.active_section.borrow().clone()
    }

    pub fn back_btn(&self) -> &gtk4::Button {
        &self.back_btn
    }

    pub fn forward_btn(&self) -> &gtk4::Button {
        &self.forward_btn
    }

    pub fn up_btn(&self) -> &gtk4::Button {
        &self.up_btn
    }

    pub fn path_entry(&self) -> &gtk4::Entry {
        &self.path_entry
    }

    pub fn edit_path_btn(&self) -> &gtk4::ToggleButton {
        &self.edit_path_btn
    }

    pub fn search_bar(&self) -> &gtk4::SearchBar {
        &self.search_bar
    }

    pub fn search_entry(&self) -> &gtk4::SearchEntry {
        &self.search_entry
    }

    pub fn view_mode_btn(&self) -> &gtk4::Button {
        &self.view_mode_btn
    }

    pub fn filter_btn(&self) -> &gtk4::MenuButton {
        &self.filter_btn
    }

    pub fn sort_btn(&self) -> &gtk4::MenuButton {
        &self.sort_btn
    }

    pub fn pin_folder_btn(&self) -> &gtk4::ToggleButton {
        &self.pin_folder_btn
    }

    pub fn subheader_stats_text(&self) -> String {
        self.subheader_stats.text().to_string()
    }

    pub fn content_box(&self) -> &gtk4::Box {
        &self.content_box
    }

    pub fn sidebar_list(&self) -> &gtk4::ListBox {
        &self.sidebar_list
    }

    pub fn mini_revealer_revealed(&self) -> bool {
        self.mini_revealer.reveals_child()
    }

    pub fn mini_title_text(&self) -> String {
        self.mini_title.text().to_string()
    }

    pub fn mini_play_btn(&self) -> &gtk4::Button {
        &self.mini_play_btn
    }

    pub fn mini_stop_btn(&self) -> &gtk4::Button {
        &self.mini_stop_btn
    }

    pub fn mini_open_btn(&self) -> &gtk4::Button {
        &self.mini_open_btn
    }

    pub fn connect_event<F>(&self, cb: F)
    where
        F: Fn(LibraryEvent) + 'static,
    {
        *self.on_event.borrow_mut() = Some(Box::new(cb));
    }

    pub fn set_section(&self, section: LibrarySidebarSection) {
        *self.active_section.borrow_mut() = section;
        *self.last_content_sig.borrow_mut() = None;
    }

    pub fn toggle_search(&self) {
        let active = !self.search_bar.is_search_mode();
        self.search_bar.set_search_mode(active);
        if active {
            self.search_entry.grab_focus();
        }
    }

    pub fn focus_path_bar(&self) {
        let cur_dir = self.library.get_state().current_dir;
        self.path_entry
            .set_text(&cur_dir.to_string_lossy());
        self.edit_path_btn.set_active(true);
        self.header_stack.set_visible_child_name("entry");
        self.path_entry.grab_focus();
    }

    pub fn invalidate_content(&self) {
        *self.last_content_sig.borrow_mut() = None;
    }

    /// Refreshes visible poster `gtk4::Picture` widgets when background thumbnail workers finish.
    pub fn refresh_pending_posters(&self) {
        let mut slots = self.poster_slots.borrow_mut();
        for slot in slots.iter_mut() {
            if !slot.loaded {
                if let Some(img) = self.thumbnails.get_poster_texture_mem(&slot.video_path) {
                    let tex = texture_from_decoded_image(&img);
                    slot.picture.set_paintable(Some(&tex));
                    slot.placeholder.set_visible(false);
                    *slot.cached_texture.borrow_mut() = Some(tex);
                    slot.loaded = true;
                }
            }
        }
    }

    /// Updates the floating cinema pill when active playback is paused or continuing in background.
    pub fn update_mini_player(
        &self,
        now_playing_path: Option<&Path>,
        title: &str,
        pos_secs: f64,
        dur_secs: f64,
        paused: bool,
        has_script: bool,
    ) {
        let Some(path) = now_playing_path else {
            let mut state_guard = self.last_mini_state.borrow_mut();
            if state_guard.is_some() {
                *state_guard = None;
                self.mini_revealer.set_reveal_child(false);
                self.content_box.set_margin_bottom(24);
                self.mini_thumb.set_paintable(None::<&gdk::Texture>);
                self.mini_placeholder.set_visible(true);
                self.mini_progress.set_fraction(0.0);
                self.mini_sync_badge.set_visible(false);
            }
            return;
        };

        let display_title = if title.is_empty() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Playing")
                .to_string()
        } else {
            title.to_string()
        };
        let state_word = if paused { "Paused" } else { "Playing" };
        let sub_text = format!(
            "{state_word} • {} / {}",
            format_time(pos_secs),
            format_time(dur_secs)
        );
        let frac = if dur_secs > 0.0 {
            (pos_secs / dur_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let progress_milli = (frac * 1000.0).round() as i32;

        let mut state_guard = self.last_mini_state.borrow_mut();
        let path_changed = state_guard.as_ref().is_none_or(|prev| prev.path != path);

        if path_changed {
            self.mini_revealer.set_reveal_child(true);
            self.content_box.set_margin_bottom(96);

            self.mini_placeholder.set_icon_name(Some(if is_audio_file(path) {
                "audio-x-generic-symbolic"
            } else {
                "video-x-generic-symbolic"
            }));

            let mut thumb_loaded = false;
            if let Some(img) = self.thumbnails.get_poster_texture_mem(path) {
                let tex = texture_from_decoded_image(&img);
                self.mini_thumb.set_paintable(Some(&tex));
                self.mini_placeholder.set_visible(false);
                thumb_loaded = true;
            } else {
                self.mini_thumb.set_paintable(None::<&gdk::Texture>);
                self.mini_placeholder.set_visible(true);
                if !is_audio_file(path) {
                    let dur = (dur_secs > 0.0).then_some(dur_secs);
                    self.thumbnails.ensure_thumbnails(path, dur);
                }
            }

            self.mini_title.set_text(&display_title);
            self.mini_title.set_tooltip_text(Some(&display_title));
            self.mini_sub.set_text(&sub_text);
            self.mini_play_btn.set_icon_name(if paused {
                "media-playback-start-symbolic"
            } else {
                "media-playback-pause-symbolic"
            });
            self.mini_sync_badge.set_visible(has_script);
            self.mini_progress.set_fraction(frac);

            *state_guard = Some(MiniPlayerCache {
                path: path.to_path_buf(),
                thumb_loaded,
                title: display_title,
                sub_text,
                paused,
                has_script,
                progress_milli,
            });
            return;
        }

        let prev = state_guard.as_mut().expect("checked path_changed");
        if !prev.thumb_loaded && !is_audio_file(path) {
            if let Some(img) = self.thumbnails.get_poster_texture_mem(path) {
                let tex = texture_from_decoded_image(&img);
                self.mini_thumb.set_paintable(Some(&tex));
                self.mini_placeholder.set_visible(false);
                prev.thumb_loaded = true;
            }
        }
        if prev.title != display_title {
            self.mini_title.set_text(&display_title);
            self.mini_title.set_tooltip_text(Some(&display_title));
            prev.title = display_title;
        }
        if prev.sub_text != sub_text {
            self.mini_sub.set_text(&sub_text);
            prev.sub_text = sub_text;
        }
        if prev.paused != paused {
            self.mini_play_btn.set_icon_name(if paused {
                "media-playback-start-symbolic"
            } else {
                "media-playback-pause-symbolic"
            });
            prev.paused = paused;
        }
        if prev.has_script != has_script {
            self.mini_sync_badge.set_visible(has_script);
            prev.has_script = has_script;
        }
        if prev.progress_milli != progress_milli {
            self.mini_progress.set_fraction(frac);
            prev.progress_milli = progress_milli;
        }
    }

    fn emit(&self, ev: LibraryEvent) {
        if let Some(ref cb) = *self.on_event.borrow() {
            cb(ev);
        }
    }

    fn setup_menus(self: &Rc<Self>, new_menu_btn: gtk4::MenuButton) {
        // "+ New Collection / Playlist" popover
        let new_pop_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(4)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let new_col_btn = gtk4::Button::builder()
            .label("New Monitored Collection…")
            .halign(gtk4::Align::Fill)
            .build();
        new_col_btn.add_css_class("flat");
        let new_pl_btn = gtk4::Button::builder()
            .label("New Playlist…")
            .halign(gtk4::Align::Fill)
            .build();
        new_pl_btn.add_css_class("flat");
        new_pop_box.append(&new_col_btn);
        new_pop_box.append(&new_pl_btn);
        let new_popover = gtk4::Popover::builder().child(&new_pop_box).build();
        new_menu_btn.set_popover(Some(&new_popover));

        {
            let weak = Rc::downgrade(self);
            let pop = new_popover.clone();
            new_col_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(this) = weak.upgrade() {
                    this.prompt_new_name("New Monitored Collection", "Collection Name", true);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let pop = new_popover;
            new_pl_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(this) = weak.upgrade() {
                    this.prompt_new_name("New Playlist", "Playlist Name", false);
                }
            });
        }

        // Filter Popover
        let filter_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let filter_pop = gtk4::Popover::builder().child(&filter_box).build();
        let mut filter_checks = Vec::new();
        for f in [
            MediaFilter::All,
            MediaFilter::ScriptedOnly,
            MediaFilter::MissingScript,
        ] {
            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let chk = gtk4::Image::from_icon_name("object-select-symbolic");
            chk.set_opacity(if f == MediaFilter::All { 1.0 } else { 0.0 });
            let lbl = gtk4::Label::builder()
                .label(f.display_name())
                .halign(gtk4::Align::Start)
                .hexpand(true)
                .build();
            row_box.append(&chk);
            row_box.append(&lbl);
            let btn = gtk4::Button::builder().child(&row_box).build();
            btn.add_css_class("flat");
            filter_checks.push((f, chk));
            let weak = Rc::downgrade(self);
            let pop = filter_pop.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(this) = weak.upgrade() {
                    this.active_filter.set(f);
                    *this.last_content_sig.borrow_mut() = None;
                }
            });
            filter_box.append(&btn);
        }
        *self.filter_checks.borrow_mut() = filter_checks;
        self.filter_btn.set_popover(Some(&filter_pop));

        // Sort Popover
        let sort_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let sort_pop = gtk4::Popover::builder().child(&sort_box).build();
        let mut sort_checks = Vec::new();
        for s in SortOption::ALL {
            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let chk = gtk4::Image::from_icon_name("object-select-symbolic");
            chk.set_opacity(0.0);
            let lbl = gtk4::Label::builder()
                .label(s.display_name())
                .halign(gtk4::Align::Start)
                .hexpand(true)
                .build();
            row_box.append(&chk);
            row_box.append(&lbl);
            let btn = gtk4::Button::builder().child(&row_box).build();
            btn.add_css_class("flat");
            sort_checks.push((s, chk));
            let weak = Rc::downgrade(self);
            let pop = sort_pop.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(this) = weak.upgrade() {
                    *this.last_content_sig.borrow_mut() = None;
                    this.emit(LibraryEvent::SetSortOption(s));
                }
            });
            sort_box.append(&btn);
        }
        *self.sort_checks.borrow_mut() = sort_checks;
        self.sort_btn.set_popover(Some(&sort_pop));
    }

    fn wire_signals(
        self: &Rc<Self>,
        settings_btn: gtk4::Button,
        open_file_btn: gtk4::Button,
        refresh_btn: gtk4::Button,
        mini_open_btn: gtk4::Button,
        mini_thumb_frame: gtk4::Overlay,
        mini_text: gtk4::Box,
    ) {
        let weak = Rc::downgrade(self);
        self.back_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::NavigateBack);
            }
        });
        let weak = Rc::downgrade(self);
        self.forward_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::NavigateForward);
            }
        });
        let weak = Rc::downgrade(self);
        self.up_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::NavigateUp);
            }
        });
        let weak = Rc::downgrade(self);
        refresh_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::Refresh);
            }
        });
        let weak = Rc::downgrade(self);
        open_file_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::OpenFileDialog);
            }
        });
        let weak = Rc::downgrade(self);
        settings_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::OpenSettings);
            }
        });
        let weak = Rc::downgrade(self);
        self.view_mode_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                let cur_is_list = this
                    .last_content_sig
                    .borrow()
                    .as_ref()
                    .map(|s| s.view_mode == ViewMode::List)
                    .unwrap_or(false);
                let next = if cur_is_list {
                    ViewMode::Grid
                } else {
                    ViewMode::List
                };
                *this.last_content_sig.borrow_mut() = None;
                this.emit(LibraryEvent::SetViewMode(next));
            }
        });
        let weak = Rc::downgrade(self);
        self.pin_folder_btn.connect_toggled(move |b| {
            if let Some(this) = weak.upgrade() {
                if this.sync_guard.get() {
                    return;
                }
                if let LibrarySidebarSection::Folder(path) = this.active_section.borrow().clone() {
                    let _ = b;
                    this.emit(LibraryEvent::TogglePinFolder(path));
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.edit_path_btn.connect_toggled(move |b| {
            if let Some(this) = weak.upgrade() {
                if b.is_active() {
                    let cur_dir = this.library.get_state().current_dir;
                    this.path_entry.set_text(&cur_dir.to_string_lossy());
                    this.header_stack.set_visible_child_name("entry");
                    this.path_entry.grab_focus();
                } else {
                    this.header_stack.set_visible_child_name("crumbs");
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.path_entry.connect_activate(move |entry| {
            if let Some(this) = weak.upgrade() {
                let raw = entry.text().to_string();
                let target = PathBuf::from(raw.trim());
                if target.is_dir() && crate::library::is_path_allowed_in_sandbox(&target) {
                    entry.remove_css_class("error");
                    this.path_entry.set_tooltip_text(None);
                    this.edit_path_btn.set_active(false);
                    this.header_stack.set_visible_child_name("crumbs");
                    this.set_section(LibrarySidebarSection::Folder(target.clone()));
                    this.emit(LibraryEvent::NavigateTo(target));
                } else {
                    entry.add_css_class("error");
                    this.path_entry
                        .set_tooltip_text(Some("Folder does not exist or is not a directory"));
                }
            }
        });

        // Live validation feedback while typing
        self.path_entry.connect_changed(move |entry| {
            let raw = entry.text();
            let trimmed = raw.trim();
            let target = PathBuf::from(trimmed);
            if trimmed.is_empty()
                || (target.is_dir() && crate::library::is_path_allowed_in_sandbox(&target))
            {
                entry.remove_css_class("error");
                entry.set_tooltip_text(None);
            } else {
                entry.add_css_class("error");
            }
        });

        // Escape cancels path editing and returns to breadcrumbs
        {
            let weak = Rc::downgrade(self);
            let key_ctrl = gtk4::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk::Key::Escape {
                    if let Some(this) = weak.upgrade() {
                        this.path_entry.remove_css_class("error");
                        this.edit_path_btn.set_active(false);
                        this.header_stack.set_visible_child_name("crumbs");
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.path_entry.add_controller(key_ctrl);
        }

        // Debounced (~120 ms) search filtering so fast typing doesn't rebuild the grid per keystroke
        let search_seq = Rc::new(Cell::new(0_u64));
        let weak = Rc::downgrade(self);
        self.search_entry.connect_search_changed(move |entry| {
            let seq = search_seq.get().wrapping_add(1);
            search_seq.set(seq);
            let text = entry.text().to_string();
            let weak_in = weak.clone();
            let seq_ref = search_seq.clone();
            glib::timeout_add_local_once(Duration::from_millis(120), move || {
                if seq_ref.get() != seq {
                    return;
                }
                if let Some(this) = weak_in.upgrade() {
                    if *this.search_query.borrow() != text {
                        *this.search_query.borrow_mut() = text;
                        *this.last_content_sig.borrow_mut() = None;
                    }
                }
            });
        });

        let weak = Rc::downgrade(self);
        self.mini_play_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::MiniPlayerTogglePause);
            }
        });
        let weak = Rc::downgrade(self);
        self.mini_stop_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::MiniPlayerStop);
            }
        });
        let weak = Rc::downgrade(self);
        mini_open_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::MiniPlayerOpenCinema);
            }
        });

        for target in [
            mini_thumb_frame.upcast_ref::<gtk4::Widget>(),
            mini_text.upcast_ref::<gtk4::Widget>(),
        ] {
            target.set_focusable(true);
            target.set_accessible_role(gtk4::AccessibleRole::Button);
            let weak = Rc::downgrade(self);
            let click = gtk4::GestureClick::builder().button(1).build();
            click.connect_released(move |_, _, _, _| {
                if let Some(this) = weak.upgrade() {
                    this.emit(LibraryEvent::MiniPlayerOpenCinema);
                }
            });
            target.add_controller(click);

            let weak_k = Rc::downgrade(self);
            let key_ctrl = gtk4::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
                if matches!(
                    keyval,
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space
                ) {
                    if let Some(this) = weak_k.upgrade() {
                        this.emit(LibraryEvent::MiniPlayerOpenCinema);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            target.add_controller(key_ctrl);
        }
    }

    fn prompt_new_name(self: &Rc<Self>, heading: &str, placeholder: &str, is_collection: bool) {
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body("Enter a name:")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("create", "Create")]);
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");

        let entry = gtk4::Entry::builder()
            .placeholder_text(placeholder)
            .activates_default(true)
            .build();
        dialog.set_extra_child(Some(&entry));

        let weak = Rc::downgrade(self);
        let root = self.split_view.root();
        dialog.choose(root.as_ref(), gio::Cancellable::NONE, move |resp| {
            if resp == "create" {
                let name = entry.text().trim().to_string();
                if !name.is_empty() {
                    if let Some(this) = weak.upgrade() {
                        if is_collection {
                            this.emit(LibraryEvent::CreateCollection(name));
                        } else {
                            this.emit(LibraryEvent::CreatePlaylist(name));
                        }
                    }
                }
            }
        });
    }

    fn confirm_delete_dialog(self: &Rc<Self>, title: &str, body: &str, on_confirm: ConfirmCallback) {
        let dialog = adw::AlertDialog::builder()
            .heading(title)
            .body(body)
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let weak = Rc::downgrade(self);
        let root = self.split_view.root();
        dialog.choose(root.as_ref(), gio::Cancellable::NONE, move |resp| {
            if resp == "delete" {
                if let Some(this) = weak.upgrade() {
                    on_confirm(&this);
                }
            }
        });
    }

    /// Synchronizes sidebar, navigation buttons, and content view diff-gated to avoid idle churn.
    pub fn refresh(self: &Rc<Self>, cfg: &AppConfig, lib_state: &LibraryState) {
        self.sync_guard.set(true);

        *self.last_playlists_snapshot.borrow_mut() = {
            let mut names: Vec<String> = cfg.playlists.keys().cloned().collect();
            names.sort();
            names
        };
        *self.last_favorites_snapshot.borrow_mut() = cfg.favorites.clone();

        // Update history & folder nav buttons
        let is_folder = matches!(&*self.active_section.borrow(), LibrarySidebarSection::Folder(_));
        self.back_btn
            .set_sensitive(is_folder && self.library.can_navigate_back());
        self.forward_btn
            .set_sensitive(is_folder && self.library.can_navigate_forward());
        self.up_btn
            .set_sensitive(is_folder && self.library.can_navigate_up());
        self.pin_folder_btn.set_visible(is_folder);
        if is_folder {
            let pinned = cfg.is_folder_pinned(&lib_state.current_dir);
            if self.pin_folder_btn.is_active() != pinned {
                self.pin_folder_btn.set_active(pinned);
            }
        }
        self.view_mode_btn.set_icon_name(match cfg.view_mode {
            ViewMode::Grid => "view-list-symbolic",
            ViewMode::List => "view-grid-symbolic",
        });

        let cur_filter = self.active_filter.get();
        if cur_filter != MediaFilter::All {
            self.filter_btn.add_css_class("accent");
            self.filter_btn
                .set_tooltip_text(Some(&format!("Filter: {}", cur_filter.display_name())));
        } else {
            self.filter_btn.remove_css_class("accent");
            self.filter_btn.set_tooltip_text(Some("Filter Script Status"));
        }
        for (f, chk) in self.filter_checks.borrow().iter() {
            chk.set_opacity(if *f == cur_filter { 1.0 } else { 0.0 });
        }
        self.sort_btn
            .set_tooltip_text(Some(&format!("Sort: {}", cfg.sort_by.display_name())));
        for (s, chk) in self.sort_checks.borrow().iter() {
            chk.set_opacity(if *s == cfg.sort_by { 1.0 } else { 0.0 });
        }

        let active_section = self.active_section.borrow().clone();

        // Sidebar rebuild diff check
        let sidebar_sig = SidebarSig {
            section: active_section.clone(),
            favorites_count: cfg.favorites.len(),
            recent_count: cfg.recent_files.len(),
            pinned: cfg.pinned_folders.clone(),
            collections: cfg
                .monitored_collections
                .iter()
                .map(|c| (c.name.clone(), c.folders.len(), c.include_subfolders))
                .collect(),
            playlists: {
                let mut v: Vec<(String, usize)> = cfg
                    .playlists
                    .iter()
                    .map(|(k, items)| (k.clone(), items.len()))
                    .collect();
                v.sort_by(|a, b| a.0.cmp(&b.0));
                v
            },
        };
        if self.last_sidebar_sig.borrow().as_ref() != Some(&sidebar_sig) {
            *self.last_sidebar_sig.borrow_mut() = Some(sidebar_sig);
            self.rebuild_sidebar(cfg, &active_section);
        }

        // Content rebuild diff check
        let mut col_sig: Vec<(String, Vec<PathBuf>, bool)> = cfg
            .monitored_collections
            .iter()
            .map(|c| (c.name.clone(), c.folders.clone(), c.include_subfolders))
            .collect();
        col_sig.sort_by(|a, b| a.0.cmp(&b.0));
        let mut pl_sig: Vec<(String, Vec<PathBuf>)> = cfg
            .playlists
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        pl_sig.sort_by(|a, b| a.0.cmp(&b.0));

        let resume_max_updated = cfg
            .resume_history
            .values()
            .map(|r| r.last_played_timestamp)
            .max()
            .unwrap_or(0);

        let content_sig = ContentSig {
            section: active_section.clone(),
            revision: lib_state.revision,
            dir: lib_state.current_dir.clone(),
            search_query: self.search_query.borrow().clone(),
            filter: cur_filter,
            sort_by: cfg.sort_by,
            view_mode: cfg.view_mode,
            favorites_len: cfg.favorites.len(),
            recent_files: cfg.recent_files.clone(),
            resume_len: cfg.resume_history.len(),
            resume_max_updated,
            collection_sig: col_sig,
            playlist_sig: pl_sig,
        };
        if self.last_content_sig.borrow().as_ref() != Some(&content_sig) {
            *self.last_content_sig.borrow_mut() = Some(content_sig);
            self.rebuild_breadcrumbs(&active_section, &lib_state.current_dir);
            self.rebuild_content(cfg, lib_state, &active_section);
        }

        self.sync_guard.set(false);
    }

    fn rebuild_sidebar(self: &Rc<Self>, cfg: &AppConfig, active: &LibrarySidebarSection) {
        while let Some(child) = self.sidebar_list.first_child() {
            self.sidebar_list.remove(&child);
        }

        self.add_sidebar_header("LIBRARY");
        self.add_sidebar_item(
            "Home",
            "user-home-symbolic",
            None,
            *active == LibrarySidebarSection::Home,
            LibrarySidebarSection::Home,
            None,
        );
        self.add_sidebar_item(
            "Favorites",
            "emblem-favorite-symbolic",
            Some(cfg.favorites.len()),
            *active == LibrarySidebarSection::Favorites,
            LibrarySidebarSection::Favorites,
            None,
        );
        self.add_sidebar_item(
            "Recent",
            "document-open-recent-symbolic",
            Some(cfg.recent_files.len()),
            *active == LibrarySidebarSection::Recent,
            LibrarySidebarSection::Recent,
            None,
        );

        self.add_sidebar_header("COLLECTIONS");
        if cfg.monitored_collections.is_empty() {
            let hint = gtk4::Label::builder()
                .label("Use + above to add a collection")
                .halign(gtk4::Align::Start)
                .margin_start(14)
                .margin_bottom(6)
                .build();
            hint.add_css_class("dim-caption");
            let row = gtk4::ListBoxRow::builder()
                .child(&hint)
                .selectable(false)
                .activatable(false)
                .build();
            self.sidebar_list.append(&row);
        } else {
            for col in &cfg.monitored_collections {
                let name = col.name.clone();
                let include_sub = col.include_subfolders;
                let weak = Rc::downgrade(self);
                let ctx_builder: Option<SidebarContextFn> = Some(Box::new(move |parent, x, y| {
                    if let Some(this) = weak.upgrade() {
                        this.show_collection_context_menu(parent, x, y, &name, include_sub);
                    }
                }));
                let sec = LibrarySidebarSection::Collection(col.name.clone());
                self.add_sidebar_item(
                    &col.name,
                    "folder-videos-symbolic",
                    Some(col.folders.len()),
                    *active == sec,
                    sec,
                    ctx_builder,
                );
            }
        }

        self.add_sidebar_header("PLAYLISTS");
        let mut pl_names: Vec<String> = cfg.playlists.keys().cloned().collect();
        pl_names.sort();
        for name in pl_names {
            let count = cfg.playlists.get(&name).map(|v| v.len()).unwrap_or(0);
            let name_clone = name.clone();
            let weak = Rc::downgrade(self);
            let ctx_builder: Option<SidebarContextFn> = Some(Box::new(move |parent, x, y| {
                if let Some(this) = weak.upgrade() {
                    this.show_playlist_context_menu(parent, x, y, &name_clone);
                }
            }));
            let sec = LibrarySidebarSection::Playlist(name.clone());
            self.add_sidebar_item(
                &name,
                "view-list-symbolic",
                Some(count),
                *active == sec,
                sec,
                ctx_builder,
            );
        }

        if !cfg.pinned_folders.is_empty() {
            self.add_sidebar_header("PINNED FOLDERS");
            for path in &cfg.pinned_folders {
                let label = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Folder")
                    .to_string();
                let p_clone = path.clone();
                let weak = Rc::downgrade(self);
                let ctx_builder: Option<SidebarContextFn> = Some(Box::new(move |parent, x, y| {
                    if let Some(this) = weak.upgrade() {
                        this.show_pinned_context_menu(parent, x, y, &p_clone);
                    }
                }));
                let sec = LibrarySidebarSection::Folder(path.clone());
                self.add_sidebar_item(
                    &label,
                    "folder-symbolic",
                    None,
                    *active == sec,
                    sec,
                    ctx_builder,
                );
            }
        }

        self.add_sidebar_header("PLACES");
        for place in get_system_places() {
            let is_already_pinned = cfg.pinned_folders.contains(&place.path);
            let sec = LibrarySidebarSection::Folder(place.path.clone());
            self.add_sidebar_item(
                &place.name,
                place.icon,
                None,
                !is_already_pinned && *active == sec,
                sec,
                None,
            );
        }

        let drives = get_mounted_drives();
        if !drives.is_empty() {
            self.add_sidebar_header("DRIVES");
            for d in drives {
                let sec = LibrarySidebarSection::Folder(d.path.clone());
                self.add_sidebar_item(
                    &d.name,
                    "drive-harddisk-symbolic",
                    None,
                    *active == sec,
                    sec,
                    None,
                );
            }
        }
    }

    fn add_sidebar_header(&self, title: &str) {
        let lbl = gtk4::Label::builder()
            .label(title)
            .halign(gtk4::Align::Start)
            .margin_start(12)
            .margin_top(12)
            .margin_bottom(4)
            .build();
        lbl.add_css_class("caption-heading");
        lbl.add_css_class("dim-caption");
        let row = gtk4::ListBoxRow::builder()
            .child(&lbl)
            .selectable(false)
            .activatable(false)
            .build();
        self.sidebar_list.append(&row);
    }

    fn add_sidebar_item(
        self: &Rc<Self>,
        label_text: &str,
        icon_name: &str,
        badge: Option<usize>,
        is_selected: bool,
        section: LibrarySidebarSection,
        context_menu: Option<SidebarContextFn>,
    ) {
        let hbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let img = gtk4::Image::from_icon_name(icon_name);
        let lbl = gtk4::Label::builder()
            .label(label_text)
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        hbox.append(&img);
        hbox.append(&lbl);
        if let Some(cnt) = badge.filter(|&n| n > 0) {
            let count_lbl = gtk4::Label::builder().label(cnt.to_string()).build();
            count_lbl.add_css_class("dim-caption");
            count_lbl.add_css_class("numeric-tabular");
            hbox.append(&count_lbl);
        }

        let row = gtk4::ListBoxRow::builder().child(&hbox).build();
        let sec_click = section.clone();
        let weak = Rc::downgrade(self);
        let click = gtk4::GestureClick::builder().button(1).build();
        click.connect_released(move |_, _, _, _| {
            if let Some(this) = weak.upgrade() {
                this.set_section(sec_click.clone());
                this.emit(LibraryEvent::SelectSection(sec_click.clone()));
            }
        });
        row.add_controller(click);

        if let Some(ctx_fn) = context_menu {
            let rclick = gtk4::GestureClick::builder().button(3).build();
            let row_weak = row.downgrade();
            rclick.connect_released(move |_, _, x, y| {
                if let Some(r) = row_weak.upgrade() {
                    ctx_fn(r.upcast_ref::<gtk4::Widget>(), x, y);
                }
            });
            row.add_controller(rclick);
        }

        self.sidebar_list.append(&row);
        if is_selected {
            self.sidebar_list.select_row(Some(&row));
        }
    }

    fn show_collection_context_menu(
        self: &Rc<Self>,
        parent: &gtk4::Widget,
        x: f64,
        y: f64,
        name: &str,
        include_subfolders: bool,
    ) {
        let vbox = make_menu_vbox();
        let add_folder = flat_menu_btn("Add Folder…");
        let sub_toggle = gtk4::CheckButton::with_label("Include Subfolders");
        sub_toggle.set_active(include_subfolders);
        let gen_ai = flat_menu_btn("Generate Missing AI Scripts…");
        let del_btn = flat_menu_btn("Delete Collection…");
        del_btn.add_css_class("destructive-action");

        vbox.append(&add_folder);
        vbox.append(&sub_toggle);
        vbox.append(&gen_ai);
        vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        vbox.append(&del_btn);

        let pop = popup_at(parent, x, y, vbox);
        let n1 = name.to_string();
        let w1 = Rc::downgrade(self);
        let p1 = pop.clone();
        add_folder.connect_clicked(move |_| {
            p1.popdown();
            if let Some(this) = w1.upgrade() {
                this.emit(LibraryEvent::AddFolderToCollection(n1.clone()));
            }
        });

        let n2 = name.to_string();
        let w2 = Rc::downgrade(self);
        let p2 = pop.clone();
        sub_toggle.connect_toggled(move |chk| {
            p2.popdown();
            if let Some(this) = w2.upgrade() {
                this.emit(LibraryEvent::SetCollectionSubfolders(
                    n2.clone(),
                    chk.is_active(),
                ));
            }
        });

        let n3 = name.to_string();
        let w3 = Rc::downgrade(self);
        let p3 = pop.clone();
        gen_ai.connect_clicked(move |_| {
            p3.popdown();
            if let Some(this) = w3.upgrade() {
                this.emit(LibraryEvent::GenerateMissingAiScripts(n3.clone()));
            }
        });

        let n4 = name.to_string();
        let w4 = Rc::downgrade(self);
        let p4 = pop.clone();
        del_btn.connect_clicked(move |_| {
            p4.popdown();
            if let Some(this) = w4.upgrade() {
                let del_name = n4.clone();
                this.confirm_delete_dialog(
                    &format!("Delete \"{del_name}\"?"),
                    "Media files on disk will not be touched.",
                    Box::new(move |t| t.emit(LibraryEvent::DeleteCollection(del_name))),
                );
            }
        });
    }

    fn show_playlist_context_menu(
        self: &Rc<Self>,
        parent: &gtk4::Widget,
        x: f64,
        y: f64,
        name: &str,
    ) {
        let vbox = make_menu_vbox();
        let open_btn = flat_menu_btn("Open Playlist");
        let del_btn = flat_menu_btn("Delete Playlist…");
        del_btn.add_css_class("destructive-action");
        vbox.append(&open_btn);
        vbox.append(&del_btn);

        let pop = popup_at(parent, x, y, vbox);
        let n1 = name.to_string();
        let w1 = Rc::downgrade(self);
        let p1 = pop.clone();
        open_btn.connect_clicked(move |_| {
            p1.popdown();
            if let Some(this) = w1.upgrade() {
                let sec = LibrarySidebarSection::Playlist(n1.clone());
                this.set_section(sec.clone());
                this.emit(LibraryEvent::SelectSection(sec));
            }
        });

        let n2 = name.to_string();
        let w2 = Rc::downgrade(self);
        del_btn.connect_clicked(move |_| {
            pop.popdown();
            if let Some(this) = w2.upgrade() {
                let pl = n2.clone();
                this.confirm_delete_dialog(
                    &format!("Delete Playlist \"{pl}\"?"),
                    "Your media files remain untouched.",
                    Box::new(move |t| t.emit(LibraryEvent::DeletePlaylist(pl))),
                );
            }
        });
    }

    fn show_pinned_context_menu(
        self: &Rc<Self>,
        parent: &gtk4::Widget,
        x: f64,
        y: f64,
        path: &Path,
    ) {
        let vbox = make_menu_vbox();
        let unpin = flat_menu_btn("Unpin Folder");
        vbox.append(&unpin);
        let pop = popup_at(parent, x, y, vbox);
        let p_clone = path.to_path_buf();
        let weak = Rc::downgrade(self);
        unpin.connect_clicked(move |_| {
            pop.popdown();
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::TogglePinFolder(p_clone.clone()));
            }
        });
    }

    fn rebuild_breadcrumbs(self: &Rc<Self>, section: &LibrarySidebarSection, cur_dir: &Path) {
        while let Some(child) = self.breadcrumb_box.first_child() {
            self.breadcrumb_box.remove(&child);
        }

        match section {
            LibrarySidebarSection::Home => {
                let lbl = gtk4::Label::new(Some("Home"));
                lbl.add_css_class("heading");
                self.breadcrumb_box.append(&lbl);
            }
            LibrarySidebarSection::Favorites => {
                let lbl = gtk4::Label::new(Some("Favorites"));
                lbl.add_css_class("heading");
                self.breadcrumb_box.append(&lbl);
            }
            LibrarySidebarSection::Recent => {
                let lbl = gtk4::Label::new(Some("Recent History"));
                lbl.add_css_class("heading");
                self.breadcrumb_box.append(&lbl);
            }
            LibrarySidebarSection::Collection(name) => {
                let lbl = gtk4::Label::new(Some(&format!("Collection: {name}")));
                lbl.add_css_class("heading");
                self.breadcrumb_box.append(&lbl);
            }
            LibrarySidebarSection::Playlist(name) => {
                let lbl = gtk4::Label::new(Some(&format!("Playlist: {name}")));
                lbl.add_css_class("heading");
                self.breadcrumb_box.append(&lbl);
            }
            LibrarySidebarSection::Folder(_) => {
                let mut crumbs: Vec<PathBuf> = cur_dir
                    .ancestors()
                    .filter(|p| crate::library::is_path_allowed_in_sandbox(p))
                    .map(|p| p.to_path_buf())
                    .collect();
                crumbs.reverse();
                // Show up to the trailing 4 path segments to keep headerbar airy
                let skip = crumbs.len().saturating_sub(4);
                for (i, seg) in crumbs.into_iter().skip(skip).enumerate() {
                    if i > 0 {
                        let sep = gtk4::Label::new(Some("/"));
                        sep.add_css_class("dim-caption");
                        self.breadcrumb_box.append(&sep);
                    }
                    let title = seg
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("/")
                        .to_string();
                    let btn = gtk4::Button::builder().label(&title).build();
                    btn.add_css_class("flat");
                    let weak = Rc::downgrade(self);
                    btn.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.set_section(LibrarySidebarSection::Folder(seg.clone()));
                            this.emit(LibraryEvent::NavigateTo(seg.clone()));
                        }
                    });
                    self.breadcrumb_box.append(&btn);
                }
            }
        }
    }

    fn resolve_section_items(
        &self,
        cfg: &AppConfig,
        lib_state: &LibraryState,
        section: &LibrarySidebarSection,
    ) -> Vec<MediaItem> {
        match section {
            LibrarySidebarSection::Home => {
                let mut vec = Vec::new();
                for path in &cfg.recent_files {
                    if let Some(item) = self.library.resolve_media_item_cached(path) {
                        vec.push(item);
                    }
                }
                vec
            }
            LibrarySidebarSection::Favorites => cfg
                .favorites
                .iter()
                .filter_map(|p| self.library.resolve_media_item_cached(p))
                .collect(),
            LibrarySidebarSection::Recent => cfg
                .recent_files
                .iter()
                .filter_map(|p| self.library.resolve_media_item_cached(p))
                .collect(),
            LibrarySidebarSection::Collection(_) => lib_state.collection_items.clone(),
            LibrarySidebarSection::Playlist(name) => cfg
                .playlists
                .get(name)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(|p| self.library.resolve_media_item_cached(p))
                        .collect()
                })
                .unwrap_or_default(),
            LibrarySidebarSection::Folder(_) => lib_state.items.clone(),
        }
    }

    fn rebuild_content(
        self: &Rc<Self>,
        cfg: &AppConfig,
        lib_state: &LibraryState,
        section: &LibrarySidebarSection,
    ) {
        while let Some(child) = self.content_box.first_child() {
            self.content_box.remove(&child);
        }
        while let Some(child) = self.subheader_actions.first_child() {
            self.subheader_actions.remove(&child);
        }
        self.poster_slots.borrow_mut().clear();
        self.thumbnails.begin_poster_batch();

        // Contextual subheader actions (Collection folder/AI or Folder Open / Play All)
        if let LibrarySidebarSection::Collection(name) = section {
            let add_btn = gtk4::Button::builder().label("+ Add Folder").build();
            let col_n = name.clone();
            let w1 = Rc::downgrade(self);
            add_btn.connect_clicked(move |_| {
                if let Some(this) = w1.upgrade() {
                    this.emit(LibraryEvent::AddFolderToCollection(col_n.clone()));
                }
            });
            self.subheader_actions.append(&add_btn);

            let ai_batch =
                crate::ui::theme::icon_label_button("funsync-ai-symbolic", "Generate Missing AI");
            let col_n2 = name.clone();
            let w2 = Rc::downgrade(self);
            ai_batch.connect_clicked(move |_| {
                if let Some(this) = w2.upgrade() {
                    this.emit(LibraryEvent::GenerateMissingAiScripts(col_n2.clone()));
                }
            });
            self.subheader_actions.append(&ai_batch);
        }

        // Home section gets Continue Watching shelf first
        if *section == LibrarySidebarSection::Home {
            let cw = build_continue_watching_items(cfg, &self.library, 12);
            if !cw.is_empty() {
                let cw_heading = gtk4::Label::builder()
                    .label("Continue Watching")
                    .halign(gtk4::Align::Start)
                    .build();
                cw_heading.add_css_class("title-3");
                self.content_box.append(&cw_heading);

                let shelf_scroll = gtk4::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk4::PolicyType::Automatic)
                    .vscrollbar_policy(gtk4::PolicyType::Never)
                    .min_content_height(215)
                    .build();
                let shelf_row = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(12)
                    .homogeneous(true)
                    .halign(gtk4::Align::Start)
                    .build();

                let queue_cw: Rc<Vec<MediaItem>> =
                    Rc::new(cw.iter().map(|(m, _)| m.clone()).collect());
                for (item, resume) in cw {
                    self.thumbnails
                        .ensure_thumbnails_prioritized(&item.video_path, item.duration_secs, true);
                    let card = self.build_grid_card(
                        cfg,
                        &item,
                        &queue_cw,
                        Some(&resume),
                        None,
                        Some(260),
                    );
                    shelf_row.append(&card);
                }
                shelf_scroll.set_child(Some(&shelf_row));
                self.content_box.append(&shelf_scroll);
            }
        }

        let raw_items = self.resolve_section_items(cfg, lib_state, section);
        let search = self.search_query.borrow().clone();
        let items: Rc<Vec<MediaItem>> = Rc::new(filter_and_sort_items(
            &raw_items,
            &search,
            self.active_filter.get(),
            cfg.sort_by,
        ));

        // Statistics subheader
        let stats = calculate_library_stats(&items);
        if lib_state.is_scanning {
            self.subheader_stats.set_text("Scanning folders…");
        } else {
            self.subheader_stats.set_text(&format!(
                "{} item(s) • {} scripted • {} • {}",
                stats.total_items,
                stats.scripted_items,
                format_total_duration(stats.total_duration_secs),
                format_file_size(stats.total_size_bytes),
            ));
        }

        if !items.is_empty() {
            let play_all_btn =
                crate::ui::theme::icon_label_button("media-playback-start-symbolic", "Play All");
            play_all_btn.add_css_class("suggested-action");
            let first = items[0].clone();
            let q = Rc::clone(&items);
            let weak = Rc::downgrade(self);
            play_all_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.emit(LibraryEvent::PlayItem {
                        item: first.clone(),
                        queue: (*q).clone(),
                        resume_pos: None,
                    });
                }
            });
            self.subheader_actions.prepend(&play_all_btn);
        }

        // Folders strip when browsing a filesystem directory
        if matches!(section, LibrarySidebarSection::Folder(_)) && !lib_state.folders.is_empty() {
            let q_lower = search.trim().to_ascii_lowercase();
            let folders: Vec<_> = lib_state
                .folders
                .iter()
                .filter(|f| {
                    (cfg.show_hidden_files || !f.is_hidden)
                        && (q_lower.is_empty() || f.name.to_ascii_lowercase().contains(&q_lower))
                })
                .collect();
            if !folders.is_empty() {
                let flow = gtk4::FlowBox::builder()
                    .selection_mode(gtk4::SelectionMode::None)
                    .row_spacing(8)
                    .column_spacing(8)
                    .homogeneous(false)
                    .max_children_per_line(8)
                    .build();
                for f in folders {
                    let chip_box = gtk4::Box::builder()
                        .orientation(gtk4::Orientation::Horizontal)
                        .spacing(8)
                        .build();
                    chip_box.append(&gtk4::Image::from_icon_name("folder-symbolic"));
                    chip_box.append(&gtk4::Label::new(Some(&f.name)));
                    let btn = gtk4::Button::builder().child(&chip_box).build();
                    btn.add_css_class("pill");
                    let path = f.path.clone();
                    let weak = Rc::downgrade(self);
                    btn.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.set_section(LibrarySidebarSection::Folder(path.clone()));
                            this.emit(LibraryEvent::NavigateTo(path.clone()));
                        }
                    });
                    flow.insert(&btn, -1);
                }
                self.content_box.append(&flow);
            }
        }

        if let Some(ref err) = lib_state.error_message {
            let status = adw::StatusPage::builder()
                .icon_name("dialog-warning-symbolic")
                .title("Unable to Read Folder")
                .description(err)
                .build();
            self.content_box.append(&status);
            return;
        }

        if items.is_empty() && !lib_state.is_scanning {
            let status = self.build_empty_state(section, &search);
            self.content_box.append(&status);
            return;
        }

        let section_playlist = if let LibrarySidebarSection::Playlist(name) = section {
            Some(name.clone())
        } else {
            None
        };

        if *section == LibrarySidebarSection::Home {
            let recent_hdr = gtk4::Label::builder()
                .label("Recently Played")
                .halign(gtk4::Align::Start)
                .build();
            recent_hdr.add_css_class("title-3");
            self.content_box.append(&recent_hdr);
        }

        match cfg.view_mode {
            ViewMode::Grid => {
                let grid = gtk4::FlowBox::builder()
                    .selection_mode(gtk4::SelectionMode::None)
                    .row_spacing(14)
                    .column_spacing(14)
                    .min_children_per_line(2)
                    .max_children_per_line(6)
                    .homogeneous(true)
                    .build();
                for (idx, item) in items.iter().enumerate() {
                    self.thumbnails.ensure_thumbnails_prioritized(
                        &item.video_path,
                        item.duration_secs,
                        idx < 24,
                    );
                    let resume = cfg.resume_history.get(&item.video_path);
                    let card = self.build_grid_card(
                        cfg,
                        item,
                        &items,
                        resume,
                        section_playlist.as_deref(),
                        None,
                    );
                    grid.insert(&card, -1);
                }
                self.content_box.append(&grid);
            }
            ViewMode::List => {
                let list = gtk4::ListBox::builder()
                    .selection_mode(gtk4::SelectionMode::None)
                    .build();
                list.add_css_class("boxed-list");
                for (idx, item) in items.iter().enumerate() {
                    self.thumbnails.ensure_thumbnails_prioritized(
                        &item.video_path,
                        item.duration_secs,
                        idx < 24,
                    );
                    let row = self.build_list_row(
                        cfg,
                        item,
                        &items,
                        section_playlist.as_deref(),
                    );
                    list.append(&row);
                }
                self.content_box.append(&list);
            }
        }
    }

    fn build_empty_state(
        self: &Rc<Self>,
        section: &LibrarySidebarSection,
        search: &str,
    ) -> adw::StatusPage {
        if !search.trim().is_empty() {
            return adw::StatusPage::builder()
                .icon_name("edit-find-symbolic")
                .title("No Matching Media")
                .description(format!("No files match \"{}\"", search.trim()))
                .build();
        }
        match section {
            LibrarySidebarSection::Home => {
                let status = adw::StatusPage::builder()
                    .icon_name("video-x-generic-symbolic")
                    .title("Welcome to FunSync Player")
                    .description("Open a video file, drag and drop media here, or browse your folders from the sidebar.")
                    .build();
                let open_btn = gtk4::Button::builder()
                    .label("Open Video File…")
                    .halign(gtk4::Align::Center)
                    .build();
                open_btn.add_css_class("suggested-action");
                open_btn.add_css_class("pill");
                let weak = Rc::downgrade(self);
                open_btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.emit(LibraryEvent::OpenFileDialog);
                    }
                });
                status.set_child(Some(&open_btn));
                status
            }
            LibrarySidebarSection::Favorites => adw::StatusPage::builder()
                .icon_name("emblem-favorite-symbolic")
                .title("No Favorites Yet")
                .description("Right-click any video card and choose Favorite to pin it here.")
                .build(),
            LibrarySidebarSection::Recent => adw::StatusPage::builder()
                .icon_name("document-open-recent-symbolic")
                .title("No Recent Videos")
                .description("Recently played videos will appear here automatically.")
                .build(),
            LibrarySidebarSection::Collection(name) => {
                let status = adw::StatusPage::builder()
                    .icon_name("folder-videos-symbolic")
                    .title(format!("\"{name}\" Is Empty"))
                    .description("Add one or more folders to monitor for synced media.")
                    .build();
                let add_btn = gtk4::Button::builder()
                    .label("Add Folder…")
                    .halign(gtk4::Align::Center)
                    .build();
                add_btn.add_css_class("suggested-action");
                add_btn.add_css_class("pill");
                let col_n = name.clone();
                let weak = Rc::downgrade(self);
                add_btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.emit(LibraryEvent::AddFolderToCollection(col_n.clone()));
                    }
                });
                status.set_child(Some(&add_btn));
                status
            }
            LibrarySidebarSection::Playlist(name) => adw::StatusPage::builder()
                .icon_name("view-list-symbolic")
                .title(format!("Playlist \"{name}\" Is Empty"))
                .description("Right-click any video card to add items to this playlist.")
                .build(),
            LibrarySidebarSection::Folder(_) => adw::StatusPage::builder()
                .icon_name("folder-open-symbolic")
                .title("No Media Files Here")
                .description("This folder contains no supported video or audio files.")
                .build(),
        }
    }

    fn build_grid_card(
        self: &Rc<Self>,
        cfg: &AppConfig,
        item: &MediaItem,
        queue: &Rc<Vec<MediaItem>>,
        resume: Option<&crate::config::PlaybackResumeEntry>,
        active_playlist: Option<&str>,
        fixed_width: Option<i32>,
    ) -> gtk4::Box {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .valign(gtk4::Align::Start)
            .hexpand(fixed_width.is_none())
            .focusable(true)
            .accessible_role(gtk4::AccessibleRole::Button)
            .build();
        card.add_css_class("library-card");
        card.set_cursor_from_name(Some("pointer"));
        if let Some(w) = fixed_width {
            card.set_width_request(w);
        }

        // Enforce a uniform 16:9 Thumbnail Frame regardless of video/poster aspect ratio
        let thumb_w = fixed_width.unwrap_or(240);
        let thumb_h = (thumb_w as f64 * 9.0 / 16.0).round() as i32;

        let thumb_aspect = gtk4::AspectFrame::builder()
            .xalign(0.5)
            .yalign(0.5)
            .ratio(16.0 / 9.0)
            .obey_child(false)
            .width_request(thumb_w)
            .height_request(thumb_h)
            .hexpand(fixed_width.is_none())
            .vexpand(false)
            .build();

        let overlay = gtk4::Overlay::new();
        overlay.add_css_class("thumb-frame");
        overlay.set_overflow(gtk4::Overflow::Hidden);

        // Keep overlay geometry tied strictly to the AspectFrame allocation so swapping
        // between arbitrary-aspect posters (320xH) and hover-clip tiles (192x108)
        // never triggers layout resizes or non-uniform card heights.
        let frame_spacer = gtk4::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .build();

        let picture = gtk4::Picture::builder()
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Fill)
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .can_target(false)
            .build();

        let placeholder = gtk4::Image::builder()
            .icon_name(if is_audio_file(&item.video_path) {
                "audio-x-generic-symbolic"
            } else {
                "video-x-generic-symbolic"
            })
            .pixel_size(40)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        placeholder.add_css_class("thumb-placeholder-icon");

        let cached_poster: Rc<RefCell<Option<gdk::MemoryTexture>>> = Rc::new(RefCell::new(None));
        let poster_loaded = if let Some(img) = self.thumbnails.get_poster_texture_mem(&item.video_path) {
            let tex = texture_from_decoded_image(&img);
            picture.set_paintable(Some(&tex));
            placeholder.set_visible(false);
            *cached_poster.borrow_mut() = Some(tex);
            true
        } else {
            false
        };

        self.poster_slots.borrow_mut().push(PosterSlot {
            video_path: item.video_path.clone(),
            picture: picture.clone(),
            placeholder: placeholder.clone(),
            cached_texture: cached_poster.clone(),
            loaded: poster_loaded,
        });

        overlay.set_child(Some(&frame_spacer));
        overlay.add_overlay(&picture);
        overlay.set_measure_overlay(&picture, false);
        overlay.set_clip_overlay(&picture, true);
        overlay.add_overlay(&placeholder);
        overlay.set_measure_overlay(&placeholder, false);

        // Top-left Script badge
        if item.primary_funscript.is_some() {
            let badge = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(4)
                .halign(gtk4::Align::Start)
                .valign(gtk4::Align::Start)
                .margin_start(6)
                .margin_top(6)
                .build();
            badge.add_css_class("badge-pill");
            badge.add_css_class("badge-script");
            badge.append(&gtk4::Image::from_icon_name("funsync-script-symbolic"));
            badge.append(&gtk4::Label::new(Some("SYNC")));
            overlay.add_overlay(&badge);
            overlay.set_measure_overlay(&badge, false);
        }

        // Top-right Favorite badge
        if cfg.favorites.contains(&item.video_path) {
            let fav = gtk4::Image::builder()
                .icon_name("emblem-favorite-symbolic")
                .halign(gtk4::Align::End)
                .valign(gtk4::Align::Start)
                .margin_end(6)
                .margin_top(6)
                .build();
            fav.add_css_class("badge-pill");
            fav.add_css_class("badge-favorite");
            overlay.add_overlay(&fav);
            overlay.set_measure_overlay(&fav, false);
        }

        // Bottom-right Duration pill
        if let Some(dur) = item.duration_secs {
            let dur_lbl = gtk4::Label::builder()
                .label(format_time(dur))
                .halign(gtk4::Align::End)
                .valign(gtk4::Align::End)
                .margin_end(6)
                .margin_bottom(8)
                .build();
            dur_lbl.add_css_class("badge-pill");
            dur_lbl.add_css_class("badge-duration");
            dur_lbl.add_css_class("numeric-tabular");
            overlay.add_overlay(&dur_lbl);
            overlay.set_measure_overlay(&dur_lbl, false);
        }

        // Bottom Resume progress bar
        if let Some(res) = resume {
            if res.duration_secs > 1.0 {
                let prog = gtk4::ProgressBar::builder()
                    .fraction((res.position_secs / res.duration_secs).clamp(0.0, 1.0))
                    .valign(gtk4::Align::End)
                    .hexpand(true)
                    .build();
                overlay.add_overlay(&prog);
                overlay.set_measure_overlay(&prog, false);
            }
        }

        thumb_aspect.set_child(Some(&overlay));
        card.append(&thumb_aspect);

        // Title + Metadata Caption
        let title_lbl = gtk4::Label::builder()
            .label(&item.title)
            .halign(gtk4::Align::Fill)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .single_line_mode(true)
            .width_chars(1)
            .max_width_chars(20)
            .hexpand(fixed_width.is_none())
            .build();
        title_lbl.add_css_class("heading");
        card.append(&title_lbl);

        let sub_text = if let Some(res) = resume {
            format!("Resume at {}", format_time(res.position_secs))
        } else {
            format_file_size(item.file_size_bytes)
        };
        let sub_lbl = gtk4::Label::builder()
            .label(&sub_text)
            .halign(gtk4::Align::Fill)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .single_line_mode(true)
            .width_chars(1)
            .max_width_chars(20)
            .hexpand(fixed_width.is_none())
            .build();
        sub_lbl.add_css_class("dim-caption");
        card.append(&sub_lbl);

        // Live 10-second Video Preview Playback on pointer enter/leave
        if !is_audio_file(&item.video_path) {
            let motion = gtk4::EventControllerMotion::new();
            let hovered = Rc::new(Cell::new(false));
            let hover_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            let last_frame = Rc::new(Cell::new(usize::MAX));
            let clip_started_at: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
            let frame_cache: Rc<RefCell<std::collections::HashMap<usize, gdk::MemoryTexture>>> =
                Rc::new(RefCell::new(std::collections::HashMap::new()));

            {
                let hovered = hovered.clone();
                let hover_timer = hover_timer.clone();
                let last_frame = last_frame.clone();
                let clip_started_at = clip_started_at.clone();
                let frame_cache = frame_cache.clone();
                let pic_weak = picture.downgrade();
                let thumbs = self.thumbnails.clone();
                let video_path = item.video_path.clone();
                let dur = item.duration_secs;
                motion.connect_enter(move |_, _, _| {
                    hovered.set(true);
                    thumbs.ensure_hover_previews(&video_path, dur);
                    last_frame.set(usize::MAX);
                    clip_started_at.set(None);
                    frame_cache.borrow_mut().clear();

                    let hovered_in = hovered.clone();
                    let pic_in = pic_weak.clone();
                    let thumbs_in = thumbs.clone();
                    let path_in = video_path.clone();
                    let frame_in = last_frame.clone();
                    let started_in = clip_started_at.clone();
                    let cache_in = frame_cache.clone();
                    let timer_weak = Rc::downgrade(&hover_timer);

                    let id = glib::timeout_add_local(Duration::from_millis(90), move || {
                        if !hovered_in.get() {
                            if let Some(t) = timer_weak.upgrade() {
                                *t.borrow_mut() = None;
                            }
                            return glib::ControlFlow::Break;
                        }
                        let Some(pic) = pic_in.upgrade() else {
                            if let Some(t) = timer_weak.upgrade() {
                                *t.borrow_mut() = None;
                            }
                            return glib::ControlFlow::Break;
                        };
                        let elapsed = match started_in.get() {
                            Some(t) => t.elapsed(),
                            None => Duration::ZERO,
                        };
                        if let Some((img, uv, frame_idx)) =
                            thumbs_in.get_hover_clip_frame_uv_mem(&path_in, elapsed)
                        {
                            if started_in.get().is_none() {
                                started_in.set(Some(Instant::now()));
                            }
                            if frame_idx != frame_in.get() {
                                let tex = cache_in
                                    .borrow_mut()
                                    .entry(frame_idx)
                                    .or_insert_with(|| cropped_texture_from_decoded_image(&img, uv))
                                    .clone();
                                pic.set_paintable(Some(&tex));
                                frame_in.set(frame_idx);
                            }
                        }
                        glib::ControlFlow::Continue
                    });
                    if let Some(old) = hover_timer.borrow_mut().replace(id) {
                        old.remove();
                    }
                });
            }

            {
                let hovered = hovered.clone();
                let hover_timer = hover_timer.clone();
                let clip_started_at = clip_started_at.clone();
                let frame_cache = frame_cache.clone();
                let pic_weak = picture.downgrade();
                let thumbs = self.thumbnails.clone();
                let video_path = item.video_path.clone();
                let dur = item.duration_secs;
                let cached_poster_leave = cached_poster.clone();
                motion.connect_leave(move |_| {
                    hovered.set(false);
                    clip_started_at.set(None);
                    frame_cache.borrow_mut().clear();
                    if let Some(id) = hover_timer.borrow_mut().take() {
                        id.remove();
                    }
                    if let Some(pic) = pic_weak.upgrade() {
                        if let Some(ref tex) = *cached_poster_leave.borrow() {
                            pic.set_paintable(Some(tex));
                        } else if let Some(img) = thumbs.get_poster_texture_mem(&video_path) {
                            let tex = texture_from_decoded_image(&img);
                            pic.set_paintable(Some(&tex));
                            *cached_poster_leave.borrow_mut() = Some(tex);
                        } else {
                            thumbs.ensure_thumbnails(&video_path, dur);
                        }
                    }
                });
            }
            overlay.add_controller(motion);
        }

        // Left-Click & Keyboard Enter/Space Play
        let item_play = item.clone();
        let queue_play = Rc::clone(queue);
        let resume_pos = resume.map(|r| r.position_secs);
        let weak = Rc::downgrade(self);
        let lclick = gtk4::GestureClick::builder().button(1).build();
        lclick.connect_released(move |_, _, _, _| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::PlayItem {
                    item: item_play.clone(),
                    queue: (*queue_play).clone(),
                    resume_pos,
                });
            }
        });
        card.add_controller(lclick);

        {
            let item_key = item.clone();
            let queue_key = Rc::clone(queue);
            let weak_k = Rc::downgrade(self);
            let key_ctrl = gtk4::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
                if matches!(
                    keyval,
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space
                ) {
                    if let Some(this) = weak_k.upgrade() {
                        this.emit(LibraryEvent::PlayItem {
                            item: item_key.clone(),
                            queue: (*queue_key).clone(),
                            resume_pos,
                        });
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            card.add_controller(key_ctrl);
        }

        // Right-Click Context Popover
        let item_ctx = item.clone();
        let queue_ctx = Rc::clone(queue);
        let playlist_ctx = active_playlist.map(|s| s.to_string());
        let card_weak = card.downgrade();
        let weak = Rc::downgrade(self);
        let rclick = gtk4::GestureClick::builder().button(3).build();
        rclick.connect_released(move |_, _, x, y| {
            if let (Some(this), Some(w)) = (weak.upgrade(), card_weak.upgrade()) {
                this.show_media_context_menu(
                    w.upcast_ref::<gtk4::Widget>(),
                    x,
                    y,
                    &item_ctx,
                    &queue_ctx,
                    resume_pos,
                    playlist_ctx.as_deref(),
                );
            }
        });
        card.add_controller(rclick);

        card
    }

    fn build_list_row(
        self: &Rc<Self>,
        cfg: &AppConfig,
        item: &MediaItem,
        queue: &Rc<Vec<MediaItem>>,
        active_playlist: Option<&str>,
    ) -> adw::ActionRow {
        let resume = cfg.resume_history.get(&item.video_path);
        let dur_str = item
            .duration_secs
            .map(format_time)
            .unwrap_or_else(|| "--:--".to_string());
        let resume_str = resume
            .map(|r| format!(" • Resume at {}", format_time(r.position_secs)))
            .unwrap_or_default();
        let sub = format!(
            "{dur_str} • {}{}{}",
            format_file_size(item.file_size_bytes),
            if item.primary_funscript.is_some() {
                " • Scripted"
            } else {
                ""
            },
            resume_str
        );
        let row = adw::ActionRow::builder()
            .title(gtk4::glib::markup_escape_text(&item.title).as_str())
            .subtitle(gtk4::glib::markup_escape_text(&sub).as_str())
            .activatable(true)
            .build();

        // Compact 16:9 thumbnail frame + resume progress bar in List View
        let thumb_frame = gtk4::Overlay::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        thumb_frame.add_css_class("thumb-frame");
        thumb_frame.set_overflow(gtk4::Overflow::Hidden);

        let thumb_spacer = gtk4::Box::builder()
            .width_request(72)
            .height_request(40)
            .hexpand(false)
            .vexpand(false)
            .build();
        let placeholder = gtk4::Image::builder()
            .icon_name(if is_audio_file(&item.video_path) {
                "audio-x-generic-symbolic"
            } else {
                "video-x-generic-symbolic"
            })
            .pixel_size(20)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .can_target(false)
            .build();
        placeholder.add_css_class("thumb-placeholder-icon");
        let picture = gtk4::Picture::builder()
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Fill)
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .can_target(false)
            .build();

        let cached_poster: Rc<RefCell<Option<gdk::MemoryTexture>>> = Rc::new(RefCell::new(None));
        let poster_loaded = if let Some(img) = self.thumbnails.get_poster_texture_mem(&item.video_path) {
            let tex = texture_from_decoded_image(&img);
            picture.set_paintable(Some(&tex));
            placeholder.set_visible(false);
            *cached_poster.borrow_mut() = Some(tex);
            true
        } else {
            false
        };
        self.poster_slots.borrow_mut().push(PosterSlot {
            video_path: item.video_path.clone(),
            picture: picture.clone(),
            placeholder: placeholder.clone(),
            cached_texture: cached_poster,
            loaded: poster_loaded,
        });

        thumb_frame.set_child(Some(&thumb_spacer));
        thumb_frame.add_overlay(&placeholder);
        thumb_frame.set_measure_overlay(&placeholder, false);
        thumb_frame.add_overlay(&picture);
        thumb_frame.set_measure_overlay(&picture, false);
        thumb_frame.set_clip_overlay(&picture, true);

        if let Some(res) = resume {
            if res.duration_secs > 1.0 {
                let prog = gtk4::ProgressBar::builder()
                    .fraction((res.position_secs / res.duration_secs).clamp(0.0, 1.0))
                    .valign(gtk4::Align::End)
                    .hexpand(true)
                    .build();
                thumb_frame.add_overlay(&prog);
                thumb_frame.set_measure_overlay(&prog, false);
            }
        }
        row.add_prefix(&thumb_frame);

        if item.primary_funscript.is_some() {
            let badge = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk4::Align::Center)
                .build();
            badge.add_css_class("badge-pill");
            badge.add_css_class("badge-script");
            badge.append(&gtk4::Image::from_icon_name("funsync-script-symbolic"));
            badge.append(&gtk4::Label::new(Some("SYNC")));
            row.add_suffix(&badge);
        }

        if cfg.favorites.contains(&item.video_path) {
            row.add_suffix(&gtk4::Image::from_icon_name("emblem-favorite-symbolic"));
        }

        let item_p = item.clone();
        let queue_p = Rc::clone(queue);
        let resume_pos = resume.map(|r| r.position_secs);
        let weak = Rc::downgrade(self);
        row.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(LibraryEvent::PlayItem {
                    item: item_p.clone(),
                    queue: (*queue_p).clone(),
                    resume_pos,
                });
            }
        });

        let item_c = item.clone();
        let queue_c = Rc::clone(queue);
        let pl_c = active_playlist.map(|s| s.to_string());
        let row_weak = row.downgrade();
        let weak = Rc::downgrade(self);
        let rclick = gtk4::GestureClick::builder().button(3).build();
        rclick.connect_released(move |_, _, x, y| {
            if let (Some(this), Some(rw)) = (weak.upgrade(), row_weak.upgrade()) {
                this.show_media_context_menu(
                    rw.upcast_ref::<gtk4::Widget>(),
                    x,
                    y,
                    &item_c,
                    &queue_c,
                    resume_pos,
                    pl_c.as_deref(),
                );
            }
        });
        row.add_controller(rclick);

        row
    }

    #[allow(clippy::too_many_arguments)]
    fn show_media_context_menu(
        self: &Rc<Self>,
        parent: &gtk4::Widget,
        x: f64,
        y: f64,
        item: &MediaItem,
        queue: &Rc<Vec<MediaItem>>,
        resume_pos: Option<f64>,
        active_playlist: Option<&str>,
    ) {
        let vbox = make_menu_vbox();

        let play_btn = flat_menu_btn("Play Now");
        let queue_btn = flat_menu_btn("Play Next in Queue");
        let is_fav = self.last_favorites_snapshot.borrow().contains(&item.video_path);
        let fav_btn = flat_menu_btn(if is_fav {
            "Remove from Favorites"
        } else {
            "Add to Favorites"
        });
        let ai_btn = flat_menu_btn("Generate AI Funscript…");
        let reveal_btn = flat_menu_btn("Show in File Manager");

        vbox.append(&play_btn);
        vbox.append(&queue_btn);
        vbox.append(&fav_btn);
        vbox.append(&ai_btn);

        let pl_names = self.last_playlists_snapshot.borrow().clone();
        let mut pl_buttons: Vec<(String, gtk4::Button)> = Vec::new();
        if !pl_names.is_empty() {
            vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
            let hdr = gtk4::Label::builder()
                .label("Add to Playlist")
                .halign(gtk4::Align::Start)
                .margin_start(8)
                .build();
            hdr.add_css_class("dim-caption");
            vbox.append(&hdr);
            for pl in pl_names {
                let btn = flat_menu_btn(&format!("+ {pl}"));
                vbox.append(&btn);
                pl_buttons.push((pl, btn));
            }
        }

        let remove_pl_btn = active_playlist.map(|pl| {
            vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
            let btn = flat_menu_btn(&format!("Remove from \"{pl}\""));
            btn.add_css_class("destructive-action");
            vbox.append(&btn);
            (pl.to_string(), btn)
        });

        vbox.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        vbox.append(&reveal_btn);

        let pop = popup_at(parent, x, y, vbox);

        {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let it = item.clone();
            let q = Rc::clone(queue);
            play_btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::PlayItem {
                        item: it.clone(),
                        queue: (*q).clone(),
                        resume_pos,
                    });
                }
            });
        }
        {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let it = item.clone();
            queue_btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::EnqueueNext(it.clone()));
                }
            });
        }
        {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let path = item.video_path.clone();
            fav_btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::ToggleFavorite(path.clone()));
                }
            });
        }
        {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let it = item.clone();
            ai_btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::OpenAiDialogFor(it.clone()));
                }
            });
        }
        for (pl, btn) in pl_buttons {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let path = item.video_path.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::AddToPlaylist(pl.clone(), path.clone()));
                }
            });
        }
        if let Some((pl, btn)) = remove_pl_btn {
            let p = pop.clone();
            let w = Rc::downgrade(self);
            let path = item.video_path.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::RemoveFromPlaylist(pl.clone(), path.clone()));
                }
            });
        }
        {
            let path = item.video_path.clone();
            let w = Rc::downgrade(self);
            reveal_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(this) = w.upgrade() {
                    this.emit(LibraryEvent::RevealInFileManager(path.clone()));
                }
            });
        }
    }
}

type SidebarContextFn = Box<dyn Fn(&gtk4::Widget, f64, f64)>;

fn make_menu_vbox() -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build()
}

fn flat_menu_btn(label: &str) -> gtk4::Button {
    let lbl = gtk4::Label::builder()
        .label(label)
        .halign(gtk4::Align::Start)
        .build();
    let btn = gtk4::Button::builder().child(&lbl).build();
    btn.add_css_class("flat");
    btn
}

fn popup_at(parent: &gtk4::Widget, x: f64, y: f64, child: gtk4::Box) -> gtk4::Popover {
    let pop = gtk4::Popover::builder()
        .child(&child)
        .has_arrow(false)
        .build();
    pop.set_parent(parent);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    pop.connect_closed(|p| {
        p.unparent();
    });
    pop.popup();
    pop
}
