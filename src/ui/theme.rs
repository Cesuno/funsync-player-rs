use crate::config::{clamp_ui_scale, ThemePreset};
use crate::thumbnails::{DecodedImage, NormalizedRect};
use directories::ProjectDirs;
use gtk4::gdk;
use gtk4::glib;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

const ICON_HAPTIC: &[u8] =
    include_bytes!("../../assets/icons/hicolor/scalable/actions/funsync-haptic-symbolic.svg");
const ICON_AI: &[u8] =
    include_bytes!("../../assets/icons/hicolor/scalable/actions/funsync-ai-symbolic.svg");
const ICON_PANIC: &[u8] =
    include_bytes!("../../assets/icons/hicolor/scalable/actions/funsync-panic-symbolic.svg");
const ICON_SCRIPT: &[u8] =
    include_bytes!("../../assets/icons/hicolor/scalable/actions/funsync-script-symbolic.svg");

pub const EMBEDDED_SYMBOLIC_ICONS: &[(&str, &[u8])] = &[
    ("funsync-haptic-symbolic", ICON_HAPTIC),
    ("funsync-ai-symbolic", ICON_AI),
    ("funsync-panic-symbolic", ICON_PANIC),
    ("funsync-script-symbolic", ICON_SCRIPT),
];

/// Semantic RGB/RGBA color palette for Cairo custom drawing (`TimelineWidget` & meters).
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct CinemaPalette {
    pub bg_canvas: (f64, f64, f64),
    pub accent_blue: (f64, f64, f64),
    pub edge_rose: (f64, f64, f64),
    pub gush_mint: (f64, f64, f64),
    pub panic_red: (f64, f64, f64),
    pub track_base: (f64, f64, f64, f64),
    pub text_muted: (f64, f64, f64),
}

impl CinemaPalette {
    pub fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::MidnightDark | ThemePreset::OledBlack => Self {
                bg_canvas: (0.0, 0.0, 0.0),
                accent_blue: (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0), // #3584e4 Adwaita blue
                edge_rose: (246.0 / 255.0, 97.0 / 255.0, 81.0 / 255.0),    // #f66151 Adwaita coral/rose
                gush_mint: (51.0 / 255.0, 209.0 / 255.0, 122.0 / 255.0),   // #33d17a Adwaita emerald
                panic_red: (224.0 / 255.0, 27.0 / 255.0, 36.0 / 255.0),    // #e01b24 Adwaita red
                track_base: (1.0, 1.0, 1.0, 0.14),
                text_muted: (0.72, 0.74, 0.78),
            },
            ThemePreset::HighContrast => Self {
                bg_canvas: (0.0, 0.0, 0.0),
                accent_blue: (0.384, 0.659, 1.0),
                edge_rose: (1.0, 0.482, 0.420),
                gush_mint: (0.341, 0.910, 0.576),
                panic_red: (1.0, 0.247, 0.247),
                track_base: (1.0, 1.0, 1.0, 0.26),
                text_muted: (0.88, 0.90, 0.94),
            },
        }
    }
}

const BASE_CSS: &str = r#"
.video-stage {
    background-color: #000000;
}

.osd-top-bar {
    background: linear-gradient(to bottom, rgba(0, 0, 0, 0.82) 0%, rgba(0, 0, 0, 0.35) 65%, rgba(0, 0, 0, 0.0) 100%);
    color: #ffffff;
    padding: 12px 16px 26px 16px;
}

.osd-top-bar button {
    color: #ffffff;
}

.osd-capsule {
    background-color: rgba(20, 20, 24, 0.84);
    border: 1px solid rgba(255, 255, 255, 0.13);
    border-radius: 16px;
    padding: 10px 16px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.62);
    color: #ffffff;
}

.osd-capsule label {
    color: #ffffff;
}

.osd-hud-pill {
    background-color: rgba(16, 16, 20, 0.88);
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 999px;
    padding: 8px 20px;
    color: #ffffff;
    font-weight: 700;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.5);
}

.library-card {
    border-radius: 12px;
    padding: 6px;
    transition: background-color 140ms ease;
}

.library-card:hover {
    background-color: rgba(255, 255, 255, 0.07);
}

.library-card-selected {
    background-color: alpha(@accent_bg_color, 0.18);
    border: 1px solid alpha(@accent_bg_color, 0.45);
}

.thumb-frame {
    border-radius: 10px;
    background-color: #101014;
    border: 1px solid rgba(255, 255, 255, 0.08);
}

.thumb-placeholder-icon {
    opacity: 0.32;
}

.badge-pill {
    border-radius: 999px;
    padding: 2px 7px;
    font-size: 0.78em;
    font-weight: 700;
}

.badge-duration {
    background-color: rgba(0, 0, 0, 0.78);
    color: #ffffff;
}

.badge-script {
    background-color: rgba(51, 209, 122, 0.90);
    color: #06180e;
}

.badge-ai {
    background-color: rgba(53, 132, 228, 0.92);
    color: #ffffff;
}

.badge-favorite {
    background-color: rgba(246, 97, 81, 0.90);
    color: #ffffff;
}

.mini-player-pill {
    background-color: @mini_pill_bg;
    border: 1px solid @mini_pill_border;
    border-radius: 16px;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.58);
}

.mini-player-pill-body {
    padding: 8px 12px;
}

progressbar.mini-player-progress {
    min-height: 3px;
}

progressbar.mini-player-progress trough {
    min-height: 3px;
    border-radius: 0;
    border: none;
    background-color: rgba(255, 255, 255, 0.08);
}

progressbar.mini-player-progress progress {
    min-height: 3px;
    border-radius: 0;
    background-color: @accent_bg_color;
}

.mini-play-btn {
    background-color: rgba(255, 255, 255, 0.10);
    border: 1px solid rgba(255, 255, 255, 0.12);
}

.mini-play-btn:hover {
    background-color: rgba(255, 255, 255, 0.18);
}

.mini-cinema-btn {
    border-radius: 999px;
    padding: 6px 14px;
    font-weight: 600;
}

.inspector-sidebar {
    background-color: #1c1c21;
    border-left: 1px solid rgba(255, 255, 255, 0.08);
}

.panic-stop-button {
    background-color: #c01c28;
    color: #ffffff;
    font-weight: 700;
    border-radius: 10px;
    padding: 10px 14px;
}

.panic-stop-button:hover {
    background-color: #e01b24;
}

.panic-active-button {
    background-color: #ed333b;
    color: #ffffff;
    font-weight: 800;
    border: 2px solid #ffffff;
    border-radius: 10px;
    padding: 10px 14px;
}

.haptic-mute-pill {
    background-color: rgba(20, 18, 12, 0.90);
    color: #f5c211;
    font-weight: 800;
    border: 1.5px solid #f5c211;
    border-radius: 10px;
    padding: 8px 14px;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.5);
}

.orgasm-button {
    background-color: rgba(246, 97, 81, 0.14);
    color: #f66151;
    font-weight: 700;
    border: 1px solid rgba(246, 97, 81, 0.50);
    border-radius: 10px;
    padding: 9px 14px;
}

.orgasm-button:hover {
    background-color: rgba(246, 97, 81, 0.25);
}

.orgasm-active-button {
    background-color: #f66151;
    color: #ffffff;
    font-weight: 800;
    border: 2px solid #ffffff;
    border-radius: 10px;
    padding: 9px 14px;
    box-shadow: 0 4px 16px rgba(246, 97, 81, 0.45);
}

.orgasm-osd-btn {
    border-radius: 999px;
    padding: 4px 12px;
    font-weight: 700;
    border: 1px solid rgba(246, 97, 81, 0.45);
    color: #f66151;
    background-color: rgba(246, 97, 81, 0.12);
}

.orgasm-osd-btn:hover {
    background-color: rgba(246, 97, 81, 0.24);
}

.orgasm-osd-btn:checked {
    background-color: #f66151;
    color: #ffffff;
    border-color: #ffffff;
}

.meter-edge trough block.filled {
    background-color: #f66151;
}

.meter-gush trough block.filled {
    background-color: #33d17a;
}

.meter-rhythm trough block.filled {
    background-color: #3584e4;
}

.haptic-edge-label {
    color: #f66151;
    font-weight: 700;
}

.haptic-gush-label {
    color: #33d17a;
    font-weight: 700;
}

.drop-overlay {
    background-color: rgba(16, 22, 34, 0.80);
    border: 3px dashed #3584e4;
    border-radius: 20px;
    margin: 20px;
    color: #ffffff;
}

.shortcut-kbd {
    font-family: monospace;
    font-weight: 600;
    background-color: rgba(255, 255, 255, 0.09);
    border: 1px solid rgba(255, 255, 255, 0.18);
    border-radius: 6px;
    padding: 2px 8px;
}

.numeric-tabular {
    font-variant-numeric: tabular-nums;
}

.timeline-preview-popover contents {
    background-color: #121216;
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 10px;
    padding: 5px;
}

.dim-caption {
    opacity: 0.72;
    font-size: 0.88em;
}
"#;

/// Builds complete application CSS for the requested `ThemePreset` and `ui_scale`.
pub fn build_app_css(preset: ThemePreset, ui_scale: f32) -> String {
    let scale = clamp_ui_scale(ui_scale);
    let font_px = (13.5 * scale).round();

    let preset_overrides = match preset {
        ThemePreset::MidnightDark => {
            r#"
@define-color window_bg_color #1c1c20;
@define-color view_bg_color #16161a;
@define-color headerbar_bg_color #202025;
@define-color sidebar_bg_color #1e1e23;
@define-color card_bg_color rgba(255, 255, 255, 0.055);
@define-color accent_bg_color #3584e4;
@define-color accent_color #62a0ea;
@define-color mini_pill_bg rgba(26, 26, 33, 0.92);
@define-color mini_pill_border rgba(255, 255, 255, 0.14);
"#
        }
        ThemePreset::OledBlack => {
            r#"
@define-color window_bg_color #000000;
@define-color view_bg_color #000000;
@define-color headerbar_bg_color #0a0a0d;
@define-color sidebar_bg_color #0c0c10;
@define-color card_bg_color #121216;
@define-color accent_bg_color #3584e4;
@define-color accent_color #62a0ea;
@define-color mini_pill_bg rgba(10, 10, 14, 0.95);
@define-color mini_pill_border rgba(255, 255, 255, 0.14);
.inspector-sidebar {
    background-color: #08080b;
}
"#
        }
        ThemePreset::HighContrast => {
            r#"
@define-color window_bg_color #09090c;
@define-color view_bg_color #000000;
@define-color headerbar_bg_color #111116;
@define-color sidebar_bg_color #111116;
@define-color card_bg_color #1a1a20;
@define-color accent_bg_color #62a0ea;
@define-color accent_color #99c1f1;
@define-color mini_pill_bg rgba(18, 18, 24, 0.96);
@define-color mini_pill_border rgba(255, 255, 255, 0.30);
.library-card, .thumb-frame, .osd-capsule {
    border-color: rgba(255, 255, 255, 0.28);
}
.inspector-sidebar {
    background-color: #101015;
    border-left: 1px solid rgba(255, 255, 255, 0.28);
}
"#
        }
    };

    let card_pad = (6.0 * scale).round() as i32;
    let osd_pad_y = (10.0 * scale).round() as i32;
    let osd_pad_x = (16.0 * scale).round() as i32;

    format!(
        "{preset_overrides}\nwindow {{ font-size: {font_px:.0}px; }}\n{BASE_CSS}\n.library-card {{ padding: {card_pad}px; }}\n.osd-capsule {{ padding: {osd_pad_y}px {osd_pad_x}px; }}\n"
    )
}

/// Builds a GTK4 button displaying both an icon and a text label cleanly without property conflicts.
pub fn icon_label_button(icon_name: &str, label_text: &str) -> gtk4::Button {
    use gtk4::prelude::{BoxExt, ButtonExt};
    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    content.append(&gtk4::Image::from_icon_name(icon_name));
    content.append(&gtk4::Label::new(Some(label_text)));
    let btn = gtk4::Button::new();
    btn.set_child(Some(&content));
    btn
}

/// Installs embedded custom symbolic SVG icons into a runtime hicolor directory and registers it
/// with GTK's `IconTheme` so `icon-name` works regardless of working directory.
pub fn install_custom_icons(display: &gdk::Display) {
    static INSTALLED_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let root = INSTALLED_DIR.get_or_init(|| {
        let base = ProjectDirs::from("com", "funsync", "funsync-player-rs")
            .map(|d| d.cache_dir().join("icons"))
            .unwrap_or_else(|| std::env::temp_dir().join("funsync-icons"));
        let actions_dir = base.join("hicolor/scalable/actions");
        if fs::create_dir_all(&actions_dir).is_err() {
            return None;
        }
        for (name, bytes) in EMBEDDED_SYMBOLIC_ICONS {
            let dest = actions_dir.join(format!("{name}.svg"));
            let _ = fs::write(&dest, bytes);
        }
        Some(base)
    });

    if let Some(dir) = root {
        let theme = gtk4::IconTheme::for_display(display);
        theme.add_search_path(dir);
    }
}

/// Applies pure dark Adwaita color scheme and dynamic CSS provider updates.
pub fn apply_theme(provider: &gtk4::CssProvider, preset: ThemePreset, ui_scale: f32) {
    libadwaita::StyleManager::default().set_color_scheme(libadwaita::ColorScheme::ForceDark);
    let css = build_app_css(preset, ui_scale);
    provider.load_from_string(&css);
}

struct SharedRgbaBytes(std::sync::Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedRgbaBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Converts a full decoded RGBA8 image into a GPU-ready `gdk::MemoryTexture` without copying.
pub fn texture_from_decoded_image(img: &DecodedImage) -> gdk::MemoryTexture {
    let bytes = glib::Bytes::from_owned(SharedRgbaBytes(std::sync::Arc::clone(&img.rgba)));
    gdk::MemoryTexture::new(
        img.width as i32,
        img.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        (img.width as usize) * 4,
    )
}

/// Extracts and uploads a cropped UV slice (e.g. a single storyboard tile) into a `gdk::MemoryTexture`.
pub fn cropped_texture_from_decoded_image(
    img: &DecodedImage,
    uv: NormalizedRect,
) -> gdk::MemoryTexture {
    if img.width == 0 || img.height == 0 {
        return gdk::MemoryTexture::new(
            1,
            1,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_static(&[0, 0, 0, 0]),
            4,
        );
    }
    if (uv.min_x - 0.0).abs() < 1e-4
        && (uv.min_y - 0.0).abs() < 1e-4
        && (uv.max_x - 1.0).abs() < 1e-4
        && (uv.max_y - 1.0).abs() < 1e-4
    {
        return texture_from_decoded_image(img);
    }

    let x0 = ((uv.min_x * img.width as f32).floor() as u32).min(img.width - 1);
    let y0 = ((uv.min_y * img.height as f32).floor() as u32).min(img.height - 1);
    let x1 = ((uv.max_x * img.width as f32).round() as u32).clamp(x0 + 1, img.width);
    let y1 = ((uv.max_y * img.height as f32).round() as u32).clamp(y0 + 1, img.height);
    let crop_w = x1 - x0;
    let crop_h = y1 - y0;

    let src_stride = (img.width as usize) * 4;
    let dst_stride = (crop_w as usize) * 4;
    let mut cropped = Vec::with_capacity(dst_stride * (crop_h as usize));
    for row in y0..y1 {
        let start = (row as usize) * src_stride + (x0 as usize) * 4;
        let end = start + dst_stride;
        if end <= img.rgba.len() {
            cropped.extend_from_slice(&img.rgba[start..end]);
        }
    }
    let bytes = glib::Bytes::from_owned(cropped);
    gdk::MemoryTexture::new(
        crop_w as i32,
        crop_h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        dst_stride,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::TextureExt;

    #[test]
    fn test_embedded_svg_icons_are_valid() {
        for (name, bytes) in EMBEDDED_SYMBOLIC_ICONS {
            let text = std::str::from_utf8(bytes).expect("utf8 svg");
            assert!(
                text.trim_start().starts_with("<svg"),
                "Icon {name} must start with <svg"
            );
            assert!(text.contains("</svg>"), "Icon {name} must close </svg>");
        }
    }

    #[test]
    fn test_theme_css_presets_generate() {
        for preset in [
            ThemePreset::MidnightDark,
            ThemePreset::OledBlack,
            ThemePreset::HighContrast,
        ] {
            let css = build_app_css(preset, 1.25);
            assert!(css.contains(".video-stage"));
            assert!(css.contains(".osd-capsule"));
            assert!(css.contains(".mini-player-pill"));
            assert!(css.contains("font-size: 17px;"));
            assert!(css.contains(".library-card { padding: 8px; }"));
            assert!(css.contains(".osd-capsule { padding: 13px 20px; }"));
            let _ = CinemaPalette::for_preset(preset);
        }
        let hc = build_app_css(ThemePreset::HighContrast, 1.0);
        assert!(hc.contains(".inspector-sidebar"));
    }

    #[test]
    fn test_cropped_texture_tile_dimensions() {
        let img = DecodedImage {
            width: 100,
            height: 20,
            rgba: std::sync::Arc::new(vec![128; 100 * 20 * 4]),
        };
        let tex = cropped_texture_from_decoded_image(
            &img,
            NormalizedRect::from_min_max(0.2, 0.0, 0.3, 1.0),
        );
        assert_eq!(tex.width(), 10);
        assert_eq!(tex.height(), 20);
    }
}
