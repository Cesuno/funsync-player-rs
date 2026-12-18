use super::driver::collect_widgets;
use gtk4::gsk;
use gtk4::prelude::*;
use libadwaita as adw;
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct WidgetRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub label: String,
}

impl WidgetRect {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center_x(&self) -> f64 {
        self.x + self.w * 0.5
    }

    pub fn center_y(&self) -> f64 {
        self.y + self.h * 0.5
    }

    pub fn intersection(&self, other: &WidgetRect) -> (f64, f64) {
        let ix = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let iy = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        (ix, iy)
    }
}

pub fn measure_in(
    widget: &impl IsA<gtk4::Widget>,
    root: &impl IsA<gtk4::Widget>,
    label: impl Into<String>,
) -> Option<WidgetRect> {
    if !widget.is_visible() || !widget.is_mapped() {
        return None;
    }
    let bounds = widget.compute_bounds(root)?;
    Some(WidgetRect {
        x: bounds.x() as f64,
        y: bounds.y() as f64,
        w: bounds.width() as f64,
        h: bounds.height() as f64,
        label: label.into(),
    })
}

pub fn window_rect(window: &adw::ApplicationWindow) -> WidgetRect {
    WidgetRect {
        x: 0.0,
        y: 0.0,
        w: window.width() as f64,
        h: window.height() as f64,
        label: "main_window".to_string(),
    }
}

pub fn find_widgets_by_css_class<T: IsA<gtk4::Widget>>(
    root: &impl IsA<gtk4::Widget>,
    css_class: &str,
) -> Vec<T> {
    collect_widgets::<T>(root)
        .into_iter()
        .filter(|w| w.has_css_class(css_class))
        .collect()
}

pub fn find_button_by_tooltip(
    root: &impl IsA<gtk4::Widget>,
    tooltip_substr: &str,
) -> Option<gtk4::Widget> {
    collect_widgets::<gtk4::Widget>(root).into_iter().find(|w| {
        let is_btn = w.is::<gtk4::Button>()
            || w.is::<gtk4::ToggleButton>()
            || w.is::<gtk4::MenuButton>();
        is_btn
            && w.is_visible()
            && w.is_mapped()
            && w.tooltip_text()
                .is_some_and(|t| t.contains(tooltip_substr))
    })
}

pub fn assert_within_bounds(inner: &WidgetRect, outer: &WidgetRect, tol: f64, ctx: &str) {
    assert!(
        inner.w > 0.0 && inner.h > 0.0,
        "[{ctx}] Widget '{}' has degenerate size ({:.1}x{:.1})",
        inner.label,
        inner.w,
        inner.h
    );
    assert!(
        inner.x >= outer.x - tol
            && inner.right() <= outer.right() + tol
            && inner.y >= outer.y - tol
            && inner.bottom() <= outer.bottom() + tol,
        "[{ctx}] Widget '{}' ({:.1},{:.1} {:.1}x{:.1}) overflows container '{}' ({:.1},{:.1} {:.1}x{:.1})",
        inner.label,
        inner.x,
        inner.y,
        inner.w,
        inner.h,
        outer.label,
        outer.x,
        outer.y,
        outer.w,
        outer.h
    );
}

pub fn assert_no_pairwise_overlap(rects: &[WidgetRect], tol: f64, ctx: &str) {
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            let (ix, iy) = rects[i].intersection(&rects[j]);
            assert!(
                ix <= tol || iy <= tol,
                "[{ctx}] Overlapping widgets '{}' ({:.1},{:.1} {:.1}x{:.1}) and '{}' ({:.1},{:.1} {:.1}x{:.1}): overlap {:.1}x{:.1}",
                rects[i].label,
                rects[i].x,
                rects[i].y,
                rects[i].w,
                rects[i].h,
                rects[j].label,
                rects[j].x,
                rects[j].y,
                rects[j].w,
                rects[j].h,
                ix,
                iy
            );
        }
    }
}

pub fn assert_horizontal_row_aligned(
    rects: &[WidgetRect],
    max_cy_spread: f64,
    min_gap: f64,
    strict_left_to_right: bool,
    ctx: &str,
) {
    assert_horizontal_row_aligned_with_tol(
        rects,
        max_cy_spread,
        min_gap,
        0.5,
        strict_left_to_right,
        ctx,
    );
}

pub fn assert_horizontal_row_aligned_with_tol(
    rects: &[WidgetRect],
    max_cy_spread: f64,
    min_gap: f64,
    overlap_tol: f64,
    strict_left_to_right: bool,
    ctx: &str,
) {
    assert!(
        !rects.is_empty(),
        "[{ctx}] Expected at least 1 widget in horizontal row"
    );
    let mut min_cy = f64::INFINITY;
    let mut max_cy = f64::NEG_INFINITY;
    for r in rects {
        assert!(
            r.w > 0.0 && r.h > 0.0,
            "[{ctx}] Row item '{}' has zero size ({:.1}x{:.1})",
            r.label,
            r.w,
            r.h
        );
        min_cy = min_cy.min(r.center_y());
        max_cy = max_cy.max(r.center_y());
    }
    assert!(
        max_cy - min_cy <= max_cy_spread,
        "[{ctx}] Horizontal row items are vertically crooked (center_y spread {:.2}px > {:.2}px): {:?}",
        max_cy - min_cy,
        max_cy_spread,
        rects
            .iter()
            .map(|r| format!("{}:{:.1}", r.label, r.center_y()))
            .collect::<Vec<_>>()
    );

    assert_no_pairwise_overlap(rects, overlap_tol, ctx);
    if strict_left_to_right {
        for pair in rects.windows(2) {
            let gap = pair[1].x - pair[0].right();
            assert!(
                gap >= min_gap - overlap_tol,
                "[{ctx}] Expected '{}' to sit cleanly right of '{}' (gap {:.1}px < {:.1}px)",
                pair[1].label,
                pair[0].label,
                gap,
                min_gap
            );
        }
    }
}

pub fn assert_similar_sizes(
    rects: &[WidgetRect],
    max_w_diff: f64,
    max_h_diff: f64,
    expected_aspect: Option<(f64, f64)>,
    ctx: &str,
) {
    assert!(
        !rects.is_empty(),
        "[{ctx}] Expected at least 1 widget for size uniformity check"
    );
    let min_w = rects.iter().map(|r| r.w).fold(f64::INFINITY, f64::min);
    let max_w = rects.iter().map(|r| r.w).fold(f64::NEG_INFINITY, f64::max);
    let min_h = rects.iter().map(|r| r.h).fold(f64::INFINITY, f64::min);
    let max_h = rects.iter().map(|r| r.h).fold(f64::NEG_INFINITY, f64::max);

    assert!(
        max_w - min_w <= max_w_diff && max_h - min_h <= max_h_diff,
        "[{ctx}] Non-uniform widget sizes (w spread {:.2}px vs max {:.2}px, h spread {:.2}px vs max {:.2}px): {:?}",
        max_w - min_w,
        max_w_diff,
        max_h - min_h,
        max_h_diff,
        rects
            .iter()
            .map(|r| format!("{}:{:.1}x{:.1}", r.label, r.w, r.h))
            .collect::<Vec<_>>()
    );

    if let Some((target_ratio, tol)) = expected_aspect {
        for r in rects {
            let ratio = r.w / r.h.max(1.0);
            assert!(
                (ratio - target_ratio).abs() <= tol,
                "[{ctx}] Widget '{}' aspect ratio {:.3} ({:.1}x{:.1}) differs from expected {:.3} ± {:.3}",
                r.label,
                ratio,
                r.w,
                r.h,
                target_ratio,
                tol
            );
        }
    }
}

pub fn assert_buttons_by_tooltips(
    search_root: &impl IsA<gtk4::Widget>,
    window: &adw::ApplicationWindow,
    tooltips: &[&str],
    min_px: f64,
    ctx: &str,
) -> Vec<WidgetRect> {
    let win_r = window_rect(window);
    let mut out = Vec::with_capacity(tooltips.len());
    for tip in tooltips {
        let widget = find_button_by_tooltip(search_root, tip).unwrap_or_else(|| {
            panic!("[{ctx}] Expected visible button with tooltip matching '{tip}' was missing")
        });
        let rect = measure_in(&widget, window, *tip)
            .unwrap_or_else(|| panic!("[{ctx}] Button '{tip}' had no layout bounds"));
        assert!(
            rect.w >= min_px && rect.h >= min_px,
            "[{ctx}] Button '{tip}' too small: {:.1}x{:.1}",
            rect.w,
            rect.h
        );
        assert_within_bounds(&rect, &win_r, 1.5, ctx);
        out.push(rect);
    }
    out
}

pub fn assert_grid_cards_and_thumbnails(
    content_root: &impl IsA<gtk4::Widget>,
    window: &adw::ApplicationWindow,
    expected_count: usize,
    ctx: &str,
) {
    let win_r = window_rect(window);
    let cards: Vec<gtk4::Box> =
        find_widgets_by_css_class::<gtk4::Box>(content_root, "library-card")
            .into_iter()
            .filter(|c| c.is_visible() && c.is_mapped())
            .collect();
    assert!(
        cards.len() >= expected_count,
        "[{ctx}] Expected at least {expected_count} visible grid cards, found {}",
        cards.len()
    );

    let mut card_rects = Vec::with_capacity(cards.len());
    let mut thumb_rects = Vec::with_capacity(cards.len());

    for (idx, card) in cards.iter().enumerate() {
        let cr = measure_in(card, window, format!("card[{idx}]"))
            .unwrap_or_else(|| panic!("[{ctx}] Grid card[{idx}] missing bounds"));
        assert_within_bounds(&cr, &win_r, 1.5, ctx);

        let frames: Vec<gtk4::Overlay> =
            find_widgets_by_css_class::<gtk4::Overlay>(card, "thumb-frame")
                .into_iter()
                .filter(|f| f.is_visible() && f.is_mapped())
                .collect();
        assert_eq!(
            frames.len(),
            1,
            "[{ctx}] Card[{idx}] should contain exactly 1 visible .thumb-frame, found {}",
            frames.len()
        );
        let tr = measure_in(&frames[0], window, format!("thumb[{idx}]"))
            .unwrap_or_else(|| panic!("[{ctx}] thumb[{idx}] missing bounds"));
        assert_within_bounds(&tr, &cr, 1.5, ctx);

        // Any overlaid pills (SYNC / Favorite) must lie inside the thumbnail without colliding.
        let badge_rects: Vec<WidgetRect> = find_widgets_by_css_class::<gtk4::Widget>(&frames[0], "badge-pill")
            .into_iter()
            .filter_map(|b| measure_in(&b, window, format!("badge[{idx}]")))
            .collect();
        for br in &badge_rects {
            assert_within_bounds(br, &tr, 1.5, ctx);
        }
        assert_no_pairwise_overlap(&badge_rects, 0.5, &format!("{ctx} card[{idx}] badges"));

        card_rects.push(cr);
        thumb_rects.push(tr);
    }

    assert_no_pairwise_overlap(&card_rects, 0.5, &format!("{ctx} cards"));
    assert_similar_sizes(&card_rects, 2.0, 2.0, None, &format!("{ctx} cards"));
    assert_similar_sizes(
        &thumb_rects,
        2.0,
        2.0,
        Some((16.0 / 9.0, 0.08)),
        &format!("{ctx} thumbnails"),
    );

    // Group cards into rows by Y and check clean row alignment & consistent horizontal gaps
    let mut rows: Vec<Vec<WidgetRect>> = Vec::new();
    for cr in card_rects {
        if let Some(row) = rows.iter_mut().find(|r| (r[0].y - cr.y).abs() <= 4.0) {
            row.push(cr);
        } else {
            rows.push(vec![cr]);
        }
    }
    for (r_idx, row) in rows.iter_mut().enumerate() {
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_horizontal_row_aligned(row, 2.0, 4.0, true, &format!("{ctx} grid row {r_idx}"));
        if row.len() >= 3 {
            let gaps: Vec<f64> = row.windows(2).map(|w| w[1].x - w[0].right()).collect();
            let min_g = gaps.iter().copied().fold(f64::INFINITY, f64::min);
            let max_g = gaps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            assert!(
                max_g - min_g <= 3.0,
                "[{ctx}] Inconsistent horizontal card gaps in row {r_idx}: {gaps:?}"
            );
        }
    }
}

pub fn assert_list_rows_and_thumbnails(
    content_root: &impl IsA<gtk4::Widget>,
    window: &adw::ApplicationWindow,
    expected_count: usize,
    ctx: &str,
) {
    let win_r = window_rect(window);
    let rows: Vec<adw::ActionRow> = collect_widgets::<adw::ActionRow>(content_root)
        .into_iter()
        .filter(|r| r.is_visible() && r.is_mapped())
        .collect();
    assert!(
        rows.len() >= expected_count,
        "[{ctx}] Expected at least {expected_count} list rows, found {}",
        rows.len()
    );

    let mut row_rects = Vec::with_capacity(rows.len());
    let mut thumb_rects = Vec::with_capacity(rows.len());

    for (idx, row) in rows.iter().enumerate() {
        let rr = measure_in(row, window, format!("list_row[{idx}]"))
            .unwrap_or_else(|| panic!("[{ctx}] list_row[{idx}] missing bounds"));
        assert_within_bounds(&rr, &win_r, 1.5, ctx);

        let frames: Vec<gtk4::Overlay> =
            find_widgets_by_css_class::<gtk4::Overlay>(row, "thumb-frame")
                .into_iter()
                .filter(|f| f.is_visible() && f.is_mapped())
                .collect();
        assert_eq!(
            frames.len(),
            1,
            "[{ctx}] List row[{idx}] should contain 1 compact .thumb-frame, found {}",
            frames.len()
        );
        let tr = measure_in(&frames[0], window, format!("list_thumb[{idx}]"))
            .unwrap_or_else(|| panic!("[{ctx}] list_thumb[{idx}] missing bounds"));
        assert_within_bounds(&tr, &rr, 1.5, ctx);

        row_rects.push(rr);
        thumb_rects.push(tr);
    }

    assert_no_pairwise_overlap(&row_rects, 0.5, &format!("{ctx} list rows"));
    row_rects.sort_by(|a, b| a.y.total_cmp(&b.y));
    let min_x = row_rects.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
    let max_x = row_rects.iter().map(|r| r.x).fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max_x - min_x <= 2.0,
        "[{ctx}] List rows left-edge misaligned (spread {:.2}px)",
        max_x - min_x
    );
    assert_similar_sizes(&row_rects, 2.0, 10.0, None, &format!("{ctx} list rows"));
    for pair in row_rects.windows(2) {
        assert!(
            pair[0].bottom() <= pair[1].y + 1.0,
            "[{ctx}] List rows not vertically stacked cleanly: {} bottom={:.1}, {} y={:.1}",
            pair[0].label,
            pair[0].bottom(),
            pair[1].label,
            pair[1].y
        );
    }

    assert_similar_sizes(
        &thumb_rects,
        2.0,
        2.0,
        Some((72.0 / 40.0, 0.10)),
        &format!("{ctx} list thumbnails"),
    );
}

#[derive(Debug, Clone)]
pub struct PixelAuditStats {
    pub width: i32,
    pub height: i32,
    pub luma_min: u8,
    pub luma_max: u8,
    pub distinct_color_buckets: usize,
    pub nonzero_pixels: usize,
    pub buffer: Vec<u8>,
}

/// Renders `target` through GTK4's live `WidgetPaintable` + `gsk::Renderer` and downloads BGRA8 bytes.
pub fn render_widget_pixels(
    window: &adw::ApplicationWindow,
    target: &impl IsA<gtk4::Widget>,
) -> Option<PixelAuditStats> {
    let w = target.width();
    let h = target.height();
    if w <= 0 || h <= 0 {
        return None;
    }
    let renderer = gtk4::prelude::NativeExt::renderer(window).unwrap_or_else(|| {
        let cr = gsk::CairoRenderer::new();
        use gsk::prelude::GskRendererExt;
        cr.realize_for_display(&gtk4::prelude::WidgetExt::display(window))
            .expect("realize fallback CairoRenderer");
        cr.upcast::<gsk::Renderer>()
    });
    let paintable = gtk4::WidgetPaintable::new(Some(target));
    target.queue_draw();
    let mut node_opt = None;
    for _ in 0..12 {
        let ctx = gtk4::glib::MainContext::default();
        while ctx.iteration(false) {}
        let snapshot = gtk4::Snapshot::new();
        paintable.snapshot(&snapshot, w as f64, h as f64);
        if let Some(n) = snapshot.to_node() {
            node_opt = Some(n);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    let node = node_opt.unwrap_or_else(|| {
        panic!(
            "WidgetPaintable produced empty RenderNode for {} ({w}x{h})",
            target.widget_name()
        )
    });
    let viewport = gtk4::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    use gsk::prelude::GskRendererExt;
    let tex = renderer.render_texture(&node, Some(&viewport));
    let tw = tex.width();
    let th = tex.height();
    let stride = (tw as usize) * 4;
    let mut buf = vec![0u8; stride * (th as usize)];
    tex.download(&mut buf, stride);

    let mut luma_min = 255u8;
    let mut luma_max = 0u8;
    let mut buckets: HashSet<u16> = HashSet::new();
    let mut nonzero_pixels = 0usize;

    // Sample every 4th pixel for fast full-surface analysis
    for chunk in buf.as_chunks::<4>().0.iter().step_by(4) {
        let (b, g, r) = (chunk[0], chunk[1], chunk[2]);
        let luma = ((r as u16 + g as u16 + b as u16) / 3) as u8;
        luma_min = luma_min.min(luma);
        luma_max = luma_max.max(luma);
        if r > 8 || g > 8 || b > 8 {
            nonzero_pixels += 1;
        }
        let bucket = (((r >> 4) as u16) << 8) | (((g >> 4) as u16) << 4) | ((b >> 4) as u16);
        buckets.insert(bucket);
    }

    Some(PixelAuditStats {
        width: tw,
        height: th,
        luma_min,
        luma_max,
        distinct_color_buckets: buckets.len(),
        nonzero_pixels,
        buffer: buf,
    })
}

pub fn assert_rendered_visually_active(
    window: &adw::ApplicationWindow,
    target: &impl IsA<gtk4::Widget>,
    min_luma_span: u8,
    min_color_buckets: usize,
    ctx: &str,
) -> PixelAuditStats {
    let stats = render_widget_pixels(window, target)
        .unwrap_or_else(|| panic!("[{ctx}] Failed to snapshot rendered pixels from GSK renderer"));
    let span = stats.luma_max.saturating_sub(stats.luma_min);
    assert!(
        span >= min_luma_span && stats.distinct_color_buckets >= min_color_buckets,
        "[{ctx}] Rendered frame looks blank/flat ({}x{}, luma {}..{}, span={}, buckets={})",
        stats.width,
        stats.height,
        stats.luma_min,
        stats.luma_max,
        span,
        stats.distinct_color_buckets
    );
    stats
}

pub fn fraction_pixels_changed(a: &PixelAuditStats, b: &PixelAuditStats, threshold: u8) -> f64 {
    if a.buffer.len() != b.buffer.len() || a.buffer.is_empty() {
        return 0.0;
    }
    let mut changed = 0usize;
    let mut total = 0usize;
    for (pa, pb) in a
        .buffer
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(4)
        .zip(b.buffer.as_chunks::<4>().0.iter().step_by(4))
    {
        total += 1;
        let diff = pa[0].abs_diff(pb[0]).max(pa[1].abs_diff(pb[1])).max(pa[2].abs_diff(pb[2]));
        if diff >= threshold {
            changed += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        changed as f64 / total as f64
    }
}
