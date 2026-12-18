use crate::config::ThemePreset;
use crate::thumbnails::{
    quantize_timeline_bucket_ms, DecodedImage, NormalizedRect, ThumbnailManager,
    TIMELINE_SHEET_TILES,
};
use crate::ui::theme::{cropped_texture_from_decoded_image, texture_from_decoded_image, CinemaPalette};
use gtk4::cairo;
use gtk4::gdk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// User interactions emitted by [`TimelineWidget`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimelineAction {
    ScrubStarted(f64),
    ScrubMoved(f64),
    ScrubEnded(f64),
    ScrubCancelled,
    PointerHovering,
}

#[derive(Clone)]
struct TimelineRenderData {
    duration_secs: f64,
    pos_secs: f64,
    scrub_pos_secs: Option<f64>,
    scrub_hold: Option<(f64, Instant)>,
    last_drawn_play_x: f64,
    last_hover_drawn_x: Option<f64>,
    heatmap: Arc<Vec<f32>>,
    curve_points: Arc<Vec<f32>>,
    current_video_path: Option<PathBuf>,
    preset: ThemePreset,
    hover_frac: Option<f64>,
    is_dragging: bool,
    pointer_inside: bool,
    drag_start_x: f64,
    scrub_emitted: bool,
    last_scrub_emit_x: f64,
    last_preview_key: Option<(usize, usize, usize)>,
    last_preview_lookup: Option<(u64, usize)>,
    last_preview_time_sec: Option<u64>,
    last_preview_time_text: String,
    last_popover_px: Option<i32>,
}

impl Default for TimelineRenderData {
    fn default() -> Self {
        Self {
            duration_secs: 0.0,
            pos_secs: 0.0,
            scrub_pos_secs: None,
            scrub_hold: None,
            last_drawn_play_x: -1.0,
            last_hover_drawn_x: None,
            heatmap: Arc::new(Vec::new()),
            curve_points: Arc::new(Vec::new()),
            current_video_path: None,
            preset: ThemePreset::MidnightDark,
            hover_frac: None,
            is_dragging: false,
            pointer_inside: false,
            drag_start_x: 0.0,
            scrub_emitted: false,
            last_scrub_emit_x: -1.0,
            last_preview_key: None,
            last_preview_lookup: None,
            last_preview_time_sec: None,
            last_preview_time_text: String::new(),
            last_popover_px: None,
        }
    }
}

struct CachedTimelineStatic {
    width_px: i32,
    height_px: i32,
    scale: i32,
    preset: ThemePreset,
    heatmap: Arc<Vec<f32>>,
    curve_points: Arc<Vec<f32>>,
    surface: cairo::ImageSurface,
}

#[derive(Default)]
struct PreviewTileCache {
    sheet_ptr: usize,
    tiles: HashMap<(usize, usize), gdk::MemoryTexture>,
}

impl PreviewTileCache {
    fn clear(&mut self) {
        self.sheet_ptr = 0;
        self.tiles.clear();
    }

    fn get_or_insert(
        &mut self,
        img: &DecodedImage,
        uv: NormalizedRect,
        bx: usize,
        by: usize,
    ) -> gdk::MemoryTexture {
        let is_full = (uv.min_x - 0.0).abs() < 1e-4
            && (uv.min_y - 0.0).abs() < 1e-4
            && (uv.max_x - 1.0).abs() < 1e-4
            && (uv.max_y - 1.0).abs() < 1e-4;
        if is_full {
            return texture_from_decoded_image(img);
        }

        let ptr = Arc::as_ptr(&img.rgba) as usize;
        if self.sheet_ptr != ptr {
            self.sheet_ptr = ptr;
            self.tiles.clear();
        }
        self.tiles
            .entry((bx, by))
            .or_insert_with(|| cropped_texture_from_decoded_image(img, uv))
            .clone()
    }
}

type ActionCallback = Rc<RefCell<Option<Rc<dyn Fn(TimelineAction)>>>>;

const PREVIEW_THUMB_W: i32 = 168;
const PREVIEW_THUMB_H: i32 = 94;

/// Interactive Cairo-rendered timeline combining funscript spline, velocity heatmap, and hover
/// storyboard thumbnail popover.
pub struct TimelineWidget {
    drawing_area: gtk4::DrawingArea,
    popover: gtk4::Popover,
    preview_frame: gtk4::Overlay,
    preview_picture: gtk4::Picture,
    preview_time_label: gtk4::Label,
    state: Rc<RefCell<TimelineRenderData>>,
    static_cache: Rc<RefCell<Option<CachedTimelineStatic>>>,
    tile_cache: RefCell<PreviewTileCache>,
    on_action: ActionCallback,
    seek_debounce_timer: Rc<RefCell<Option<gtk4::glib::SourceId>>>,
    scrub_start_timer: Rc<RefCell<Option<gtk4::glib::SourceId>>>,
    last_motion_at: Rc<RefCell<Option<Instant>>>,
    last_hover_emit_at: Rc<Cell<Option<Instant>>>,
}

impl TimelineWidget {
    pub fn new(thumbnails: Arc<ThumbnailManager>) -> Rc<Self> {
        let drawing_area = gtk4::DrawingArea::builder()
            .hexpand(true)
            .height_request(38)
            .focusable(true)
            .focus_on_click(false)
            .accessible_role(gtk4::AccessibleRole::Slider)
            .build();
        drawing_area.set_cursor_from_name(Some("pointer"));

        // Fixed-size preview frame with an unmeasured Picture overlay so swapping between
        // 192x108 storyboard tiles and 320xH exact frames never resizes the hover popover.
        let preview_frame = gtk4::Overlay::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        preview_frame.add_css_class("thumb-frame");
        preview_frame.set_overflow(gtk4::Overflow::Hidden);

        let preview_spacer = gtk4::Box::builder()
            .width_request(PREVIEW_THUMB_W)
            .height_request(PREVIEW_THUMB_H)
            .hexpand(false)
            .vexpand(false)
            .build();

        let preview_picture = gtk4::Picture::builder()
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Fill)
            .content_fit(gtk4::ContentFit::Contain)
            .can_shrink(true)
            .can_target(false)
            .build();

        preview_frame.set_child(Some(&preview_spacer));
        preview_frame.add_overlay(&preview_picture);
        preview_frame.set_measure_overlay(&preview_picture, false);
        preview_frame.set_clip_overlay(&preview_picture, true);

        let preview_time_label = gtk4::Label::builder()
            .label("0:00")
            .halign(gtk4::Align::Center)
            .build();
        preview_time_label.add_css_class("numeric-tabular");
        preview_time_label.add_css_class("caption-heading");

        let popover_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(4)
            .build();
        popover_box.append(&preview_frame);
        popover_box.append(&preview_time_label);

        let popover = gtk4::Popover::builder()
            .child(&popover_box)
            .autohide(false)
            .has_arrow(true)
            .can_target(false)
            .position(gtk4::PositionType::Top)
            .build();
        popover.add_css_class("timeline-preview-popover");
        popover.set_parent(&drawing_area);

        let state = Rc::new(RefCell::new(TimelineRenderData::default()));
        let static_cache = Rc::new(RefCell::new(None));
        let on_action: ActionCallback = Rc::new(RefCell::new(None));

        let widget = Rc::new(Self {
            drawing_area,
            popover,
            preview_frame,
            preview_picture,
            preview_time_label,
            state,
            static_cache,
            tile_cache: RefCell::new(PreviewTileCache::default()),
            on_action,
            seek_debounce_timer: Rc::new(RefCell::new(None)),
            scrub_start_timer: Rc::new(RefCell::new(None)),
            last_motion_at: Rc::new(RefCell::new(None)),
            last_hover_emit_at: Rc::new(Cell::new(None)),
        });

        widget.setup_draw();
        widget.setup_gestures(thumbnails);
        widget.setup_cleanup();
        widget
    }

    fn setup_cleanup(&self) {
        let timer = self.seek_debounce_timer.clone();
        let scrub_timer = self.scrub_start_timer.clone();
        let popover = self.popover.clone();
        self.drawing_area.connect_destroy(move |_| {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = scrub_timer.borrow_mut().take() {
                id.remove();
            }
            popover.popdown();
            popover.unparent();
        });
    }

    pub fn widget(&self) -> &gtk4::DrawingArea {
        &self.drawing_area
    }

    pub fn connect_action<F>(&self, cb: F)
    where
        F: Fn(TimelineAction) + 'static,
    {
        *self.on_action.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn is_dragging(&self) -> bool {
        self.state.borrow().is_dragging
    }

    pub fn is_popover_visible(&self) -> bool {
        self.popover.is_visible()
    }

    pub fn preview_time_text(&self) -> String {
        self.preview_time_label.text().to_string()
    }

    pub fn preview_frame(&self) -> &gtk4::Overlay {
        &self.preview_frame
    }

    pub fn position_secs(&self) -> f64 {
        self.state.borrow().pos_secs
    }

    pub fn duration_secs(&self) -> f64 {
        self.state.borrow().duration_secs
    }

    /// Updates timeline state and triggers a Cairo redraw only when visible pixel movement or
    /// metadata changes occur.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        pos_secs: f64,
        duration_secs: f64,
        heatmap: &Arc<Vec<f32>>,
        curve_points: &Arc<Vec<f32>>,
        video_path: Option<&PathBuf>,
        preset: ThemePreset,
    ) {
        let width = self.drawing_area.width().max(1) as f64;
        let mut clear_tiles = false;
        let should_redraw = {
            let mut st = self.state.borrow_mut();
            let effective_pos = resolve_effective_position(&mut st.scrub_hold, pos_secs.max(0.0));
            let safe_dur = duration_secs.max(0.0);
            let new_play_x = if safe_dur > 0.0 {
                (effective_pos / safe_dur).clamp(0.0, 1.0) * width
            } else {
                0.0
            };
            let pos_px_moved =
                st.last_drawn_play_x < 0.0 || (new_play_x - st.last_drawn_play_x).abs() >= 0.5;
            let dur_changed = (st.duration_secs - safe_dur).abs() > 0.01;
            let heat_changed = !Arc::ptr_eq(&st.heatmap, heatmap);
            let curve_changed = !Arc::ptr_eq(&st.curve_points, curve_points);
            let path_changed = st.current_video_path.as_ref() != video_path;
            let preset_changed = st.preset != preset;

            let non_pos_changed =
                dur_changed || heat_changed || curve_changed || path_changed || preset_changed;

            if (effective_pos - st.pos_secs).abs() > 0.001 || non_pos_changed {
                st.pos_secs = effective_pos;
                st.duration_secs = safe_dur;
                if heat_changed {
                    st.heatmap = Arc::clone(heatmap);
                }
                if curve_changed {
                    st.curve_points = Arc::clone(curve_points);
                }
                if path_changed {
                    st.current_video_path = video_path.cloned();
                    st.scrub_hold = None;
                    st.last_drawn_play_x = -1.0;
                    st.last_hover_drawn_x = None;
                    st.last_preview_key = None;
                    st.last_preview_lookup = None;
                    st.last_preview_time_sec = None;
                    st.last_preview_time_text.clear();
                    st.last_popover_px = None;
                    clear_tiles = true;
                } else if dur_changed {
                    st.last_preview_lookup = None;
                }
                st.preset = preset;
            }
            // While actively dragging, playhead follows `scrub_pos_secs`, so ignore `pos_secs`-only ticks.
            let redraw = non_pos_changed || (!st.is_dragging && pos_px_moved);
            if redraw {
                st.last_drawn_play_x = new_play_x;
            }
            redraw
        };

        if clear_tiles {
            self.tile_cache.borrow_mut().clear();
        }
        if should_redraw {
            self.drawing_area.queue_draw();
        }
    }

    fn emit(&self, action: TimelineAction) {
        let cb = self.on_action.borrow().clone();
        if let Some(cb) = cb {
            cb(action);
        }
    }

    /// Refreshes the currently visible hover preview popover when a background seek finishes.
    pub fn refresh_hover_preview(&self, thumbnails: &ThumbnailManager) {
        self.state.borrow_mut().last_preview_lookup = None;
        self.refresh_hover_preview_inner(thumbnails, false);
    }

    fn refresh_hover_preview_inner(&self, thumbnails: &ThumbnailManager, queue_exact_seek: bool) {
        let hover_frac = self.state.borrow().hover_frac;
        if let Some(frac) = hover_frac {
            let width = self.drawing_area.width().max(1) as f64;
            self.update_hover_preview_display(frac * width, thumbnails, queue_exact_seek);
        }
    }

    fn cancel_seek_debounce(&self) {
        let old = self.seek_debounce_timer.borrow_mut().take();
        if let Some(old) = old {
            old.remove();
        }
    }

    fn cancel_scrub_start_timer(&self) {
        let old = self.scrub_start_timer.borrow_mut().take();
        if let Some(old) = old {
            old.remove();
        }
    }

    fn update_hover_preview_display(
        &self,
        x: f64,
        thumbnails: &ThumbnailManager,
        queue_exact_seek: bool,
    ) {
        let width = self.drawing_area.width().max(1) as f64;
        let frac = (x / width).clamp(0.0, 1.0);
        let (dur, path_opt) = {
            let mut st = self.state.borrow_mut();
            st.hover_frac = Some(frac);
            (st.duration_secs, st.current_video_path.clone())
        };

        if dur <= 0.0 {
            self.popover.popdown();
            return;
        }

        let target_secs = frac * dur;
        let target_sec_floor = target_secs.max(0.0).floor() as u64;
        let need_time_update = {
            let mut st = self.state.borrow_mut();
            if st.last_preview_time_sec != Some(target_sec_floor) {
                st.last_preview_time_sec = Some(target_sec_floor);
                true
            } else {
                false
            }
        };
        if need_time_update {
            let formatted_time = format_time(target_secs);
            let mut st = self.state.borrow_mut();
            if st.last_preview_time_text != formatted_time {
                st.last_preview_time_text = formatted_time.clone();
                drop(st);
                self.preview_time_label.set_text(&formatted_time);
            }
        }

        let bucket_ms = quantize_timeline_bucket_ms(target_secs, dur);
        let pct = (target_secs / dur).clamp(0.0, 0.9999);
        let tile_idx =
            ((pct * TIMELINE_SHEET_TILES as f64).floor() as usize).min(TIMELINE_SHEET_TILES - 1);
        let lookup_sig = (bucket_ms, tile_idx);
        let skip_lookup = !queue_exact_seek && {
            let st = self.state.borrow();
            st.last_preview_lookup == Some(lookup_sig)
        };

        if !skip_lookup {
            self.state.borrow_mut().last_preview_lookup = Some(lookup_sig);
            let preview_tex = path_opt.as_ref().and_then(|path| {
                thumbnails
                    .get_timeline_preview_uv_opts(path, target_secs, dur, queue_exact_seek)
                    .map(|(img, uv)| {
                        let key = preview_cache_key(&img, uv);
                        (img, uv, key)
                    })
            });

            if let Some((img, uv, key)) = preview_tex {
                let key_changed = {
                    let mut st = self.state.borrow_mut();
                    if st.last_preview_key != Some(key) {
                        st.last_preview_key = Some(key);
                        true
                    } else {
                        false
                    }
                };
                if key_changed {
                    let tex = self.tile_cache.borrow_mut().get_or_insert(&img, uv, key.1, key.2);
                    self.preview_picture.set_paintable(Some(&tex));
                }
                if !self.preview_frame.is_visible() {
                    self.preview_frame.set_visible(true);
                }
            } else {
                self.state.borrow_mut().last_preview_key = None;
                if self.preview_frame.is_visible() {
                    self.preview_frame.set_visible(false);
                }
                if self.preview_picture.paintable().is_some() {
                    self.preview_picture.set_paintable(None::<&gdk::Texture>);
                }
            }
        }

        let max_px = self.drawing_area.width().max(8) - 4;
        let px = (x.round() as i32).clamp(4, max_px);
        let needs_reposition = {
            let mut st = self.state.borrow_mut();
            let at_edge = px <= 8 || px >= max_px - 4;
            let moved_enough = st.last_popover_px.is_none_or(|prev| {
                (prev - px).abs() >= 6 || (at_edge && prev != px)
            });
            if moved_enough || !self.popover.is_visible() {
                st.last_popover_px = Some(px);
                true
            } else {
                false
            }
        };
        if needs_reposition {
            self.popover
                .set_pointing_to(Some(&gdk::Rectangle::new(px, 2, 1, 1)));
        }
        if !self.popover.is_visible() {
            self.popover.popup();
        }
        let hover_moved = {
            let mut st = self.state.borrow_mut();
            let moved = st
                .last_hover_drawn_x
                .is_none_or(|prev| (prev - x).abs() >= 0.5);
            if moved {
                st.last_hover_drawn_x = Some(x);
            }
            moved
        };
        if hover_moved {
            self.drawing_area.queue_draw();
        }
    }

    fn update_hover_preview_debounced(
        self: &Rc<Self>,
        x: f64,
        thumbnails: &Arc<ThumbnailManager>,
    ) {
        let now = Instant::now();
        let is_fast_sweep = self
            .last_motion_at
            .borrow()
            .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(35));
        *self.last_motion_at.borrow_mut() = Some(now);

        self.cancel_seek_debounce();

        if !is_fast_sweep {
            self.update_hover_preview_display(x, thumbnails, true);
            return;
        }

        self.update_hover_preview_display(x, thumbnails, false);
        let weak = Rc::downgrade(self);
        let thumbs = thumbnails.clone();
        let timer_ref = self.seek_debounce_timer.clone();
        let id = gtk4::glib::timeout_add_local(Duration::from_millis(40), move || {
            *timer_ref.borrow_mut() = None;
            if let Some(this) = weak.upgrade() {
                if !this.state.borrow().is_dragging {
                    this.refresh_hover_preview_inner(&thumbs, true);
                }
            }
            gtk4::glib::ControlFlow::Break
        });
        *self.seek_debounce_timer.borrow_mut() = Some(id);
    }

    fn finish_drag_visuals(&self, committed_target: Option<f64>) {
        self.cancel_scrub_start_timer();
        let mut st = self.state.borrow_mut();
        st.is_dragging = false;
        st.scrub_emitted = false;
        st.last_scrub_emit_x = -1.0;
        st.scrub_pos_secs = None;
        if let Some(target) = committed_target {
            st.pos_secs = target;
            st.scrub_hold = Some((target, Instant::now()));
            st.last_drawn_play_x = -1.0;
        } else {
            st.scrub_hold = None;
        }
        let inside = st.pointer_inside;
        if !inside {
            st.hover_frac = None;
            st.last_hover_drawn_x = None;
        }
        drop(st);

        self.drawing_area.set_cursor_from_name(Some("pointer"));
        if !inside {
            self.popover.popdown();
        }
        self.drawing_area.queue_draw();
    }

    fn setup_gestures(self: &Rc<Self>, thumbnails: Arc<ThumbnailManager>) {
        // Click & Hold-Drag scrubbing
        let drag = gtk4::GestureDrag::new();
        drag.set_button(1);

        let weak = Rc::downgrade(self);
        let thumbs_begin = thumbnails.clone();
        drag.connect_drag_begin(move |gesture, start_x, _| {
            if let Some(this) = weak.upgrade() {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                this.cancel_seek_debounce();
                this.cancel_scrub_start_timer();

                let width = this.drawing_area.width().max(1) as f64;
                let clamped_x = start_x.clamp(0.0, width);
                let target = {
                    let mut st = this.state.borrow_mut();
                    st.is_dragging = true;
                    st.drag_start_x = start_x;
                    st.scrub_emitted = false;
                    st.last_scrub_emit_x = clamped_x;
                    let t = safe_scrub_target(clamped_x, width, st.duration_secs);
                    st.scrub_pos_secs = Some(t);
                    st.hover_frac = Some((clamped_x / width).clamp(0.0, 1.0));
                    t
                };

                this.drawing_area.set_cursor_from_name(Some("grabbing"));
                this.update_hover_preview_display(clamped_x, &thumbs_begin, false);
                this.drawing_area.queue_draw();

                // Defer ScrubStarted briefly so a quick click performs a single direct seek
                // without pausing/unpausing playback or firing a duplicate keyframe seek.
                let weak_timer = Rc::downgrade(&this);
                let timer_ref = this.scrub_start_timer.clone();
                let id = gtk4::glib::timeout_add_local(Duration::from_millis(80), move || {
                    *timer_ref.borrow_mut() = None;
                    if let Some(this2) = weak_timer.upgrade() {
                        let start_target = {
                            let mut st = this2.state.borrow_mut();
                            if st.is_dragging && !st.scrub_emitted {
                                st.scrub_emitted = true;
                                Some(st.scrub_pos_secs.unwrap_or(target))
                            } else {
                                None
                            }
                        };
                        if let Some(t) = start_target {
                            this2.emit(TimelineAction::ScrubStarted(t));
                        }
                    }
                    gtk4::glib::ControlFlow::Break
                });
                *this.scrub_start_timer.borrow_mut() = Some(id);
            }
        });

        let weak = Rc::downgrade(self);
        let thumbs_update = thumbnails.clone();
        drag.connect_drag_update(move |_, offset_x, _| {
            if let Some(this) = weak.upgrade() {
                this.cancel_seek_debounce();
                let width = this.drawing_area.width().max(1) as f64;
                enum DragStep {
                    Ignore,
                    Start(f64, f64),
                    Move(f64, f64),
                }
                let step = {
                    let mut st = this.state.borrow_mut();
                    let cx = (st.drag_start_x + offset_x).clamp(0.0, width);
                    if !st.scrub_emitted {
                        if offset_x.abs() < 3.0 {
                            DragStep::Ignore
                        } else {
                            st.scrub_emitted = true;
                            st.last_scrub_emit_x = cx;
                            let t = safe_scrub_target(cx, width, st.duration_secs);
                            st.scrub_pos_secs = Some(t);
                            st.hover_frac = Some((cx / width).clamp(0.0, 1.0));
                            DragStep::Start(cx, t)
                        }
                    } else if (cx - st.last_scrub_emit_x).abs() < 0.75
                        && cx > 0.5
                        && cx < width - 0.5
                    {
                        DragStep::Ignore
                    } else {
                        st.last_scrub_emit_x = cx;
                        let t = safe_scrub_target(cx, width, st.duration_secs);
                        st.scrub_pos_secs = Some(t);
                        st.hover_frac = Some((cx / width).clamp(0.0, 1.0));
                        DragStep::Move(cx, t)
                    }
                };

                match step {
                    DragStep::Ignore => {}
                    DragStep::Start(cx, t) => {
                        this.cancel_scrub_start_timer();
                        this.update_hover_preview_display(cx, &thumbs_update, false);
                        this.emit(TimelineAction::ScrubStarted(t));
                    }
                    DragStep::Move(cx, t) => {
                        this.update_hover_preview_display(cx, &thumbs_update, false);
                        this.emit(TimelineAction::ScrubMoved(t));
                    }
                }
            }
        });

        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, offset_x, _| {
            if let Some(this) = weak.upgrade() {
                this.cancel_scrub_start_timer();
                let width = this.drawing_area.width().max(1) as f64;
                let final_target = {
                    let st = this.state.borrow();
                    let end_x = if st.scrub_emitted {
                        (st.drag_start_x + offset_x).clamp(0.0, width)
                    } else {
                        st.drag_start_x.clamp(0.0, width)
                    };
                    safe_scrub_target(end_x, width, st.duration_secs)
                };
                this.finish_drag_visuals(Some(final_target));
                this.emit(TimelineAction::ScrubEnded(final_target));
            }
        });

        let weak = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.cancel_scrub_start_timer();
                let emitted = {
                    let st = this.state.borrow();
                    if st.is_dragging {
                        Some(st.scrub_emitted)
                    } else {
                        None
                    }
                };
                if let Some(was_emitted) = emitted {
                    this.finish_drag_visuals(None);
                    if was_emitted {
                        this.emit(TimelineAction::ScrubCancelled);
                    }
                }
            }
        });

        self.drawing_area.add_controller(drag);

        // Accessible keyboard slider stepping when timeline is focused
        let key_ctrl = gtk4::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
            let Some(this) = weak.upgrade() else {
                return gtk4::glib::Propagation::Proceed;
            };
            let (pos, dur) = {
                let st = this.state.borrow();
                (st.scrub_pos_secs.unwrap_or(st.pos_secs), st.duration_secs)
            };
            if dur <= 0.0 {
                return gtk4::glib::Propagation::Proceed;
            }
            let max_target = if dur > 0.3 { (dur - 0.1).max(0.0) } else { dur };
            let fine = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                30.0
            } else {
                5.0
            };
            let target = match keyval {
                gdk::Key::Left | gdk::Key::KP_Left => (pos - fine).clamp(0.0, max_target),
                gdk::Key::Right | gdk::Key::KP_Right => (pos + fine).clamp(0.0, max_target),
                gdk::Key::Page_Up => (pos + 30.0).clamp(0.0, max_target),
                gdk::Key::Page_Down => (pos - 30.0).clamp(0.0, max_target),
                gdk::Key::Home => 0.0,
                gdk::Key::End => max_target,
                _ => return gtk4::glib::Propagation::Proceed,
            };
            this.finish_drag_visuals(Some(target));
            this.emit(TimelineAction::ScrubEnded(target));
            gtk4::glib::Propagation::Stop
        });
        self.drawing_area.add_controller(key_ctrl);

        // Hover storyboard scrubbing
        let motion = gtk4::EventControllerMotion::new();

        let weak = Rc::downgrade(self);
        motion.connect_enter(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.state.borrow_mut().pointer_inside = true;
            }
        });

        let weak = Rc::downgrade(self);
        let thumbs_motion = thumbnails;
        motion.connect_motion(move |_, x, _| {
            if let Some(this) = weak.upgrade() {
                let dragging = {
                    let mut st = this.state.borrow_mut();
                    st.pointer_inside = true;
                    st.is_dragging
                };
                if !dragging {
                    let now = Instant::now();
                    let should_emit_hover = this
                        .last_hover_emit_at
                        .get()
                        .is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(150));
                    if should_emit_hover {
                        this.last_hover_emit_at.set(Some(now));
                        this.emit(TimelineAction::PointerHovering);
                    }
                    this.update_hover_preview_debounced(x, &thumbs_motion);
                }
            }
        });

        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(this) = weak.upgrade() {
                let dragging = {
                    let mut st = this.state.borrow_mut();
                    st.pointer_inside = false;
                    if !st.is_dragging {
                        st.hover_frac = None;
                        st.last_hover_drawn_x = None;
                    }
                    st.is_dragging
                };
                if !dragging {
                    this.cancel_seek_debounce();
                    this.popover.popdown();
                    this.drawing_area.queue_draw();
                }
            }
        });

        self.drawing_area.add_controller(motion);
    }

    fn setup_draw(self: &Rc<Self>) {
        let state = self.state.clone();
        let static_cache = self.static_cache.clone();
        self.drawing_area.set_draw_func(move |area, cr, width, height| {
            let st = state.borrow();
            let w = width as f64;
            let h = height as f64;
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let scale = area.scale_factor().max(1);
            let palette = CinemaPalette::for_preset(st.preset);
            let mut cache_ref = static_cache.borrow_mut();
            draw_timeline_cairo(cr, w, h, scale, &st, &palette, &mut cache_ref);
        });
    }
}

fn preview_cache_key(img: &DecodedImage, uv: NormalizedRect) -> (usize, usize, usize) {
    let ptr = Arc::as_ptr(&img.rgba) as usize;
    let bx = (uv.min_x * 1000.0).round() as usize;
    let by = (uv.min_y * 1000.0).round() as usize;
    (ptr, bx, by)
}

pub fn time_at_x(x: f64, width: f64, duration_secs: f64) -> f64 {
    if width <= 0.0 || duration_secs <= 0.0 {
        return 0.0;
    }
    ((x / width).clamp(0.0, 1.0)) * duration_secs
}

/// Computes a safe scrub timestamp clamped just inside `duration_secs` so dragging to the far
/// right edge does not prematurely trigger EOF auto-advance.
pub fn safe_scrub_target(x: f64, width: f64, duration_secs: f64) -> f64 {
    let raw = time_at_x(x, width, duration_secs);
    if duration_secs > 0.3 {
        raw.min((duration_secs - 0.1).max(0.0))
    } else {
        raw
    }
}

/// Maps normalized haptic velocity `0.0..=1.0` to a smooth thermal heatmap color.
pub fn heatmap_rgb(intensity: f32) -> (f64, f64, f64) {
    let v = intensity.clamp(0.0, 1.0) as f64;
    if v < 0.4 {
        let t = v / 0.4;
        (0.16 + 0.12 * t, 0.45 + 0.30 * t, 0.90 - 0.15 * t)
    } else if v < 0.75 {
        let t = (v - 0.4) / 0.35;
        (0.28 + 0.68 * t, 0.75 - 0.25 * t, 0.75 - 0.45 * t)
    } else {
        let t = (v - 0.75) / 0.25;
        (0.96, 0.50 - 0.28 * t, 0.30 - 0.10 * t)
    }
}

impl CachedTimelineStatic {
    fn matches(&self, width_px: i32, height_px: i32, scale: i32, st: &TimelineRenderData) -> bool {
        self.width_px == width_px
            && self.height_px == height_px
            && self.scale == scale
            && self.preset == st.preset
            && Arc::ptr_eq(&self.heatmap, &st.heatmap)
            && Arc::ptr_eq(&self.curve_points, &st.curve_points)
    }
}

struct TimelineGeometry {
    w: f64,
    track_top: f64,
    track_h: f64,
    bar_y: f64,
}

impl TimelineGeometry {
    fn new(w: f64, h: f64) -> Self {
        Self {
            w,
            track_top: 4.0,
            track_h: (h - 14.0).max(10.0),
            bar_y: h - 7.0,
        }
    }
}

fn render_static_layers(
    cr: &cairo::Context,
    geom: &TimelineGeometry,
    heatmap: &[f32],
    curve_points: &[f32],
    palette: &CinemaPalette,
) {
    // 1. Velocity heatmap strip right above the scrub bar
    if !heatmap.is_empty() {
        let n = heatmap.len();
        let seg_w = geom.w / n as f64;
        for (i, &val) in heatmap.iter().enumerate() {
            let intensity = val.clamp(0.0, 1.0);
            if intensity < 0.02 {
                continue;
            }
            let (r, g, b) = heatmap_rgb(intensity);
            cr.set_source_rgba(r, g, b, 0.16 + 0.52 * (intensity as f64));
            let bar_height = 2.0 + (geom.track_h * 0.55) * (intensity as f64);
            cr.rectangle(
                i as f64 * seg_w,
                geom.bar_y - bar_height,
                (seg_w + 0.6).max(1.0),
                bar_height,
            );
            let _ = cr.fill();
        }
    }

    // 2. Funscript stroke spline overlay
    if curve_points.len() >= 2 {
        let n = curve_points.len();
        let step_px = 2.0;
        let samples = ((geom.w / step_px).ceil() as usize).max(2);

        cr.new_path();
        for s in 0..=samples {
            let frac = s as f64 / samples as f64;
            let idx_f = frac * (n - 1) as f64;
            let idx0 = (idx_f.floor() as usize).min(n - 1);
            let idx1 = (idx0 + 1).min(n - 1);
            let t = idx_f - idx0 as f64;
            let pos01 = ((curve_points[idx0] as f64) * (1.0 - t)
                + (curve_points[idx1] as f64) * t)
                .clamp(0.0, 1.0);
            let px = frac * geom.w;
            let py = geom.track_top + (1.0 - pos01) * (geom.track_h - 4.0);
            if s == 0 {
                cr.move_to(px, py);
            } else {
                cr.line_to(px, py);
            }
        }
        // Subtle halo shadow for contrast over heatmap
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
        cr.set_line_width(3.2);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke_preserve();

        let (er, eg, eb) = palette.edge_rose;
        cr.set_source_rgba(er, eg, eb, 0.90);
        cr.set_line_width(1.6);
        let _ = cr.stroke();
    }
}

fn ensure_static_cache<'a>(
    cache: &'a mut Option<CachedTimelineStatic>,
    w: f64,
    h: f64,
    scale: i32,
    st: &TimelineRenderData,
    palette: &CinemaPalette,
) -> Option<&'a cairo::ImageSurface> {
    if st.heatmap.is_empty() && st.curve_points.len() < 2 {
        *cache = None;
        return None;
    }

    let scale = scale.max(1);
    let w_px = (w.round().max(1.0) as i32) * scale;
    let h_px = (h.round().max(1.0) as i32) * scale;
    let needs_rebuild = !cache
        .as_ref()
        .is_some_and(|c| c.matches(w_px, h_px, scale, st));

    if needs_rebuild {
        let Ok(surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, w_px, h_px) else {
            return None;
        };
        surface.set_device_scale(scale as f64, scale as f64);
        let Ok(ctx) = cairo::Context::new(&surface) else {
            return None;
        };
        let geom = TimelineGeometry::new(w, h);
        render_static_layers(
            &ctx,
            &geom,
            &st.heatmap,
            &st.curve_points,
            palette,
        );
        surface.flush();
        *cache = Some(CachedTimelineStatic {
            width_px: w_px,
            height_px: h_px,
            scale,
            preset: st.preset,
            heatmap: Arc::clone(&st.heatmap),
            curve_points: Arc::clone(&st.curve_points),
            surface,
        });
    }

    cache.as_ref().map(|c| &c.surface)
}

fn resolve_effective_position(scrub_hold: &mut Option<(f64, Instant)>, pos_secs: f64) -> f64 {
    if let Some((held_target, started_at)) = *scrub_hold {
        if (pos_secs - held_target).abs() < 0.75 || started_at.elapsed() >= Duration::from_millis(350) {
            *scrub_hold = None;
            pos_secs
        } else {
            held_target
        }
    } else {
        pos_secs
    }
}

fn draw_timeline_cairo(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    scale: i32,
    st: &TimelineRenderData,
    palette: &CinemaPalette,
    static_cache: &mut Option<CachedTimelineStatic>,
) {
    let dur = st.duration_secs;
    let display_pos = st.scrub_pos_secs.unwrap_or(st.pos_secs);
    let progress = if dur > 0.0 {
        (display_pos / dur).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let geom = TimelineGeometry::new(w, h);
    let track_top = geom.track_top;
    let bar_y = geom.bar_y;
    let bar_h = if st.is_dragging {
        5.5
    } else if st.hover_frac.is_some() {
        5.0
    } else {
        3.5
    };

    if !st.heatmap.is_empty() || st.curve_points.len() >= 2 {
        if let Some(surface) = ensure_static_cache(static_cache, w, h, scale, st, palette) {
            let _ = cr.set_source_surface(surface, 0.0, 0.0);
            let _ = cr.paint();
        } else {
            render_static_layers(
                cr,
                &geom,
                &st.heatmap,
                &st.curve_points,
                palette,
            );
        }
    }

    // 3. Base trough + played progress track
    let (tr, tg, tb, ta) = palette.track_base;
    cr.set_source_rgba(tr, tg, tb, ta);
    rounded_rect(cr, 0.0, bar_y - bar_h * 0.5, w, bar_h, bar_h * 0.5);
    let _ = cr.fill();

    let (ar, ag, ab) = palette.accent_blue;
    let play_x = progress * w;
    if play_x > 0.5 {
        cr.set_source_rgba(ar, ag, ab, 0.96);
        rounded_rect(cr, 0.0, bar_y - bar_h * 0.5, play_x, bar_h, bar_h * 0.5);
        let _ = cr.fill();
    }

    // 4. Hover hairline
    if let Some(hfrac) = st.hover_frac {
        let hx = hfrac * w;
        cr.set_source_rgba(1.0, 1.0, 1.0, if st.is_dragging { 0.65 } else { 0.45 });
        cr.set_line_width(1.2);
        cr.move_to(hx, track_top);
        cr.line_to(hx, bar_y + 3.0);
        let _ = cr.stroke();
    }

    // 5. Playhead stem + thumb dot
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.set_line_width(1.8);
    cr.move_to(play_x, track_top);
    cr.line_to(play_x, bar_y);
    let _ = cr.stroke();

    let radius = if st.is_dragging {
        7.0
    } else if st.hover_frac.is_some() {
        5.5
    } else {
        4.2
    };
    cr.set_source_rgba(ar, ag, ab, if st.is_dragging { 0.48 } else { 0.36 });
    cr.arc(
        play_x,
        bar_y,
        radius + if st.is_dragging { 4.0 } else { 3.0 },
        0.0,
        std::f64::consts::TAU,
    );
    let _ = cr.fill();

    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.arc(play_x, bar_y, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let pi2 = std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi2);
    cr.arc(x + r, y + h - r, r, pi2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * pi2);
    cr.close_path();
}

/// Formats seconds into `m:ss` or `h:mm:ss`.
pub fn format_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Formats milliseconds into `m:ss` or `h:mm:ss` for millisecond telemetry.
#[allow(dead_code)]
pub fn format_time_ms(ms: i64) -> String {
    format_time((ms.max(0) as f64) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_time_formatting() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(65.9), "1:05");
        assert_eq!(format_time(3661.0), "1:01:01");
        assert_eq!(format_time_ms(125_000), "2:05");
    }

    #[test]
    fn test_time_at_x_clamps() {
        assert_eq!(time_at_x(-10.0, 200.0, 100.0), 0.0);
        assert_eq!(time_at_x(50.0, 200.0, 100.0), 25.0);
        assert_eq!(time_at_x(300.0, 200.0, 100.0), 100.0);
        assert_eq!(time_at_x(10.0, 0.0, 100.0), 0.0);
    }

    #[test]
    fn test_safe_scrub_target_guards_right_edge_eof() {
        assert_eq!(safe_scrub_target(-10.0, 200.0, 100.0), 0.0);
        assert_eq!(safe_scrub_target(100.0, 200.0, 100.0), 50.0);
        assert!((safe_scrub_target(200.0, 200.0, 100.0) - 99.9).abs() < 1e-6);
        assert!((safe_scrub_target(250.0, 200.0, 100.0) - 99.9).abs() < 1e-6);
        assert_eq!(safe_scrub_target(200.0, 200.0, 0.2), 0.2);
    }

    #[test]
    fn test_static_timeline_surface_cache_reuses_and_invalidates() {
        let heatmap = Arc::new(vec![0.1, 0.5, 0.9]);
        let curve = Arc::new(vec![0.0, 0.5, 1.0]);
        let mut st = TimelineRenderData {
            duration_secs: 60.0,
            pos_secs: 10.0,
            heatmap: Arc::clone(&heatmap),
            curve_points: Arc::clone(&curve),
            preset: ThemePreset::MidnightDark,
            ..Default::default()
        };
        let mut cache = None;
        let palette = CinemaPalette::for_preset(st.preset);

        let ptr1 = {
            let s1 = ensure_static_cache(&mut cache, 400.0, 38.0, 2, &st, &palette)
                .expect("static surface should render");
            s1.to_raw_none() as usize
        };

        // Playhead movement only -> reuses exact same offscreen surface
        st.pos_secs = 22.0;
        let ptr2 = {
            let s2 = ensure_static_cache(&mut cache, 400.0, 38.0, 2, &st, &palette)
                .expect("static surface should be reused");
            s2.to_raw_none() as usize
        };
        assert_eq!(ptr1, ptr2);

        // Theme or curve change -> rebuilds surface
        st.preset = ThemePreset::HighContrast;
        let ptr3 = {
            let s3 = ensure_static_cache(&mut cache, 400.0, 38.0, 2, &st, &CinemaPalette::for_preset(st.preset))
                .expect("static surface should rebuild on theme change");
            s3.to_raw_none() as usize
        };
        assert_ne!(ptr1, ptr3);
    }

    #[test]
    fn test_heatmap_rgb_bounds() {
        for v in [-0.5_f32, 0.0, 0.3, 0.6, 1.0, 1.5] {
            let (r, g, b) = heatmap_rgb(v);
            assert!((0.0..=1.0).contains(&r));
            assert!((0.0..=1.0).contains(&g));
            assert!((0.0..=1.0).contains(&b));
        }
    }

    #[test]
    fn test_scrub_hold_prevents_stale_snapback_then_releases() {
        let mut hold = Some((45.0, Instant::now()));
        // Stale MPV position still at old timestamp -> holds 45.0
        assert_eq!(resolve_effective_position(&mut hold, 12.0), 45.0);
        assert!(hold.is_some());
        // MPV caught up within 0.75s -> releases hold
        assert_eq!(resolve_effective_position(&mut hold, 45.2), 45.2);
        assert!(hold.is_none());

        // Timeout fallback releases stale hold
        let mut expired = Some((45.0, Instant::now() - Duration::from_millis(400)));
        assert_eq!(resolve_effective_position(&mut expired, 12.0), 12.0);
        assert!(expired.is_none());
    }
}
