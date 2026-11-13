# FunSync Player (`funsync-player-rs`) Agent Guidelines

## Build & Test Environment

- `cargo` and `rustc` are provided via Nix; run build/test commands inside `nix-shell`:
  - `nix-shell --run "cargo test"`
  - `nix-shell --run "cargo build"`
  - `nix-shell --run "cargo clippy --all-targets"`
  - `nix-shell --run "cargo build --release"` (launched by `./run.sh`)
- `shell.nix` and `flake.nix` provide GTK4 (`gtk4`), `libadwaita`, `libepoxy`, `librsvg` SVG GdkPixbuf loader cache (`GDK_PIXBUF_MODULE_FILE`), `adwaita-icon-theme`, `mpv`, and `ffmpeg`.

## UI Architecture & GTK4 / `libadwaita` Guidelines

1. **Pure Modern Adwaita Cinema (`adw::ColorScheme::ForceDark`)**
   - Always use native `gtk4` / `libadwaita` widgets (`AdwNavigationSplitView`, `AdwOverlaySplitView`, `AdwPreferencesDialog`, `AdwAlertDialog`, `AdwActionRow`, `AdwExpanderRow`, `AdwComboRow`, `AdwSpinRow`, `AdwSwitchRow`, `AdwToastOverlay`) rather than custom-drawn chrome.
   - Keep central video stage pure `#000000` (`.video-stage`), rendered directly into `GtkGLArea` via `libmpv2` OpenGL FBO rendering (`EmbeddedPlayer::render_into_current_fbo`).
   - Reserve bright semantic colors exclusively for haptic telemetry (`#f66151` Edge Rose, `#33d17a` Gush Mint, `#f5c211` Loop Amber, `#e01b24` Emergency Stop Red).

2. **Icons, Styling & Unicode Safety**
   - Use standard `adwaita-icon-theme` `-symbolic` icon names or the custom embedded 16x16 SVGs under `assets/icons/hicolor/scalable/actions/` registered via `ui::theme::install_custom_icons`.
   - Prefer GTK CSS classes (`.osd-capsule`, `.osd-top-bar`, `.library-card`, `.thumb-frame`, `.numeric-tabular`, `.shortcut-kbd`) in `ui::theme` with `@define-color` overrides for `ThemePreset` (`MidnightDark`, `OledBlack`, `HighContrast`) and `ui_scale` typography scaling.
   - Do not use `use eframe` / `egui` — UI state changes via callbacks, `sync_guard` flags, and diff-gated updates.

3. **OpenGL & HiDPI Lifecycle**
   - Initialize `EmbeddedPlayer::new()` independently of GL; attach/detach `RenderContext` strictly inside `GtkGLArea::connect_realize` (`init_gl`) and `connect_unrealize` (`deinit_gl`).
   - Always scale `GtkGLArea` viewport/render dimensions with `connect_resize` pixel dimensions (or `width * scale_factor`) so 4K/HiDPI screens render cleanly.

4. **Verification**
   - Always run `nix-shell --run "cargo test"`, `nix-shell --run "cargo clippy --all-targets"`, and `nix-shell --run "cargo build --release"` after UI or backend modifications.
