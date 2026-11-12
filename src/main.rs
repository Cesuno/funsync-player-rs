mod ai_generator;
mod config;
mod embedded_player;
mod errors;
mod funscript;
mod intiface;
mod library;
mod mpv_controller;
mod sync_worker;
mod thumbnails;
mod ui;
mod vibration_mapper;

use config::AppConfig;
use eframe::egui;
use intiface::IntifaceClient;
use library::LibraryManager;
use mpv_controller::MpvController;
use parking_lot::RwLock;
use std::sync::Arc;
use sync_worker::SyncWorker;
use thumbnails::ThumbnailManager;
use ui::app::FunsyncApp;

fn main() -> eframe::Result {
    // 1. Initialize Tokio runtime on background thread
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio runtime");

    // 2. Load persistent config
    let config = Arc::new(RwLock::new(AppConfig::load()));

    // 3. Connect to Intiface Central via WebSocket and bind persistent device config
    let (intiface, _intiface_task) = {
        let _guard = rt.enter();
        let url = config.read().intiface_url.clone();
        IntifaceClient::new(url)
    };
    intiface.set_config(config.clone());

    // 4. Initialize Library Manager with initial directory and hidden file setting
    let initial_dir = config.read().get_initial_dir();
    let show_hidden = config.read().show_hidden_files;
    let central_scripts = config.read().ai_scripts_dir.clone();
    let library = LibraryManager::new(initial_dir, show_hidden, Some(central_scripts));

    // 5. Initialize MPV Controller
    let mpv = MpvController::new();

    // 6. Initialize Thumbnail Manager
    let thumbnails = ThumbnailManager::new();

    // 7. Launch Synchronization Worker
    let worker = SyncWorker::new(config.clone(), mpv.clone(), intiface.clone());

    // Ensure NixOS OpenGL/CUDA driver directory is in LD_LIBRARY_PATH if present
    if let Ok(current_ld) = std::env::var("LD_LIBRARY_PATH") {
        if !current_ld.contains("/run/opengl-driver/lib") && std::path::Path::new("/run/opengl-driver/lib").exists() {
            std::env::set_var("LD_LIBRARY_PATH", format!("{}:/run/opengl-driver/lib", current_ld));
        }
    }

    // 8. Launch Native Desktop GUI
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FunSync Player - Lovense Edge 2 & Gush 2")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([800.0, 500.0])
            .with_decorations(true)
            .with_resizable(true)
            .with_maximize_button(true)
            .with_minimize_button(true)
            .with_close_button(true),
        ..Default::default()
    };

    eframe::run_native(
        "FunSync Player",
        native_options,
        Box::new(|cc| {
            thumbnails.set_egui_ctx(cc.egui_ctx.clone());
            library.set_egui_ctx(cc.egui_ctx.clone());
            Ok(Box::new(FunsyncApp::new(
                cc,
                config,
                library,
                mpv,
                intiface,
                worker,
                thumbnails,
            )))
        }),
    )
}
