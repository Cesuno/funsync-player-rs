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
use std::path::{Path, PathBuf};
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

    // 4. Resolve optional CLI file/folder argument, then initialize Library Manager
    let cli_arg = std::env::args_os().nth(1).map(PathBuf::from);
    let (initial_dir, initial_media) = if let Some(arg_path) = cli_arg.filter(|p| p.exists()) {
        if arg_path.is_dir() {
            (arg_path, None)
        } else if library::is_media_file(&arg_path) {
            let parent = arg_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| config.read().get_initial_dir());
            (parent, Some(arg_path))
        } else {
            (config.read().get_initial_dir(), None)
        }
    } else {
        (config.read().get_initial_dir(), None)
    };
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
                initial_media,
            )))
        }),
    )
}
