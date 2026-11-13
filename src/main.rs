mod ai_generator;
mod app_controller;
mod config;
mod embedded_player;
mod errors;
mod funscript;
mod intiface;
mod keybindings;
mod library;
mod mpv_controller;
mod sync_worker;
mod thumbnails;
mod ui;
mod vibration_mapper;

use crate::config::AppConfig;
use crate::intiface::IntifaceClient;
use crate::library::LibraryManager;
use crate::mpv_controller::MpvController;
use crate::sync_worker::SyncWorker;
use crate::thumbnails::ThumbnailManager;
use crate::ui::debug_console::{log, LogLevel, LogSubsystem};
use gtk4::gio;
use gtk4::prelude::*;
use libadwaita as adw;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

fn main() {
    #[cfg(target_os = "linux")]
    {
        // On NixOS Wayland with proprietary NVIDIA drivers, `libEGL_nvidia.so` only searches
        // `/etc/egl/egl_external_platform.d:/usr/share/egl/egl_external_platform.d` by default,
        // while NixOS places the Wayland/GBM external platform JSONs under `/run/opengl-driver`.
        // Without this, libglvnd falls back to Mesa llvmpipe (`MESA-EGL: warning: pci id ... driver (null)`),
        // which breaks hardware OpenGL video rendering in `GtkGLArea`.
        let egl_ext_dir = "/run/opengl-driver/share/egl/egl_external_platform.d";
        if std::path::Path::new(egl_ext_dir).exists() {
            match std::env::var("__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS") {
                Ok(existing) if existing.split(':').any(|p| p == egl_ext_dir) => {}
                Ok(existing) if !existing.is_empty() => {
                    std::env::set_var(
                        "__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS",
                        format!("{egl_ext_dir}:{existing}"),
                    );
                }
                _ => {
                    std::env::set_var("__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS", egl_ext_dir);
                }
            }
        }
    }

    // GTK 4.16+ defaults to the Vulkan GSK renderer on Wayland, which can emit
    // `VK_SUBOPTIMAL_KHR` Gdk-WARNINGs during hover/animation frames on some
    // Wayland compositors/drivers and bridges OpenGL `GtkGLArea` via DMA-BUF.
    // Default to GTK's OpenGL renderer before GTK initializes unless overridden.
    if std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "gl");
    }

    // Ensure Wayland/EGL/Mesa driver search paths are respected if running outside nixGL
    #[cfg(target_os = "linux")]
    {
        if std::path::Path::new("/run/opengl-driver/lib").exists()
            && std::env::var_os("LIBGL_DRIVERS_PATH").is_none()
        {
            log(
                LogSubsystem::General,
                LogLevel::Info,
                "Detected NixOS/Linux /run/opengl-driver/lib hardware GL drivers",
            );
        }
    }

    let cli_arg = std::env::args().nth(1).map(PathBuf::from);
    let initial_media = cli_arg.as_ref().filter(|p| p.is_file()).cloned();

    // Start background Tokio runtime for Intiface WebSocket communication
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create Tokio runtime");

    let mut cfg_loaded = AppConfig::load();
    let initial_dir = match cli_arg {
        Some(ref p) if p.is_dir() => p.clone(),
        Some(ref p) if p.is_file() => p
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_else(|| cfg_loaded.get_initial_dir()),
        _ => cfg_loaded.get_initial_dir(),
    };
    cfg_loaded.current_dir = Some(initial_dir.clone());

    let intiface_url = cfg_loaded.intiface_url.clone();
    let show_hidden = cfg_loaded.show_hidden_files;
    let central_scripts_dir = Some(cfg_loaded.ai_scripts_dir.clone());

    let config = Arc::new(RwLock::new(cfg_loaded));

    let (intiface, _intiface_task) = rt.block_on(async { IntifaceClient::new(intiface_url) });
    intiface.set_config(config.clone());

    let library = LibraryManager::new(initial_dir, show_hidden, central_scripts_dir);
    let mpv_ctrl = MpvController::new();
    let thumbnails = ThumbnailManager::new();
    let sync_worker = SyncWorker::new(config.clone(), mpv_ctrl.clone(), intiface.clone());

    let app = adw::Application::builder()
        .application_id("com.funsync.Player")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let window_holder: std::rc::Rc<RefCell<Option<std::rc::Rc<ui::app::FunsyncWindow>>>> =
        std::rc::Rc::new(RefCell::new(None));

    let init_media_cell = RefCell::new(initial_media);
    app.connect_activate(move |adw_app| {
        if let Some(existing) = window_holder.borrow().as_ref() {
            let _ = existing;
            return;
        }
        let media = init_media_cell.borrow_mut().take();
        let win = ui::app::FunsyncWindow::build_and_present(
            adw_app,
            config.clone(),
            intiface.clone(),
            library.clone(),
            mpv_ctrl.clone(),
            sync_worker.clone(),
            thumbnails.clone(),
            media,
        );
        *window_holder.borrow_mut() = Some(win);
    });

    app.run_with_args::<&str>(&[]);
}
