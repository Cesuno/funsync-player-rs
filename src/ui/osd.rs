use std::time::{Duration, Instant};

const POINTER_MOVE_THRESHOLD_PX: f64 = 1.5;
const POST_HIDE_SYNTHETIC_GRACE: Duration = Duration::from_millis(500);

/// Evaluated OSD chrome and pointer cursor visibility state for the video stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsdVisibility {
    pub show_chrome: bool,
    pub hide_cursor: bool,
}

/// Manages player OSD auto-hide activity, pointer hover keep-alive, and transient HUD pills.
pub struct OsdController {
    pub last_activity: Instant,
    pub pointer_in_viewport: bool,
    pub osd_hovered: bool,
    pub is_interacting: bool,
    pub auto_hide_secs: f32,
    last_pointer_pos: Option<(f64, f64)>,
    last_hidden_transition: Option<Instant>,
    last_leave_at: Option<Instant>,
    was_chrome_visible: bool,
    hud_pill: Option<(String, Instant, Duration)>,
}

impl Default for OsdController {
    fn default() -> Self {
        Self {
            last_activity: Instant::now(),
            pointer_in_viewport: false,
            osd_hovered: false,
            is_interacting: false,
            auto_hide_secs: 2.0,
            last_pointer_pos: None,
            last_hidden_transition: None,
            last_leave_at: None,
            was_chrome_visible: true,
            hud_pill: None,
        }
    }
}

impl OsdController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_auto_hide(mut self, auto_hide_secs: f32) -> Self {
        self.auto_hide_secs = auto_hide_secs;
        self
    }

    /// Marks user pointer or keyboard interaction so the OSD wakes immediately.
    pub fn record_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    fn moved_beyond_threshold(&self, x: f64, y: f64) -> bool {
        match self.last_pointer_pos {
            Some((lx, ly)) => {
                (x - lx).abs() > POINTER_MOVE_THRESHOLD_PX
                    || (y - ly).abs() > POINTER_MOVE_THRESHOLD_PX
            }
            None => true,
        }
    }

    /// Handles pointer entering the video stage, ignoring synthetic GTK4 crossing events at the
    /// same coordinates while already inside or right after hiding the OSD/cursor.
    pub fn on_viewport_enter(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            self.pointer_in_viewport = true;
            return;
        }
        let moved = self.moved_beyond_threshold(x, y);
        let synthetic_while_inside = self.pointer_in_viewport && !moved;
        let synthetic_post_hide = !moved
            && self.last_hidden_transition.is_some_and(|hidden_at| {
                hidden_at.elapsed() < POST_HIDE_SYNTHETIC_GRACE
                    && self.last_leave_at.is_some_and(|left_at| left_at >= hidden_at)
            });

        self.pointer_in_viewport = true;
        self.last_pointer_pos = Some((x, y));

        if !synthetic_while_inside && !synthetic_post_hide {
            self.record_activity();
        }
    }

    /// Handles pointer motion on the video stage, waking the OSD only when the cursor actually
    /// moves beyond the jitter/synthetic-event deadband.
    pub fn on_viewport_motion(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            self.pointer_in_viewport = true;
            return;
        }
        self.pointer_in_viewport = true;
        if self.moved_beyond_threshold(x, y) {
            self.last_pointer_pos = Some((x, y));
            self.record_activity();
        }
    }

    /// Marks pointer as having left the video stage.
    pub fn on_viewport_leave(&mut self) {
        self.pointer_in_viewport = false;
        self.last_leave_at = Some(Instant::now());
    }

    /// Clears transient pointer/hover state when switching away from the player view.
    pub fn reset_pointer_state(&mut self) {
        self.pointer_in_viewport = false;
        self.osd_hovered = false;
        self.is_interacting = false;
        self.last_pointer_pos = None;
        self.last_hidden_transition = None;
        self.last_leave_at = None;
    }

    /// Tracks transitions into the hidden state to filter GTK4 crossing synthesis during fade-out.
    pub fn note_visibility(&mut self, vis: OsdVisibility) {
        if self.was_chrome_visible && !vis.show_chrome {
            self.last_hidden_transition = Some(Instant::now());
        }
        self.was_chrome_visible = vis.show_chrome;
    }

    /// Shows a short transient HUD pill centered near the top of the video (e.g. `Volume 85%`).
    pub fn show_hud(&mut self, message: impl Into<String>) {
        self.hud_pill = Some((
            message.into(),
            Instant::now(),
            Duration::from_millis(1400),
        ));
    }

    /// Returns active transient HUD text if not yet expired.
    pub fn active_hud_text(&mut self) -> Option<&str> {
        if let Some((_, created, dur)) = &self.hud_pill {
            if created.elapsed() >= *dur {
                self.hud_pill = None;
            }
        }
        self.hud_pill.as_ref().map(|(msg, _, _)| msg.as_str())
    }

    /// Computes whether the floating header/bottom capsule and cursor should be visible.
    pub fn evaluate(&self, is_playing: bool, is_fullscreen: bool) -> OsdVisibility {
        let hide_delay = self.auto_hide_secs.clamp(0.5, 15.0);
        let idle_secs = self.last_activity.elapsed().as_secs_f32();
        let show_chrome =
            !is_playing || self.is_interacting || self.osd_hovered || idle_secs < hide_delay;
        let hide_cursor =
            is_playing && !show_chrome && (is_fullscreen || self.pointer_in_viewport);

        OsdVisibility {
            show_chrome,
            hide_cursor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_osd_always_visible_when_paused() {
        let mut osd = OsdController::new();
        osd.last_activity = Instant::now() - Duration::from_secs(60);
        let vis = osd.evaluate(false, true);
        assert!(vis.show_chrome);
        assert!(!vis.hide_cursor);
    }

    #[test]
    fn test_osd_hides_after_idle_delay_during_playback() {
        let mut osd = OsdController::new();
        osd.auto_hide_secs = 2.0;
        osd.pointer_in_viewport = true;

        // Immediately after activity -> visible
        osd.record_activity();
        assert_eq!(
            osd.evaluate(true, false),
            OsdVisibility {
                show_chrome: true,
                hide_cursor: false,
            }
        );

        // Simulated idle past delay -> hidden + cursor hidden
        osd.last_activity = Instant::now() - Duration::from_secs(5);
        assert_eq!(
            osd.evaluate(true, false),
            OsdVisibility {
                show_chrome: false,
                hide_cursor: true,
            }
        );
    }

    #[test]
    fn test_osd_stays_visible_while_interacting() {
        let mut osd = OsdController::new();
        osd.last_activity = Instant::now() - Duration::from_secs(30);
        osd.is_interacting = true;
        osd.pointer_in_viewport = true;

        let vis = osd.evaluate(true, true);
        assert!(vis.show_chrome);
        assert!(!vis.hide_cursor);
    }

    #[test]
    fn test_osd_stays_visible_while_hovered() {
        let mut osd = OsdController::new();
        osd.last_activity = Instant::now() - Duration::from_secs(30);
        osd.osd_hovered = true;
        osd.pointer_in_viewport = false;

        let vis = osd.evaluate(true, true);
        assert!(vis.show_chrome);
        assert!(!vis.hide_cursor);
    }

    #[test]
    fn test_synthetic_motion_and_enter_at_same_pos_do_not_wake_osd() {
        let mut osd = OsdController::new();
        osd.auto_hide_secs = 2.0;
        osd.on_viewport_enter(400.0, 300.0);
        assert!(osd.pointer_in_viewport);

        // Idle past auto-hide delay
        osd.last_activity = Instant::now() - Duration::from_secs(5);

        // Synthetic motion with zero / sub-threshold delta must not wake OSD
        osd.on_viewport_motion(400.0, 300.0);
        osd.on_viewport_motion(401.0, 301.0);
        let vis = osd.evaluate(true, false);
        assert_eq!(
            vis,
            OsdVisibility {
                show_chrome: false,
                hide_cursor: true,
            }
        );
        osd.note_visibility(vis);

        // Synthetic enter while still inside or crossing right after hide must not wake OSD
        osd.on_viewport_enter(400.2, 300.2);
        osd.on_viewport_leave();
        osd.on_viewport_enter(400.2, 300.2);
        assert_eq!(
            osd.evaluate(true, false),
            OsdVisibility {
                show_chrome: false,
                hide_cursor: true,
            }
        );

        // Real pointer movement > 1.5px wakes OSD and reveals cursor
        osd.on_viewport_motion(410.0, 300.0);
        assert_eq!(
            osd.evaluate(true, false),
            OsdVisibility {
                show_chrome: true,
                hide_cursor: false,
            }
        );
    }

    #[test]
    fn test_reenter_from_outside_window_after_hide_wakes_osd() {
        let mut osd = OsdController::new();
        osd.auto_hide_secs = 2.0;
        osd.on_viewport_enter(10.0, 200.0);

        // Pointer leaves window before OSD hides
        osd.on_viewport_leave();
        osd.last_activity = Instant::now() - Duration::from_secs(5);
        let vis = osd.evaluate(true, false);
        assert!(!vis.show_chrome);
        osd.note_visibility(vis);

        // Re-entering even near the previous exit position should wake the OSD
        osd.on_viewport_enter(10.0, 200.0);
        assert!(osd.evaluate(true, false).show_chrome);
    }
}
