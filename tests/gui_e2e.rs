mod gui_support;

use funsync_player_rs::config::{AppConfig, AspectRatioMode, ConfigSaver, ThemePreset, ViewMode};
use funsync_player_rs::intiface::IntifaceClient;
use funsync_player_rs::library::{get_mounted_drives, get_system_places, LibraryManager};
use funsync_player_rs::mpv_controller::MpvController;
use funsync_player_rs::sync_worker::SyncWorker;
use funsync_player_rs::thumbnails::ThumbnailManager;
use funsync_player_rs::ui::app::FunsyncWindow;
use funsync_player_rs::ui::calibration_drawer::RightDrawerTab;
use gtk4::gio;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gui_support::display::HeadlessDisplayGuard;
use gui_support::driver::{
    collect_widgets, find_button_with_label, find_popover_with_text, find_widget_with_text,
    widget_contains_text, GuiDriver,
};
use gui_support::mock_intiface::MockIntifaceServer;
use gui_support::sandbox::TestSandbox;
use gui_support::visual_audit::{
    assert_buttons_by_tooltips, assert_grid_cards_and_thumbnails, assert_horizontal_row_aligned,
    assert_horizontal_row_aligned_with_tol, assert_list_rows_and_thumbnails,
    assert_no_pairwise_overlap, assert_rendered_visually_active, assert_similar_sizes,
    assert_within_bounds, find_button_by_tooltip, find_widgets_by_css_class,
    fraction_pixels_changed, measure_in, window_rect, WidgetRect,
};

struct GuiCtx<'a> {
    sandbox: &'a TestSandbox,
    driver: &'a GuiDriver<'a>,
    mock_ws: &'a MockIntifaceServer,
}

fn main() {
    // 1. Strict sandbox & headless display MUST be configured before adw::init() or AppConfig::load()
    let sandbox = TestSandbox::create();
    let display = HeadlessDisplayGuard::start();
    assert!(
        display.has_xdotool,
        "xdotool must be available in nix-shell for GUI E2E tests"
    );

    adw::init().expect("initialize libadwaita");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let mock_ws = MockIntifaceServer::start(&rt);

    let initial_cfg = AppConfig {
        current_dir: Some(sandbox.media_dir.clone()),
        ai_scripts_dir: sandbox.ai_scripts_dir.clone(),
        ai_generator_dir: sandbox.root.join("ai_generator_unused"),
        intiface_url: mock_ws.url.clone(),
        show_hidden_files: false,
        osd_auto_hide_secs: 2.5,
        seek_step_secs: 5.0,
        fast_seek: false,
        ..AppConfig::default()
    };

    let config = Arc::new(RwLock::new(initial_cfg));
    let saver_cell = Rc::new(RefCell::new(Some(ConfigSaver::for_path(
        sandbox.config_path.clone(),
        Duration::from_millis(50),
    ))));

    let (intiface, _intiface_task) = rt.block_on(async { IntifaceClient::new(mock_ws.url.clone()) });
    intiface.set_config(config.clone());

    let library = LibraryManager::new_async(
        sandbox.media_dir.clone(),
        false,
        Some(sandbox.ai_scripts_dir.clone()),
    );
    let mpv_ctrl = MpvController::new();
    let thumbnails = ThumbnailManager::with_cache_dir(sandbox.cache_dir.clone());
    let sync_worker = SyncWorker::new(config.clone(), mpv_ctrl.clone(), intiface.clone());

    let app = adw::Application::builder()
        .application_id("com.funsync.Player.GuiTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let window_holder: Rc<RefCell<Option<Rc<FunsyncWindow>>>> = Rc::new(RefCell::new(None));
    {
        let holder = window_holder.clone();
        let cfg_c = config.clone();
        let saver_c = saver_cell.clone();
        let intiface_c = intiface.clone();
        let lib_c = library.clone();
        let mpv_c = mpv_ctrl.clone();
        let sync_c = sync_worker.clone();
        let thumb_c = thumbnails.clone();
        app.connect_activate(move |adw_app| {
            if holder.borrow().is_some() {
                return;
            }
            let saver = saver_c
                .borrow_mut()
                .take()
                .expect("ConfigSaver available on activate");
            let win = FunsyncWindow::build_and_present_with_saver(
                adw_app,
                cfg_c.clone(),
                saver,
                intiface_c.clone(),
                lib_c.clone(),
                mpv_c.clone(),
                sync_c.clone(),
                thumb_c.clone(),
                None,
            );
            *holder.borrow_mut() = Some(win);
        });
    }

    app.register(gio::Cancellable::NONE)
        .expect("register adw::Application");
    app.activate();

    let win = window_holder
        .borrow()
        .clone()
        .expect("FunsyncWindow created on activate");
    let driver = GuiDriver::attach(win.clone(), &display);

    let ctx = GuiCtx {
        sandbox: &sandbox,
        driver: &driver,
        mock_ws: &mock_ws,
    };

    type GuiTestFn = fn(&GuiCtx);
    let tests: [(&str, GuiTestFn); 11] = [
        ("1. sandbox_isolation_and_filesystem_browsing", test_sandbox_and_filesystem_browsing),
        ("2. start_video_opengl_stage_and_pause_resume", test_start_video_and_pause_resume),
        ("3. fullscreen_transitions", test_fullscreen_transitions),
        ("4. seeking_timeline_scrubbing_and_frame_step", test_seeking_scrubbing_and_frame_step),
        ("5. volume_mute_speed_aspect_tracks_and_context_menu", test_volume_mute_speed_tracks_and_context_menu),
        ("6. mini_player_pill_and_library_return", test_mini_player_pill_and_library_return),
        ("7. inspector_queue_mock_intiface_and_panic_stop", test_inspector_queue_mock_intiface_and_panic_stop),
        ("8. dialogs_palette_preferences_shortcuts_console_ai", test_dialogs_and_overlays),
        ("9. visual_library_headers_cards_thumbnails_and_mini_player", test_visual_library_layout),
        ("10. visual_player_osd_inspector_fullscreen_and_gl_stage", test_visual_player_layout),
        ("11. visual_dialogs_preferences_and_command_palette", test_visual_dialogs_layout),
    ];

    println!(
        "Running {} GUI E2E tests (headless_x11={})...",
        tests.len(),
        display.is_headless_x11()
    );
    let total_tests = tests.len();
    for (name, func) in tests {
        print!("  test {name} ... ");
        func(&ctx);
        println!("ok");
    }

    win.flush_config_saver();
    win.window().close();
    win.window().destroy();
    driver.pump_ms(120);
    drop(driver);
    drop(win);
    *window_holder.borrow_mut() = None;
    drop(app);
    drop(sync_worker);
    drop(thumbnails);
    drop(mpv_ctrl);
    drop(library);
    drop(_intiface_task);
    drop(intiface);
    drop(mock_ws);
    drop(rt);
    gui_support::driver::pump_once();
    if let Some(d) = gtk4::gdk::Display::default() {
        d.close();
    }
    drop(display);
    drop(sandbox);
    println!("All {total_tests} GUI E2E tests passed!");
}

fn find_library_card(ctx: &GuiCtx, title_substr: &str) -> gtk4::Box {
    let cards: Vec<gtk4::Box> = collect_widgets::<gtk4::Box>(ctx.driver.win.library_view().content_box())
        .into_iter()
        .filter(|b| b.has_css_class("library-card") && widget_contains_text(b, title_substr))
        .collect();
    cards
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("Could not find library card matching '{title_substr}'"))
}

fn test_sandbox_and_filesystem_browsing(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let lv = win.library_view();

    // Verify sandbox isolation: Places & Drives must never expose real home, /, or /run/media
    let places = get_system_places();
    assert!(
        places.iter().all(|p| p.path.starts_with(&ctx.sandbox.root)),
        "System places leaked outside sandbox: {places:?}"
    );
    assert!(
        places.iter().any(|p| p.name == "Sandbox Root"),
        "Expected Sandbox Root in places: {places:?}"
    );
    assert!(
        get_mounted_drives().is_empty(),
        "Mounted drives must be empty in sandbox mode"
    );
    assert!(!widget_contains_text(lv.sidebar_list(), "Root Filesystem"));
    assert!(widget_contains_text(lv.sidebar_list(), "Sandbox Root"));

    // Wait for initial directory scan to populate media_dir
    ctx.driver.pump_until(
        Duration::from_secs(6),
        "initial media_dir items rendered",
        || {
            let st = win.library().get_state();
            !st.is_scanning
                && widget_contains_text(lv.content_box(), "alpha_clip")
                && find_button_with_label(lv.content_box(), "nested_folder").is_some()
        },
    );

    // Decoys & hidden files must not be shown
    assert!(!widget_contains_text(lv.content_box(), "notes.txt"));
    assert!(!widget_contains_text(lv.content_box(), "hidden_clip"));
    assert!(widget_contains_text(lv.content_box(), "gamma_track"));

    // 1) Click folder card "nested_folder"
    let nested_btn = find_button_with_label(lv.content_box(), "nested_folder")
        .expect("nested_folder button");
    ctx.driver.click_widget(&nested_btn, 1);

    ctx.driver.pump_until(
        Duration::from_secs(5),
        "navigated into nested_folder",
        || {
            win.library().get_state().current_dir == ctx.sandbox.nested_dir
                && widget_contains_text(lv.content_box(), "beta_clip")
                && find_button_with_label(lv.content_box(), "sub_folder").is_some()
                && lv.back_btn().is_sensitive()
        },
    );

    // 2) Navigate into sub_folder
    let sub_btn = find_button_with_label(lv.content_box(), "sub_folder")
        .expect("sub_folder button");
    ctx.driver.click_widget(&sub_btn, 1);

    ctx.driver.pump_until(
        Duration::from_secs(5),
        "navigated into sub_folder",
        || {
            win.library().get_state().current_dir == ctx.sandbox.sub_dir
                && widget_contains_text(lv.content_box(), "delta_clip")
        },
    );

    // 3) Back / Forward / Up buttons
    lv.back_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "Back to nested_folder", || {
        win.library().get_state().current_dir == ctx.sandbox.nested_dir
            && lv.forward_btn().is_sensitive()
    });

    lv.forward_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "Forward to sub_folder", || {
        win.library().get_state().current_dir == ctx.sandbox.sub_dir
    });

    lv.up_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "Up to nested_folder", || {
        win.library().get_state().current_dir == ctx.sandbox.nested_dir
    });

    // 4) Alt+Left / Alt+Right / Alt+Up keyboard navigation
    ctx.driver.focus_main_window();
    ctx.driver.send_key("alt+Left");
    ctx.driver.pump_until(Duration::from_secs(4), "Alt+Left back", || {
        win.library().get_state().current_dir == ctx.sandbox.sub_dir
    });
    ctx.driver.send_key("alt+Up");
    ctx.driver.pump_until(Duration::from_secs(4), "Alt+Up parent", || {
        win.library().get_state().current_dir == ctx.sandbox.nested_dir
    });

    // Verify Up clamping at sandbox root (cannot escape to /tmp or /)
    lv.up_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "Up to media_dir", || {
        win.library().get_state().current_dir == ctx.sandbox.media_dir
    });
    lv.up_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "Up to sandbox root", || {
        win.library().get_state().current_dir == ctx.sandbox.root && !lv.up_btn().is_sensitive()
    });

    // 5) Path Bar (Ctrl+L): invalid path + outside-sandbox rejection + valid navigation
    ctx.driver.send_key("ctrl+l");
    ctx.driver.pump_until(Duration::from_secs(2), "path entry active", || {
        lv.edit_path_btn().is_active()
    });
    lv.path_entry().set_text("/");
    ctx.driver.pump_ms(40);
    assert!(
        lv.path_entry().has_css_class("error"),
        "Outside-sandbox path '/' must trigger error CSS class"
    );
    lv.path_entry().emit_activate();
    ctx.driver.pump_ms(80);
    assert_eq!(win.library().get_state().current_dir, ctx.sandbox.root);

    lv.path_entry().set_text(&ctx.sandbox.media_dir.to_string_lossy());
    ctx.driver.pump_ms(40);
    assert!(!lv.path_entry().has_css_class("error"));
    lv.path_entry().emit_activate();
    ctx.driver.pump_until(Duration::from_secs(4), "Path entry navigated to media_dir", || {
        win.library().get_state().current_dir == ctx.sandbox.media_dir
            && widget_contains_text(lv.content_box(), "alpha_clip")
    });

    // 6) Search Bar (Ctrl+F)
    ctx.driver.send_key("ctrl+f");
    ctx.driver.pump_until(Duration::from_secs(2), "search bar opened", || {
        lv.search_bar().is_search_mode()
    });
    lv.search_entry().set_text("alpha");
    ctx.driver.pump_until(Duration::from_secs(3), "search filtered to alpha_clip", || {
        widget_contains_text(lv.content_box(), "alpha_clip")
            && !widget_contains_text(lv.content_box(), "gamma_track")
    });
    lv.search_entry().set_text("");
    ctx.driver.pump_until(Duration::from_secs(3), "search cleared restores gamma_track", || {
        widget_contains_text(lv.content_box(), "gamma_track")
    });
    lv.search_bar().set_search_mode(false);
    ctx.driver.pump_ms(60);

    // 7) View Mode toggle (Grid -> List -> Grid)
    lv.view_mode_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "switched to List view", || {
        win.config().read().view_mode == ViewMode::List
            && !collect_widgets::<adw::ActionRow>(lv.content_box()).is_empty()
    });
    lv.view_mode_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "switched back to Grid view", || {
        win.config().read().view_mode == ViewMode::Grid
            && widget_contains_text(lv.content_box(), "alpha_clip")
    });

    // 8) Filter Popover ("Scripted" -> "All")
    lv.filter_btn().popup();
    ctx.driver.pump_ms(80);
    let filter_pop = lv.filter_btn().popover().expect("filter popover attached");
    find_button_with_label(&filter_pop, "Scripted")
        .expect("Scripted filter button")
        .emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "filtered to scripted only", || {
        widget_contains_text(lv.content_box(), "alpha_clip")
            && !widget_contains_text(lv.content_box(), "gamma_track")
    });
    lv.filter_btn().popup();
    ctx.driver.pump_ms(80);
    find_button_with_label(&filter_pop, "All")
        .expect("All filter button")
        .emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "restored All Media", || {
        widget_contains_text(lv.content_box(), "gamma_track")
    });

    // 9) Pin Folder & Right-Click Favorite on alpha_clip
    lv.pin_folder_btn().set_active(true);
    ctx.driver.pump_until(Duration::from_secs(2), "folder pinned to sidebar", || {
        win.config().read().is_folder_pinned(&ctx.sandbox.media_dir)
    });
    lv.pin_folder_btn().set_active(false);
    ctx.driver.pump_ms(80);

    let alpha_card = find_library_card(ctx, "alpha_clip");
    ctx.driver.click_widget(&alpha_card, 3);
    ctx.driver.pump_until(Duration::from_secs(2), "card context menu opened", || {
        find_popover_with_text(win.window(), "Add to Favorites").is_some()
    });
    let card_pop = find_popover_with_text(win.window(), "Add to Favorites").unwrap();
    find_button_with_label(&card_pop, "Add to Favorites")
        .expect("Add to Favorites button")
        .emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "alpha_clip added to favorites", || {
        win.config().read().favorites.contains(&ctx.sandbox.alpha_video)
    });
    // Wait for popover dismissal and content grid rebuild to settle before next test
    ctx.driver.pump_ms(160);
}

fn test_start_video_and_pause_resume(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let pv = win.player_view();

    let alpha_card = find_library_card(ctx, "alpha_clip");
    ctx.driver.click_widget(&alpha_card, 1);

    ctx.driver.pump_until(Duration::from_secs(4), "switched to player view", || {
        win.is_player_view()
    });

    ctx.driver.pump_until(
        Duration::from_secs(8),
        "OpenGL realized and alpha_clip playing",
        || {
            let playing_ok = win
                .embedded_player()
                .borrow()
                .as_ref()
                .is_some_and(|p| {
                    !p.is_paused()
                        && p.get_duration().unwrap_or(0.0) > 5.0
                        && p.get_time_pos().unwrap_or(0.0) > 0.25
                });
            pv.gl_area().is_realized()
                && !pv.gl_error_banner_revealed()
                && pv.title_text().contains("alpha_clip")
                && pv.script_pill_visible()
                && playing_ok
        },
    );

    // Pause / Resume via Play Button
    pv.play_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "paused via button", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| p.is_paused())
    });
    assert_eq!(pv.hud_text(), "Paused");

    pv.play_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "resumed via button", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| !p.is_paused())
    });
    assert_eq!(pv.hud_text(), "Playing");

    // Pause / Resume via Space key
    ctx.driver.focus_main_window();
    ctx.driver.send_key("space");
    ctx.driver.pump_until(Duration::from_secs(3), "paused via Space", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| p.is_paused())
    });
    ctx.driver.send_key("space");
    ctx.driver.pump_until(Duration::from_secs(3), "resumed via Space", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| !p.is_paused())
    });

    // Pause / Resume via single-click on GtkGLArea (past 150ms double-click grace delay)
    ctx.driver.click_widget(pv.gl_area(), 1);
    ctx.driver.pump_ms(240);
    ctx.driver.pump_until(Duration::from_secs(3), "paused via stage click", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| p.is_paused())
    });

    ctx.driver.click_widget(pv.gl_area(), 1);
    ctx.driver.pump_ms(240);
    ctx.driver.pump_until(Duration::from_secs(3), "resumed via stage click", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| !p.is_paused())
    });
}

fn test_fullscreen_transitions(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let pv = win.player_view();

    // 1) Fullscreen button -> Escape exits fullscreen (and keeps Player view!)
    pv.fullscreen_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(4), "entered fullscreen via button", || {
        win.window().is_fullscreen()
    });
    ctx.driver.pump_ms(120);
    assert!(win.is_player_view());

    ctx.driver.send_key("Escape");
    ctx.driver.pump_until(Duration::from_secs(4), "exited fullscreen via Escape", || {
        !win.window().is_fullscreen()
    });
    assert!(win.is_player_view(), "Escape from fullscreen must stay in Player view");

    // 2) Keyboard 'f' -> Double-click GtkGLArea exits fullscreen
    ctx.driver.send_key("f");
    ctx.driver.pump_until(Duration::from_secs(4), "entered fullscreen via 'f'", || {
        win.window().is_fullscreen()
    });
    ctx.driver.pump_ms(120);

    ctx.driver.double_click_widget(pv.gl_area());
    ctx.driver.pump_until(Duration::from_secs(4), "exited fullscreen via double-click", || {
        !win.window().is_fullscreen()
    });
}

fn test_seeking_scrubbing_and_frame_step(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let pv = win.player_view();
    let tl = pv.timeline();

    // Ensure near start first
    ctx.driver.send_key("Left");
    ctx.driver.pump_ms(200);
    let pos_before = win
        .embedded_player()
        .borrow()
        .as_ref()
        .and_then(|p| p.get_time_pos())
        .unwrap_or(0.0);

    // 1) Keyboard Right / Left seek
    ctx.driver.send_key("Right");
    ctx.driver.pump_until(Duration::from_secs(3), "seek forward +5s", || {
        let p = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_time_pos())
            .unwrap_or(0.0);
        p >= pos_before + 3.0
    });
    assert_eq!(pv.hud_text(), "+5s");

    ctx.driver.send_key("Left");
    ctx.driver.pump_until(Duration::from_secs(3), "seek backward -5s", || {
        let p = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_time_pos())
            .unwrap_or(99.0);
        p < pos_before + 2.5
    });
    assert_eq!(pv.hud_text(), "-5s");

    // 2) Timeline hover preview popover keeps uniform thumbnail dimensions across timestamps
    ctx.driver.move_over_widget(tl.widget(), 0.25, 0.5);
    ctx.driver.pump_until(Duration::from_secs(3), "timeline hover preview visible", || {
        tl.is_popover_visible() && tl.preview_frame().is_visible() && tl.preview_time_text() != "0:00"
    });
    let time_a = tl.preview_time_text();
    let frame_a = (tl.preview_frame().width(), tl.preview_frame().height());
    assert_eq!(frame_a, (168, 94));
    ctx.driver.pump_ms(250);
    assert_eq!(
        (tl.preview_frame().width(), tl.preview_frame().height()),
        (168, 94),
        "timeline hover thumbnail size must stay constant after exact-frame upgrade"
    );

    ctx.driver.move_over_widget(tl.widget(), 0.62, 0.5);
    ctx.driver.pump_until(Duration::from_secs(3), "timeline hover preview moved", || {
        tl.is_popover_visible() && tl.preview_frame().is_visible() && tl.preview_time_text() != time_a
    });
    assert_eq!(
        (tl.preview_frame().width(), tl.preview_frame().height()),
        (168, 94),
        "timeline hover thumbnail size must stay constant at second timestamp"
    );
    ctx.driver.pump_ms(250);
    assert_eq!(
        (tl.preview_frame().width(), tl.preview_frame().height()),
        (168, 94),
        "timeline hover thumbnail size must stay constant after second timestamp settles"
    );

    // 3) Timeline drag-scrub from 15% to 75%
    ctx.driver.drag_widget_horizontal(tl.widget(), 0.15, 0.75);
    ctx.driver.pump_until(Duration::from_secs(4), "timeline drag-scrub settled near 75%", || {
        let p = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_time_pos())
            .unwrap_or(0.0);
        let dur = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_duration())
            .unwrap_or(8.0);
        p >= dur * 0.55 && p <= dur * 0.95
    });

    // 4) Frame stepping forward & backward while paused
    ctx.driver.send_key("space");
    ctx.driver.pump_until(Duration::from_secs(3), "paused for frame step", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| p.is_paused())
    });

    ctx.driver.send_key("period");
    ctx.driver.pump_until(Duration::from_secs(2), "frame step forward HUD", || {
        pv.hud_text() == "Frame +1"
    });

    ctx.driver.send_key("comma");
    ctx.driver.pump_until(Duration::from_secs(2), "frame step back HUD", || {
        pv.hud_text() == "Frame -1"
    });

    // Resume playback and scrub backward near start so subsequent tests stay well before EOF
    ctx.driver.send_key("space");
    ctx.driver.pump_until(Duration::from_secs(3), "resumed after frame step", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| !p.is_paused())
    });
    ctx.driver.drag_widget_horizontal(tl.widget(), 0.65, 0.08);
    ctx.driver.pump_until(Duration::from_secs(3), "scrubbed back near start", || {
        let p = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_time_pos())
            .unwrap_or(99.0);
        let dur = win
            .embedded_player()
            .borrow()
            .as_ref()
            .and_then(|pl| pl.get_duration())
            .unwrap_or(30.0);
        p < dur * 0.30
    });
}

fn test_volume_mute_speed_tracks_and_context_menu(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let pv = win.player_view();

    // 1) Volume slider & mouse wheel scroll over stage
    pv.volume_scale().set_value(50.0);
    ctx.driver.pump_until(Duration::from_secs(2), "volume set to 50", || {
        (win.config().read().volume - 50.0).abs() < 1.0
    });

    ctx.driver.scroll_widget(pv.gl_area(), true, 2);
    ctx.driver.pump_until(Duration::from_secs(2), "volume increased via scroll", || {
        win.config().read().volume > 52.0
    });

    // 2) Mute via 'm' & button
    ctx.driver.send_key("m");
    ctx.driver.pump_until(Duration::from_secs(2), "muted via M", || {
        win.config().read().volume < 0.5 && pv.hud_text() == "Muted"
    });
    pv.mute_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "unmuted via button", || {
        win.config().read().volume > 10.0
    });

    // 3) Speed key ']' and Speed Popover
    ctx.driver.send_key("bracketright");
    ctx.driver.pump_until(Duration::from_secs(2), "speed 1.25x via ']'", || {
        win.embedded_player()
            .borrow()
            .as_ref()
            .is_some_and(|p| (p.get_speed() - 1.25).abs() < 0.05)
    });
    pv.speed_btn().popup();
    ctx.driver.pump_ms(80);
    let spd_pop = pv.speed_btn().popover().expect("speed popover attached");
    let btn_15 = find_button_with_label(&spd_pop, "1.5").expect("1.5x speed button");
    btn_15.emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "speed 1.5x via popover", || {
        win.embedded_player()
            .borrow()
            .as_ref()
            .is_some_and(|p| (p.get_speed() - 1.5).abs() < 0.05)
    });
    // Reset to 1.0x
    pv.speed_btn().popup();
    ctx.driver.pump_ms(60);
    if let Some(b) = find_button_with_label(&spd_pop, "1.0") {
        b.emit_clicked();
    }
    spd_pop.popdown();
    ctx.driver.pump_ms(80);

    // 4) Aspect ratio cycle via 'a'
    ctx.driver.send_key("a");
    ctx.driver.pump_until(Duration::from_secs(2), "aspect ratio cycled", || {
        win.config().read().aspect_ratio != AspectRatioMode::Auto
            && pv.hud_text().starts_with("Aspect:")
    });

    // 5) Tracks & Playback popover
    pv.tracks_btn().popup();
    ctx.driver.pump_ms(120);
    assert!(
        !collect_widgets::<gtk4::Button>(pv.audio_tracks_box()).is_empty(),
        "Expected audio track buttons in tracks popover"
    );
    assert!(
        !collect_widgets::<gtk4::Button>(pv.sub_tracks_box()).is_empty(),
        "Expected subtitle track buttons in tracks popover"
    );
    let tracks_pop = pv.tracks_btn().popover().expect("tracks popover attached");
    if let Some(plus_btn) = find_button_with_label(&tracks_pop, "+50") {
        plus_btn.emit_clicked();
        ctx.driver.pump_ms(80);
        assert!(pv.audio_delay_text().contains("50"));
    }
    pv.shuffle_item_btn().set_active(true);
    ctx.driver.pump_ms(60);
    assert!(win.config().read().shuffle_mode);
    pv.shuffle_item_btn().set_active(false);
    let initial_repeat = win.config().read().repeat_mode;
    pv.repeat_item_btn().emit_clicked();
    ctx.driver.pump_ms(60);
    assert_ne!(win.config().read().repeat_mode, initial_repeat);
    pv.repeat_item_btn().emit_clicked();
    ctx.driver.pump_ms(60);
    pv.repeat_item_btn().emit_clicked();
    ctx.driver.pump_ms(60);
    assert_eq!(win.config().read().repeat_mode, initial_repeat);
    tracks_pop.popdown();
    ctx.driver.pump_ms(60);

    // 6) Stage right-click context menu
    ctx.driver.click_widget(pv.gl_area(), 3);
    ctx.driver.pump_until(Duration::from_secs(2), "stage context menu opened", || {
        find_popover_with_text(win.window(), "Cycle Aspect Ratio").is_some()
    });
    let stage_pop = find_popover_with_text(win.window(), "Cycle Aspect Ratio").unwrap();
    let prev_ar = win.config().read().aspect_ratio;
    find_button_with_label(&stage_pop, "Cycle Aspect Ratio")
        .expect("Cycle Aspect Ratio item")
        .emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "aspect cycled via context menu", || {
        win.config().read().aspect_ratio != prev_ar
    });
    stage_pop.popdown();
    ctx.driver.pump_ms(80);
}

fn test_mini_player_pill_and_library_return(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let lv = win.library_view();

    ctx.driver.focus_main_window();

    // Ensure playing
    if win
        .embedded_player()
        .borrow()
        .as_ref()
        .is_some_and(|p| p.is_paused())
    {
        ctx.driver.send_key("space");
        ctx.driver.pump_ms(120);
    }

    // Press Escape in Player -> returns to Library with Mini-Player pill revealed
    ctx.driver.send_key("Escape");
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        gui_support::driver::pump_once();
        if win.is_library_view()
            && lv.mini_revealer_revealed()
            && lv.mini_title_text().contains("alpha_clip")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(
        win.is_library_view()
            && lv.mini_revealer_revealed()
            && lv.mini_title_text().contains("alpha_clip"),
        "returned to Library with mini-player failed: is_lib={}, mini_rev={}, mini_title={:?}, is_fs={}, insp_open={}, focus={:?}, path={:?}",
        win.is_library_view(),
        lv.mini_revealer_revealed(),
        lv.mini_title_text(),
        win.window().is_fullscreen(),
        win.player_view().is_inspector_open(),
        gtk4::prelude::RootExt::focus(win.window()).map(|w| w.widget_name()),
        win.embedded_player().borrow().as_ref().and_then(|p| p.get_path())
    );

    // Toggle pause via mini-player button
    lv.mini_play_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "paused via mini-player", || {
        win.embedded_player().borrow().as_ref().is_some_and(|p| p.is_paused())
    });

    // Return to Cinema via mini-player button
    lv.mini_open_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "returned to Cinema via mini-player", || {
        win.is_player_view()
    });

    // Back to Library and Stop via mini-player Stop button
    ctx.driver.send_key("Escape");
    ctx.driver.pump_until(Duration::from_secs(3), "back to Library", || {
        win.is_library_view() && lv.mini_revealer_revealed()
    });
    lv.mini_stop_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "mini-player stopped and hidden", || {
        !lv.mini_revealer_revealed()
            && win
                .embedded_player()
                .borrow()
                .as_ref()
                .is_none_or(|p| p.get_path().is_none())
    });
}

fn test_inspector_queue_mock_intiface_and_panic_stop(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let lv = win.library_view();
    let pv = win.player_view();
    let insp = win.inspector();

    // Wait for mock Intiface WS handshake & Lovense Edge 2 device discovery
    ctx.driver.pump_until(
        Duration::from_secs(6),
        "mock Intiface connected with Edge 2",
        || {
            let st = win.intiface().get_state();
            st.connected && !st.devices.is_empty()
        },
    );

    // Ensure we are in media_dir and start alpha_clip
    if win.library().get_state().current_dir != ctx.sandbox.media_dir {
        lv.path_entry().set_text(&ctx.sandbox.media_dir.to_string_lossy());
        lv.path_entry().emit_activate();
        ctx.driver.pump_until(Duration::from_secs(4), "at media_dir", || {
            win.library().get_state().current_dir == ctx.sandbox.media_dir
                && widget_contains_text(lv.content_box(), "alpha_clip")
        });
    }

    let alpha_card = find_library_card(ctx, "alpha_clip");
    ctx.driver.click_widget(&alpha_card, 1);
    ctx.driver.pump_until(Duration::from_secs(6), "alpha_clip playing", || {
        win.is_player_view()
            && win
                .embedded_player()
                .borrow()
                .as_ref()
                .is_some_and(|p| !p.is_paused() && p.get_time_pos().unwrap_or(0.0) > 0.1)
    });

    // Seek to 0.5s so alpha_clip.funscript drives active vibration
    ctx.driver.send_key("Left");
    ctx.driver.pump_ms(120);

    // Open Inspector Queue tab via 'q'
    ctx.driver.send_key("q");
    ctx.driver.pump_until(Duration::from_secs(3), "Queue inspector opened", || {
        pv.is_inspector_open() && insp.active_tab() == RightDrawerTab::Queue
    });
    assert!(win.playlist_len() >= 1);

    // Switch to Picture tab, adjust brightness + deband, then Reset Picture
    insp.tab_picture_btn().set_active(true);
    ctx.driver.pump_until(Duration::from_secs(2), "Picture tab active", || {
        insp.active_tab() == RightDrawerTab::Picture
    });
    insp.brightness_scale().set_value(15.0);
    ctx.driver.pump_until(Duration::from_secs(2), "brightness updated", || {
        (win.config().read().video_brightness - 15.0).abs() < 0.5
    });
    let reset_btn = find_button_with_label(insp.widget(), "Reset").expect("Reset Picture button");
    reset_btn.emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "brightness reset to 0", || {
        win.config().read().video_brightness.abs() < 0.1
    });

    // Switch to Haptics tab -> verify Lovense Edge 2 row and live Intiface packets
    insp.tab_haptics_btn().set_active(true);
    ctx.driver.pump_until(Duration::from_secs(3), "Haptics tab shows Lovense Edge 2", || {
        insp.active_tab() == RightDrawerTab::Haptics
            && widget_contains_text(insp.widget(), "Lovense Edge 2")
            && !pv.intiface_dot_text().contains("Offline")
    });

    ctx.driver.pump_until(
        Duration::from_secs(6),
        "mock Intiface received nonzero ScalarCmd during playback",
        || ctx.mock_ws.snapshot().1 > 0,
    );

    // Trigger Panic Stop via 'x' -> verify panic_chip visible + zero_scalar_cmds sent
    let zeros_before = ctx.mock_ws.snapshot().2;
    ctx.driver.send_key("x");
    ctx.driver.pump_until(
        Duration::from_secs(4),
        "Panic Stop activated and sent stop command",
        || {
            win.sync_worker().is_panic()
                && pv.panic_chip_visible()
                && ctx.mock_ws.snapshot().2 > zeros_before
        },
    );

    // Resume from panic chip click
    pv.panic_chip_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(3), "Panic Stop cleared", || {
        !win.sync_worker().is_panic() && !pv.panic_chip_visible()
    });

    // Hold 'z' to mute haptics while video/audio continues, then release to resume
    if let Some(ref mut p) = *win.embedded_player().borrow_mut() {
        let _ = p.seek(0.5);
    }
    ctx.driver.pump_until(
        Duration::from_secs(4),
        "nonzero ScalarCmd resumed after Panic Stop",
        || win.sync_worker().get_metrics().edge_m1_power > 0.0,
    );
    let zeros_before_mute = ctx.mock_ws.snapshot().2;
    let pos_before_mute = win
        .embedded_player()
        .borrow()
        .as_ref()
        .and_then(|p| p.get_time_pos())
        .unwrap_or(0.0);
    ctx.driver.key_down("z");
    ctx.driver.pump_until(
        Duration::from_secs(3),
        "Haptic Mute active while holding Z",
        || {
            win.sync_worker().is_haptic_muted()
                && pv.haptic_mute_chip_visible()
                && ctx.mock_ws.snapshot().2 > zeros_before_mute
        },
    );
    let nonzero_while_muted = ctx.mock_ws.snapshot().1;
    ctx.driver.pump_ms(220);
    assert_eq!(
        ctx.mock_ws.snapshot().1,
        nonzero_while_muted,
        "No nonzero haptic commands should be sent while holding Z"
    );
    let pos_during_mute = win
        .embedded_player()
        .borrow()
        .as_ref()
        .and_then(|p| p.get_time_pos())
        .unwrap_or(0.0);
    assert!(
        pos_during_mute > pos_before_mute + 0.05,
        "Video/audio playback must continue while haptics are muted ({pos_before_mute} -> {pos_during_mute})"
    );
    ctx.driver.key_up("z");
    ctx.driver.pump_until(
        Duration::from_secs(3),
        "Haptics resumed after releasing Z",
        || !win.sync_worker().is_haptic_muted() && !pv.haptic_mute_chip_visible(),
    );

    // Toggle Orgasm Mode ON from Player OSD -> verify max 1.0 speeds + chip + Inspector sync
    pv.orgasm_btn().set_active(true);
    ctx.driver.pump_until(
        Duration::from_secs(4),
        "Orgasm Mode active and sending 1.0 max haptic commands",
        || {
            let rec = ctx.mock_ws.recorded.lock();
            win.sync_worker().is_orgasm_mode()
                && pv.orgasm_chip_visible()
                && insp.orgasm_btn().is_active()
                && rec.last_scalar_speeds.len() >= 2
                && rec.last_scalar_speeds.iter().all(|&s| (s - 1.0).abs() < 0.01)
        },
    );

    // Toggle Orgasm Mode OFF from Haptics Inspector -> verify cleared everywhere
    let stop_cmds_before = ctx.mock_ws.snapshot().3;
    insp.orgasm_btn().set_active(false);
    ctx.driver.pump_until(
        Duration::from_secs(3),
        "Orgasm Mode cleared from Inspector toggle",
        || {
            !win.sync_worker().is_orgasm_mode()
                && !pv.orgasm_btn().is_active()
                && !pv.orgasm_chip_visible()
                && ctx.mock_ws.snapshot().3 > stop_cmds_before
        },
    );

    // Next / Previous Track in playlist queue via keyboard ('n' / 'p')
    if win.playlist_len() > 1 {
        ctx.driver.send_key("n");
        ctx.driver.pump_until(Duration::from_secs(5), "Next track loaded", || {
            !pv.title_text().contains("alpha_clip")
        });
        ctx.driver.send_key("p");
        ctx.driver.pump_until(Duration::from_secs(5), "Prev track restored alpha_clip", || {
            pv.title_text().contains("alpha_clip")
        });
    }

    // Close inspector via Escape
    ctx.driver.send_key("Escape");
    ctx.driver.pump_until(Duration::from_secs(2), "inspector closed via Escape", || {
        !pv.is_inspector_open()
    });
}

fn test_dialogs_and_overlays(ctx: &GuiCtx) {
    let win = &ctx.driver.win;

    // 1) Command Palette (Ctrl+K) -> search "Preferences" -> activate to open Preferences
    ctx.driver.send_key("ctrl+k");
    ctx.driver.pump_until(Duration::from_secs(3), "Command Palette opened", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.title() == "Command Palette")
    });
    let palette = ctx.driver.visible_dialog().unwrap();
    let search_entry = collect_widgets::<gtk4::SearchEntry>(&palette)
        .into_iter()
        .next()
        .expect("SearchEntry in Command Palette");
    search_entry.set_text("Open Preferences");
    ctx.driver.pump_until(Duration::from_secs(2), "filtered Preferences row", || {
        find_widget_with_text::<adw::ActionRow>(&palette, "Open Preferences").is_some()
    });
    let pref_row = find_widget_with_text::<adw::ActionRow>(&palette, "Open Preferences").unwrap();
    libadwaita::prelude::ActionRowExt::activate(&pref_row);

    // 2) Preferences Dialog -> switch Theme Preset to OLED Black & persist to sandbox config
    ctx.driver.pump_until(Duration::from_secs(3), "Preferences dialog opened", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.is::<adw::PreferencesDialog>())
    });
    let prefs_dlg = ctx.driver.visible_dialog().unwrap();
    let theme_row = find_widget_with_text::<adw::ComboRow>(&prefs_dlg, "Color Theme")
        .expect("Color Theme ComboRow");
    theme_row.set_selected(1); // OledBlack
    let scale_row = find_widget_with_text::<adw::SpinRow>(&prefs_dlg, "UI Density Scale")
        .expect("UI Density Scale SpinRow");
    scale_row.set_value(1.15);
    ctx.driver.pump_until(Duration::from_secs(3), "ThemePreset & UI scale persisted to sandbox config", || {
        win.config().read().theme_preset == ThemePreset::OledBlack
            && (win.config().read().ui_scale - 1.15).abs() < 0.02
    });
    win.flush_config_saver();
    assert!(
        ctx.sandbox.config_path.exists(),
        "Config file must be saved inside sandbox"
    );
    let saved_json = std::fs::read_to_string(&ctx.sandbox.config_path).expect("read sandbox config");
    assert!(saved_json.contains("OledBlack"));

    prefs_dlg.close();
    ctx.driver.pump_until(Duration::from_secs(2), "Preferences dialog closed", || {
        ctx.driver.visible_dialog().is_none()
    });

    // 3) Keyboard Shortcuts Window (Ctrl+Shift+slash)
    ctx.driver.send_key("ctrl+shift+slash");
    ctx.driver.pump_until(Duration::from_secs(3), "ShortcutsWindow presented", || {
        gtk4::Window::list_toplevels()
            .into_iter()
            .any(|w| w.is::<gtk4::ShortcutsWindow>() && w.is_visible())
    });
    for w in gtk4::Window::list_toplevels() {
        if w.is::<gtk4::ShortcutsWindow>() {
            if let Ok(win_tl) = w.downcast::<gtk4::Window>() {
                win_tl.close();
            }
        }
    }
    ctx.driver.pump_ms(100);

    // 4) Diagnostics Console (F12)
    ctx.driver.focus_main_window();
    ctx.driver.send_key("F12");
    ctx.driver.pump_until(Duration::from_secs(3), "Diagnostics Console opened", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.title().contains("Diagnostics"))
    });
    ctx.driver.visible_dialog().unwrap().close();
    ctx.driver.pump_until(Duration::from_secs(2), "Diagnostics Console closed", || {
        ctx.driver.visible_dialog().is_none()
    });

    // 5) AI Funscript Generator Dialog (for active alpha_clip)
    ctx.driver.send_key("ctrl+k");
    ctx.driver.pump_until(Duration::from_secs(3), "Command Palette opened for AI", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.title() == "Command Palette")
    });
    let palette2 = ctx.driver.visible_dialog().unwrap();
    let ai_row = find_widget_with_text::<adw::ActionRow>(&palette2, "Generate AI Funscript")
        .expect("Generate AI Funscript row");
    libadwaita::prelude::ActionRowExt::activate(&ai_row);
    ctx.driver.pump_until(Duration::from_secs(3), "AI Funscript Dialog opened", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| widget_contains_text(&d, "alpha_clip"))
    });
    ctx.driver.visible_dialog().unwrap().close();
    ctx.driver.pump_until(Duration::from_secs(2), "AI Dialog closed", || {
        ctx.driver.visible_dialog().is_none()
    });
}

fn test_visual_library_layout(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let lv = win.library_view();

    // Ensure Library view with active Mini-Player pill revealed
    if win.is_player_view() {
        ctx.driver.focus_main_window();
        ctx.driver.send_key("Escape");
        ctx.driver.pump_until(Duration::from_secs(3), "returned to Library for visual audit", || {
            win.is_library_view() && lv.mini_revealer_revealed()
        });
    }

    // Favorite the long-title visual item so both SYNC and Favorite badges render on its card
    {
        let mut cfg = win.config().write();
        cfg.view_mode = ViewMode::Grid;
        cfg.favorites.insert(ctx.sandbox.visual_long_video.clone());
    }
    lv.path_entry()
        .set_text(&ctx.sandbox.visual_dir.to_string_lossy());
    lv.path_entry().emit_activate();

    ctx.driver.pump_until(
        Duration::from_secs(6),
        "visual showcase folder populated with all 4 items",
        || {
            win.library().get_state().current_dir == ctx.sandbox.visual_dir
                && !win.library().get_state().is_scanning
                && widget_contains_text(lv.content_box(), "portrait_vertical_sample")
                && widget_contains_text(lv.content_box(), "wide_landscape_sample")
                && widget_contains_text(lv.content_box(), "ambient_audio_sample")
                && find_widgets_by_css_class::<gtk4::Box>(lv.content_box(), "library-card").len() == 4
        },
    );
    // Give background poster generator time to paint video frames onto GtkPicture
    ctx.driver.pump_ms(350);

    let win_r = window_rect(win.window());
    assert!(
        win_r.w >= 900.0 && win_r.h >= 600.0,
        "Main window unexpectedly small: {win_r:?}"
    );

    // 1) Inspect Library Header Bar: expected buttons present, aligned, uniform size, zero overlap
    let header_bar = collect_widgets::<adw::HeaderBar>(lv.widget())
        .into_iter()
        .find(|hb| lv.back_btn().is_ancestor(hb))
        .expect("Library content HeaderBar");
    let hdr_r = measure_in(&header_bar, win.window(), "library_header_bar").expect("header bounds");
    assert_within_bounds(&hdr_r, &win_r, 1.5, "library_header_bar");

    let left_nav_rects = assert_buttons_by_tooltips(
        &header_bar,
        win.window(),
        &["Back", "Forward", "Parent Folder"],
        24.0,
        "library_header_left_nav",
    );
    assert_horizontal_row_aligned(&left_nav_rects, 2.0, 0.0, true, "library_header_left_nav");
    assert_similar_sizes(&left_nav_rects, 2.0, 2.0, None, "library_header_left_nav");

    let right_tool_rects = assert_buttons_by_tooltips(
        &header_bar,
        win.window(),
        &[
            "Search Library",
            "Filter",
            "Sort:",
            "Toggle Grid / List View",
            "Open Media File",
            "Preferences",
        ],
        24.0,
        "library_header_right_tools",
    );
    assert_horizontal_row_aligned(&right_tool_rects, 2.0, 0.0, true, "library_header_right_tools");
    assert_similar_sizes(&right_tool_rects, 4.0, 4.0, None, "library_header_right_tools");

    let edit_path_r = measure_in(lv.edit_path_btn(), win.window(), "edit_path_btn")
        .expect("edit_path_btn bounds");
    let mut all_header_buttons = Vec::new();
    all_header_buttons.extend(left_nav_rects);
    all_header_buttons.push(edit_path_r);
    all_header_buttons.extend(right_tool_rects);
    assert_horizontal_row_aligned(&all_header_buttons, 2.5, 0.0, true, "library_header_all_buttons");

    // 2) Inspect Sidebar list rows: no overlap & contained inside sidebar pane
    let sb_list_r = measure_in(lv.sidebar_list(), win.window(), "sidebar_list")
        .expect("sidebar_list bounds");
    assert_within_bounds(&sb_list_r, &win_r, 1.5, "sidebar_list");
    let sb_row_rects: Vec<WidgetRect> = collect_widgets::<gtk4::ListBoxRow>(lv.sidebar_list())
        .into_iter()
        .enumerate()
        .filter_map(|(i, r)| measure_in(&r, win.window(), format!("sidebar_row[{i}]")))
        .collect();
    assert!(!sb_row_rects.is_empty(), "Expected visible sidebar rows");
    assert_no_pairwise_overlap(&sb_row_rects, 0.5, "sidebar_rows");
    for sr in &sb_row_rects {
        assert_within_bounds(sr, &sb_list_r, 2.0, "sidebar_rows");
    }

    // 3) Inspect Subheader actions (Pin + Refresh) aligned with each other without overlapping sidebar
    let subheader_btns = assert_buttons_by_tooltips(
        lv.widget(),
        win.window(),
        &["Pin current folder", "Refresh folder"],
        22.0,
        "library_subheader_buttons",
    );
    assert_horizontal_row_aligned(&subheader_btns, 2.0, 0.0, true, "library_subheader_buttons");
    assert_similar_sizes(&subheader_btns, 2.0, 2.0, None, "library_subheader_buttons");

    // 4) Inspect Grid View: card uniformity + uniform 16:9 thumbnails across portrait/landscape/audio/long title
    assert_grid_cards_and_thumbnails(lv.content_box(), win.window(), 4, "library_grid_visual");

    // 5) Inspect Mini-Player Pill while revealed: centered, inside content pane, aligned transport row
    assert!(lv.mini_revealer_revealed(), "Expected mini-player pill visible");
    let mini_pill = find_widgets_by_css_class::<gtk4::Box>(lv.widget(), "mini-player-pill")
        .into_iter()
        .next()
        .expect("mini-player-pill widget");
    let mini_pill_r = measure_in(&mini_pill, win.window(), "mini_player_pill")
        .expect("mini_player_pill bounds");
    assert_within_bounds(&mini_pill_r, &win_r, 1.5, "mini_player_pill");
    let content_r = measure_in(lv.content_box(), win.window(), "content_box")
        .expect("content_box bounds");
    assert!(
        (mini_pill_r.center_x() - content_r.center_x()).abs() <= 16.0,
        "Mini-player pill should be centered in content pane (pill {:.1}, content {:.1})",
        mini_pill_r.center_x(),
        content_r.center_x()
    );
    assert!(
        mini_pill_r.x >= sb_list_r.right() - 1.0 && mini_pill_r.y >= hdr_r.bottom(),
        "Mini-player pill ({mini_pill_r:?}) overlaps sidebar ({sb_list_r:?}) or header ({hdr_r:?})"
    );
    let mini_bar = find_widgets_by_css_class::<gtk4::Box>(&mini_pill, "mini-player-pill-body")
        .into_iter()
        .next()
        .expect("mini-player-pill-body");
    let mini_thumb = find_widgets_by_css_class::<gtk4::Overlay>(&mini_bar, "thumb-frame")
        .into_iter()
        .next()
        .expect("mini_player thumb-frame");
    let mini_row_rects = vec![
        measure_in(&mini_thumb, win.window(), "mini_thumb").expect("mini_thumb bounds"),
        measure_in(lv.mini_play_btn(), win.window(), "mini_play").expect("mini_play bounds"),
        measure_in(lv.mini_stop_btn(), win.window(), "mini_stop").expect("mini_stop bounds"),
        measure_in(lv.mini_open_btn(), win.window(), "mini_open").expect("mini_open bounds"),
    ];
    for r in &mini_row_rects {
        assert_within_bounds(r, &mini_pill_r, 1.5, "mini_player_controls");
    }
    assert_horizontal_row_aligned(&mini_row_rects, 3.0, 2.0, true, "mini_player_controls");

    // 6) Inspect List View: compact 72x40 thumbnails & cleanly stacked uniform rows
    lv.view_mode_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "switched to List View", || {
        win.config().read().view_mode == ViewMode::List
            && collect_widgets::<adw::ActionRow>(lv.content_box()).len() == 4
    });
    ctx.driver.pump_ms(120);
    assert_list_rows_and_thumbnails(lv.content_box(), win.window(), 4, "library_list_visual");

    // 7) Live GSK rendered pixel check for Library UI
    assert_rendered_visually_active(win.window(), lv.widget(), 40, 20, "library_render_pixels");

    // Restore Grid view before Player visual test
    lv.view_mode_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "restored Grid View", || {
        win.config().read().view_mode == ViewMode::Grid
    });
}

fn test_visual_player_layout(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let lv = win.library_view();
    let pv = win.player_view();
    let insp = win.inspector();

    // Reopen Cinema Player on alpha_clip from the Mini-Player button (or launch from media_dir)
    if lv.mini_revealer_revealed() {
        lv.mini_open_btn().emit_clicked();
        ctx.driver.pump_until(Duration::from_secs(3), "reopened Player for visual audit", || {
            win.is_player_view()
        });
    }

    // Wake OSDs cleanly
    ctx.driver.move_over_widget(pv.play_btn(), 0.5, 0.5);
    ctx.driver.pump_until(Duration::from_secs(3), "player OSD bars revealed", || {
        pv.top_osd_revealed() && pv.bottom_osd_revealed()
    });
    ctx.driver.pump_ms(150);

    let inspect_player_osds = |phase: &str| {
        let win_r = window_rect(win.window());
        let gl_r = measure_in(pv.gl_area(), win.window(), "gl_area").expect("gl_area bounds");
        assert!(
            gl_r.w >= win_r.w - 4.0 && gl_r.h >= win_r.h - 4.0,
            "[{phase}] GtkGLArea ({gl_r:?}) should fill window ({win_r:?})"
        );

        // Top OSD Bar
        let top_bar = find_widgets_by_css_class::<gtk4::Box>(pv.widget(), "osd-top-bar")
            .into_iter()
            .next()
            .expect("osd-top-bar");
        let top_bar_r = measure_in(&top_bar, win.window(), "osd_top_bar").expect("top bar bounds");
        assert_within_bounds(&top_bar_r, &win_r, 1.5, phase);

        let top_back = assert_buttons_by_tooltips(
            &top_bar,
            win.window(),
            &["Back to Library"],
            26.0,
            &format!("{phase}_top_back"),
        );
        let top_right_btns = assert_buttons_by_tooltips(
            &top_bar,
            win.window(),
            &[
                "Haptics Inspector",
                "Picture & Shaders",
                "Playlist Queue",
                "AI Funscript Generator",
                "Command Palette",
                "Preferences",
            ],
            26.0,
            &format!("{phase}_top_right_btns"),
        );
        assert_horizontal_row_aligned(
            &top_right_btns,
            2.0,
            2.0,
            true,
            &format!("{phase}_top_right_btns"),
        );
        assert_similar_sizes(
            &top_right_btns,
            2.0,
            2.0,
            None,
            &format!("{phase}_top_right_btns"),
        );

        let mut all_top_btns = top_back;
        all_top_btns.extend(top_right_btns);
        assert_horizontal_row_aligned(&all_top_btns, 2.0, 2.0, true, &format!("{phase}_top_all"));

        // Bottom OSD Capsule + Timeline + Transport row
        let capsule = find_widgets_by_css_class::<gtk4::Box>(pv.widget(), "osd-capsule")
            .into_iter()
            .next()
            .expect("osd-capsule");
        let cap_r = measure_in(&capsule, win.window(), "osd_capsule").expect("capsule bounds");
        assert_within_bounds(&cap_r, &win_r, 1.5, phase);

        assert!(
            top_bar_r.bottom() + 20.0 <= cap_r.y,
            "[{phase}] Top OSD bar ({top_bar_r:?}) collides with Bottom OSD capsule ({cap_r:?})"
        );

        let tl_r = measure_in(pv.timeline().widget(), win.window(), "timeline")
            .expect("timeline bounds");
        assert_within_bounds(&tl_r, &cap_r, 2.0, phase);

        let transport_btns = assert_buttons_by_tooltips(
            &capsule,
            win.window(),
            &[
                "Previous Track",
                "Play / Pause",
                "Next Track",
                "Mute",
                "Playback Speed",
                "Playback, Audio, Subtitles & Tools",
                "Toggle Fullscreen",
                "Toggle Haptics / Picture / Queue Inspector",
            ],
            26.0,
            &format!("{phase}_bottom_btns"),
        );
        let vol_r = measure_in(pv.volume_scale(), win.window(), "volume_scale")
            .expect("volume_scale bounds");
        assert_within_bounds(&vol_r, &cap_r, 2.0, phase);

        // Timeline must sit cleanly above the transport row without overlap
        for br in &transport_btns {
            assert!(
                tl_r.bottom() <= br.y + 1.0,
                "[{phase}] Timeline ({tl_r:?}) overlaps transport button ({br:?})"
            );
        }
        assert!(
            tl_r.bottom() <= vol_r.y + 1.0,
            "[{phase}] Timeline overlaps volume slider"
        );

        // Secondary icon buttons on bottom bar should share uniform size & vertical alignment
        let icon_btns = assert_buttons_by_tooltips(
            &capsule,
            win.window(),
            &[
                "Previous Track",
                "Next Track",
                "Mute",
                "Playback, Audio, Subtitles & Tools",
                "Toggle Fullscreen",
                "Toggle Haptics / Picture / Queue Inspector",
            ],
            26.0,
            &format!("{phase}_bottom_icon_btns"),
        );
        assert_similar_sizes(&icon_btns, 3.0, 3.0, None, &format!("{phase}_bottom_icon_btns"));
        assert_horizontal_row_aligned(
            &icon_btns,
            2.5,
            2.0,
            true,
            &format!("{phase}_bottom_icon_btns"),
        );

        let mut bottom_row = vec![
            transport_btns[0].clone(),
            transport_btns[1].clone(),
            transport_btns[2].clone(),
            transport_btns[3].clone(),
            vol_r,
            transport_btns[4].clone(),
            transport_btns[5].clone(),
            transport_btns[6].clone(),
            transport_btns[7].clone(),
        ];
        bottom_row.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_horizontal_row_aligned(
            &bottom_row,
            5.0,
            1.0,
            true,
            &format!("{phase}_bottom_full_row"),
        );
        (top_bar_r, cap_r)
    };

    // 1) Normal windowed player OSD audit
    let (top_r, cap_r) = inspect_player_osds("player_windowed");

    // 2) Panic chip positioning audit: must sit cleanly between Top OSD and Bottom OSD
    ctx.driver.focus_main_window();
    ctx.driver.send_key("x");
    ctx.driver.pump_until(Duration::from_secs(3), "panic chip visible for visual audit", || {
        pv.panic_chip_visible()
    });
    let panic_r = measure_in(pv.panic_chip_btn(), win.window(), "panic_chip")
        .expect("panic_chip bounds");
    assert_within_bounds(&panic_r, &window_rect(win.window()), 1.5, "panic_chip");
    assert_no_pairwise_overlap(&[top_r, panic_r, cap_r], 0.5, "panic_vs_osds");
    pv.panic_chip_btn().emit_clicked();
    ctx.driver.pump_until(Duration::from_secs(2), "panic cleared", || {
        !pv.panic_chip_visible()
    });

    // 3) Inspector drawer alignment audit (tabs + close button + settled slide-in bounds)
    pv.open_inspector_tab(RightDrawerTab::Haptics);
    let win_r_now = window_rect(win.window());
    ctx.driver.pump_until(
        Duration::from_secs(2),
        "inspector slide-in settled inside window",
        || {
            pv.is_inspector_open()
                && measure_in(insp.widget(), win.window(), "insp")
                    .is_some_and(|r| r.w > 300.0 && r.right() <= win_r_now.right() + 1.5)
        },
    );
    let insp_r = measure_in(insp.widget(), win.window(), "inspector_drawer")
        .expect("inspector bounds");
    assert_within_bounds(&insp_r, &window_rect(win.window()), 1.5, "inspector_drawer");
    let insp_close = find_button_by_tooltip(insp.widget(), "Close Inspector")
        .expect("Close Inspector button");
    let insp_tabs = vec![
        measure_in(insp.tab_haptics_btn(), win.window(), "tab_haptics").expect("haptics tab"),
        measure_in(insp.tab_picture_btn(), win.window(), "tab_picture").expect("picture tab"),
        measure_in(insp.tab_queue_btn(), win.window(), "tab_queue").expect("queue tab"),
    ];
    let insp_close_r =
        measure_in(&insp_close, win.window(), "close_inspector").expect("close inspector");
    for r in &insp_tabs {
        assert_within_bounds(r, &insp_r, 1.5, "inspector_header_tabs");
    }
    assert_within_bounds(&insp_close_r, &insp_r, 1.5, "inspector_header_close");
    // Adwaita `.linked` tabs overlap by 1px shared border; close button stays cleanly separated.
    assert_horizontal_row_aligned_with_tol(&insp_tabs, 2.0, -1.0, 1.5, true, "inspector_tabs");
    assert_horizontal_row_aligned(
        &[insp_tabs[2].clone(), insp_close_r],
        2.5,
        2.0,
        true,
        "inspector_tab_to_close",
    );
    pv.close_inspector();
    ctx.driver.pump_until(Duration::from_secs(2), "inspector closed", || {
        !pv.is_inspector_open()
    });

    // 4) Fullscreen layout audit: expands cleanly & keeps OSD aligned without overlap
    let windowed_w = win.window().width();
    let windowed_h = win.window().height();
    ctx.driver.send_key("f");
    ctx.driver.pump_until(Duration::from_secs(3), "entered fullscreen for visual audit", || {
        win.window().is_fullscreen()
            && win.window().width() >= windowed_w
            && win.window().height() >= windowed_h
    });
    ctx.driver.move_over_widget(pv.play_btn(), 0.5, 0.5);
    ctx.driver.pump_ms(180);
    inspect_player_osds("player_fullscreen");

    ctx.driver.send_key("Escape");
    ctx.driver.pump_until(Duration::from_secs(3), "exited fullscreen", || {
        !win.window().is_fullscreen()
    });

    // 5) Live GSK pixel audit while active (non-blank composited player UI + time/stage updates)
    if win
        .embedded_player()
        .borrow()
        .as_ref()
        .is_some_and(|p| p.is_paused())
    {
        ctx.driver.send_key("space");
        ctx.driver.pump_ms(120);
    }
    ctx.driver.move_over_widget(pv.play_btn(), 0.5, 0.5);
    let t0 = pv.time_text();
    let frame_a = assert_rendered_visually_active(win.window(), pv.widget(), 30, 12, "player_render_pixels_a");
    assert!(frame_a.nonzero_pixels > 200, "Expected substantial non-black pixels in player frame");
    ctx.driver.pump_until(Duration::from_secs(3), "player visual timestamp advanced", || {
        pv.time_text() != t0
    });
    let frame_b = assert_rendered_visually_active(win.window(), pv.widget(), 30, 12, "player_render_pixels_b");
    let delta = fraction_pixels_changed(&frame_a, &frame_b, 6);
    assert!(
        delta > 0.0001,
        "Expected live player video/OSD pixels to update between frames (delta={delta:.6})"
    );
}

fn test_visual_dialogs_layout(ctx: &GuiCtx) {
    let win = &ctx.driver.win;
    let win_r = window_rect(win.window());

    // 1) Command Palette bounds + vertical non-overlap check
    ctx.driver.focus_main_window();
    ctx.driver.send_key("ctrl+k");
    ctx.driver.pump_until(Duration::from_secs(3), "Command Palette visible for visual audit", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.title() == "Command Palette")
    });
    ctx.driver.pump_ms(100);
    let palette = ctx.driver.visible_dialog().unwrap();
    let pal_r = measure_in(&palette, win.window(), "command_palette").expect("palette bounds");
    assert_within_bounds(&pal_r, &win_r, 4.0, "command_palette");

    let search = collect_widgets::<gtk4::SearchEntry>(&palette)
        .into_iter()
        .next()
        .expect("palette search entry");
    let search_r = measure_in(&search, win.window(), "palette_search").expect("search bounds");
    let pal_rows: Vec<WidgetRect> = collect_widgets::<adw::ActionRow>(&palette)
        .into_iter()
        .take(5)
        .enumerate()
        .filter_map(|(i, r)| measure_in(&r, win.window(), format!("palette_row[{i}]")))
        .collect();
    assert!(!pal_rows.is_empty(), "Expected visible rows in Command Palette");
    assert_no_pairwise_overlap(&pal_rows, 0.5, "palette_rows");
    for rr in &pal_rows {
        assert_within_bounds(rr, &pal_r, 2.0, "palette_rows");
        assert!(
            search_r.bottom() <= rr.y + 1.0,
            "Palette search entry ({search_r:?}) overlaps row ({rr:?})"
        );
    }
    palette.close();
    ctx.driver.pump_until(Duration::from_secs(2), "Command Palette closed", || {
        ctx.driver.visible_dialog().is_none()
    });

    // 2) Preferences Dialog bounds + rows non-overlapping & unclipped
    ctx.driver.focus_main_window();
    ctx.driver.send_key("ctrl+comma");
    ctx.driver.pump_until(Duration::from_secs(3), "Preferences visible for visual audit", || {
        ctx.driver
            .visible_dialog()
            .is_some_and(|d| d.is::<adw::PreferencesDialog>())
    });
    ctx.driver.pump_ms(120);
    let prefs = ctx.driver.visible_dialog().unwrap();
    let prefs_r = measure_in(&prefs, win.window(), "preferences_dialog").expect("prefs bounds");
    assert_within_bounds(&prefs_r, &win_r, 4.0, "preferences_dialog");

    let theme_row = find_widget_with_text::<adw::ComboRow>(&prefs, "Color Theme")
        .expect("Color Theme ComboRow");
    let scale_row = find_widget_with_text::<adw::SpinRow>(&prefs, "UI Density Scale")
        .expect("UI Density Scale SpinRow");
    let theme_r = measure_in(&theme_row, win.window(), "Color Theme").expect("theme_row bounds");
    let scale_r = measure_in(&scale_row, win.window(), "UI Density Scale").expect("scale_row bounds");
    assert_within_bounds(&theme_r, &prefs_r, 2.0, "preferences_rows");
    assert_within_bounds(&scale_r, &prefs_r, 2.0, "preferences_rows");
    assert_no_pairwise_overlap(&[theme_r, scale_r], 0.5, "preferences_rows");

    prefs.close();
    ctx.driver.pump_until(Duration::from_secs(2), "Preferences closed", || {
        ctx.driver.visible_dialog().is_none()
    });
}
