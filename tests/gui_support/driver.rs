use super::display::HeadlessDisplayGuard;
use funsync_player_rs::ui::app::FunsyncWindow;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

pub struct GuiDriver<'a> {
    pub win: Rc<FunsyncWindow>,
    pub display: &'a HeadlessDisplayGuard,
    pub window_id: String,
}

impl<'a> GuiDriver<'a> {
    pub fn attach(win: Rc<FunsyncWindow>, display: &'a HeadlessDisplayGuard) -> Self {
        let mut wid = None;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            pump_once();
            if let Some(id) = display.find_window_id("FunSync Player") {
                wid = Some(id);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let window_id = wid.expect("FunSync Player X11 window did not appear");
        display.focus_window(&window_id);
        let driver = Self {
            win,
            display,
            window_id,
        };
        driver.pump_ms(180);
        driver
    }

    pub fn pump_ms(&self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            pump_once();
            thread::sleep(Duration::from_millis(8));
        }
        pump_once();
    }

    pub fn pump_until<F>(&self, timeout: Duration, desc: &str, mut pred: F)
    where
        F: FnMut() -> bool,
    {
        let start = Instant::now();
        while start.elapsed() < timeout {
            pump_once();
            if pred() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("Timed out after {:?} waiting for: {desc}", timeout);
    }

    pub fn focus_main_window(&self) {
        self.display.focus_window(&self.window_id);
        self.pump_ms(60);
    }

    pub fn widget_point_in_surface<W: IsA<gtk4::Widget>>(
        &self,
        widget: &W,
        frac_x: f64,
        frac_y: f64,
    ) -> (i32, i32) {
        let w = widget.width().max(1) as f64;
        let h = widget.height().max(1) as f64;
        let lx = (w * frac_x.clamp(0.02, 0.98)) as f32;
        let ly = (h * frac_y.clamp(0.02, 0.98)) as f32;
        let win_pt = widget
            .compute_point(self.win.window(), &gtk4::graphene::Point::new(lx, ly))
            .expect("widget compute_point to main window");
        let (tx, ty) = self.win.window().surface_transform();
        let x = (win_pt.x() as f64 + tx).round() as i32;
        let y = (win_pt.y() as f64 + ty).round() as i32;
        (x.max(1), y.max(1))
    }

    pub fn click_widget<W: IsA<gtk4::Widget>>(&self, widget: &W, button: u8) {
        let (x, y) = self.widget_point_in_surface(widget, 0.5, 0.5);
        self.display.click_at(&self.window_id, x, y, button);
        self.pump_ms(60);
    }

    pub fn double_click_widget<W: IsA<gtk4::Widget>>(&self, widget: &W) {
        let (x, y) = self.widget_point_in_surface(widget, 0.5, 0.5);
        self.display.double_click_at(&self.window_id, x, y);
        self.pump_ms(120);
    }

    pub fn move_over_widget<W: IsA<gtk4::Widget>>(&self, widget: &W, frac_x: f64, frac_y: f64) {
        let (x, y) = self.widget_point_in_surface(widget, frac_x, frac_y);
        self.display.move_pointer(&self.window_id, x, y);
        self.pump_ms(80);
    }

    pub fn drag_widget_horizontal<W: IsA<gtk4::Widget>>(
        &self,
        widget: &W,
        start_frac: f64,
        end_frac: f64,
    ) {
        let (x1, y1) = self.widget_point_in_surface(widget, start_frac, 0.5);
        let (x2, y2) = self.widget_point_in_surface(widget, end_frac, 0.5);
        self.display.drag_between(&self.window_id, x1, y1, x2, y2);
        self.pump_ms(100);
    }

    pub fn scroll_widget<W: IsA<gtk4::Widget>>(&self, widget: &W, up: bool, steps: u32) {
        let (x, y) = self.widget_point_in_surface(widget, 0.5, 0.5);
        let btn = if up { 4 } else { 5 };
        self.display.scroll_at(&self.window_id, x, y, btn, steps);
        self.pump_ms(80);
    }

    pub fn send_key(&self, keysym: &str) {
        self.display.send_key(&self.window_id, keysym);
        self.pump_ms(80);
    }

    pub fn key_down(&self, keysym: &str) {
        self.display.key_down(&self.window_id, keysym);
        self.pump_ms(80);
    }

    pub fn key_up(&self, keysym: &str) {
        self.display.key_up(&self.window_id, keysym);
        self.pump_ms(80);
    }

    pub fn visible_dialog(&self) -> Option<adw::Dialog> {
        self.win.window().visible_dialog()
    }
}

pub fn pump_once() {
    let ctx = glib::MainContext::default();
    while ctx.iteration(false) {}
}

pub fn collect_widgets<T: IsA<gtk4::Widget>>(root: &impl IsA<gtk4::Widget>) -> Vec<T> {
    let mut out = Vec::new();
    collect_recursive(root.upcast_ref(), &mut out);
    out
}

fn collect_recursive<T: IsA<gtk4::Widget>>(node: &gtk4::Widget, out: &mut Vec<T>) {
    if let Ok(typed) = node.clone().downcast::<T>() {
        out.push(typed);
    }
    let mut child = node.first_child();
    while let Some(c) = child {
        collect_recursive(&c, out);
        child = c.next_sibling();
    }
}

pub fn widget_contains_text(root: &impl IsA<gtk4::Widget>, needle: &str) -> bool {
    for lbl in collect_widgets::<gtk4::Label>(root) {
        if lbl.text().contains(needle) {
            return true;
        }
    }
    false
}

pub fn find_button_with_label(
    root: &impl IsA<gtk4::Widget>,
    needle: &str,
) -> Option<gtk4::Button> {
    collect_widgets::<gtk4::Button>(root)
        .into_iter()
        .find(|b| {
            b.label().is_some_and(|l| l.contains(needle)) || widget_contains_text(b, needle)
        })
}

pub fn find_widget_with_text<T: IsA<gtk4::Widget>>(
    root: &impl IsA<gtk4::Widget>,
    needle: &str,
) -> Option<T> {
    collect_widgets::<T>(root)
        .into_iter()
        .find(|w| widget_contains_text(w, needle))
}

pub fn find_popover_with_text(
    root: &impl IsA<gtk4::Widget>,
    needle: &str,
) -> Option<gtk4::Popover> {
    collect_widgets::<gtk4::Popover>(root)
        .into_iter()
        .find(|p| p.is_visible() && widget_contains_text(p, needle))
}
