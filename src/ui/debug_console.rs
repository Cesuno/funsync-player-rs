use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use parking_lot::RwLock;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

pub const MAX_LOG_ENTRIES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSubsystem {
    Intiface,
    Mpv,
    SyncWorker,
    Ui,
    General,
}

impl LogSubsystem {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Intiface => "Intiface",
            Self::Mpv => "MPV",
            Self::SyncWorker => "Sync",
            Self::Ui => "UI",
            Self::General => "General",
        }
    }

    pub const ALL: [Self; 5] = [
        Self::Intiface,
        Self::Mpv,
        Self::SyncWorker,
        Self::Ui,
        Self::General,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Debug,
}

impl LogLevel {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERR",
            Self::Debug => "DEBUG",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub subsystem: LogSubsystem,
    pub level: LogLevel,
    pub message: String,
}

struct LogBufferState {
    entries: VecDeque<LogEntry>,
    next_seq: u64,
    cleared_gen: u64,
}

pub struct LogBuffer {
    state: RwLock<LogBufferState>,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(LogBufferState {
                entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
                next_seq: 0,
                cleared_gen: 0,
            }),
        }
    }

    pub fn push(&self, subsystem: LogSubsystem, level: LogLevel, message: String) {
        let timestamp = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
        let mut state = self.state.write();
        state.next_seq = state.next_seq.saturating_add(1);
        let seq = state.next_seq;
        if state.entries.len() >= MAX_LOG_ENTRIES {
            state.entries.pop_front();
        }
        state.entries.push_back(LogEntry {
            seq,
            timestamp,
            subsystem,
            level,
            message,
        });
    }

    /// Returns new entries since `(last_seq, last_cleared_gen)` along with `(latest_seq, cleared_gen, needs_full_reset)`.
    pub fn get_entries_since(
        &self,
        last_seq: u64,
        last_cleared_gen: u64,
    ) -> (Vec<LogEntry>, u64, u64, bool) {
        let state = self.state.read();
        let dropped_before_last = state
            .entries
            .front()
            .is_some_and(|first| first.seq > last_seq.saturating_add(1));
        if last_seq == 0 || last_cleared_gen != state.cleared_gen || dropped_before_last {
            return (
                state.entries.iter().cloned().collect(),
                state.next_seq,
                state.cleared_gen,
                true,
            );
        }
        if state.next_seq <= last_seq {
            return (Vec::new(), state.next_seq, state.cleared_gen, false);
        }
        let delta: Vec<LogEntry> = state
            .entries
            .iter()
            .filter(|e| e.seq > last_seq)
            .cloned()
            .collect();
        (delta, state.next_seq, state.cleared_gen, false)
    }

    pub fn clear(&self) {
        let mut state = self.state.write();
        state.entries.clear();
        state.cleared_gen = state.cleared_gen.saturating_add(1);
    }
}

fn format_matching_logs(
    logs: &[LogEntry],
    selected_sub: Option<LogSubsystem>,
    query_lower: &str,
    out: &mut String,
) {
    use std::fmt::Write;
    for entry in logs {
        if let Some(sub) = selected_sub {
            if entry.subsystem != sub {
                continue;
            }
        }
        if !query_lower.is_empty()
            && !entry.message.to_ascii_lowercase().contains(query_lower)
            && !entry
                .subsystem
                .display_name()
                .to_ascii_lowercase()
                .contains(query_lower)
        {
            continue;
        }
        let _ = writeln!(
            out,
            "[{}] [{}] [{}] {}",
            entry.timestamp,
            entry.level.label(),
            entry.subsystem.display_name(),
            entry.message
        );
    }
}

static GLOBAL_LOG_BUFFER: OnceLock<LogBuffer> = OnceLock::new();

pub fn get_log_buffer() -> &'static LogBuffer {
    GLOBAL_LOG_BUFFER.get_or_init(LogBuffer::new)
}

pub fn log(subsystem: LogSubsystem, level: LogLevel, msg: impl Into<String>) {
    get_log_buffer().push(subsystem, level, msg.into());
}

/// Presents a native `AdwDialog` Diagnostics & Telemetry Log Console (`F12`).
pub fn present_debug_console(parent: &gtk4::Window) {
    let dialog = adw::Dialog::builder()
        .title("Diagnostics & Telemetry Console")
        .content_width(780)
        .content_height(500)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();

    let copy_btn = gtk4::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy filtered logs to clipboard")
        .build();
    let clear_btn = gtk4::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text("Clear logs")
        .build();
    header.pack_end(&clear_btn);
    header.pack_end(&copy_btn);
    toolbar.add_top_bar(&header);

    let vbox = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .margin_bottom(12)
        .build();

    // Filter controls bar
    let filter_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();

    let mut sub_names = vec!["All Subsystems"];
    for s in LogSubsystem::ALL {
        sub_names.push(s.display_name());
    }
    let sub_dropdown = gtk4::DropDown::from_strings(&sub_names);
    let search_entry = gtk4::SearchEntry::builder()
        .placeholder_text("Filter log messages…")
        .hexpand(true)
        .build();
    filter_bar.append(&sub_dropdown);
    filter_bar.append(&search_entry);
    vbox.append(&filter_bar);

    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .build();
    let text_view = gtk4::TextView::builder()
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    text_view.add_css_class("card");
    scroll.set_child(Some(&text_view));
    vbox.append(&scroll);

    toolbar.set_content(Some(&vbox));
    dialog.set_child(Some(&toolbar));

    let last_seq = Rc::new(Cell::new(0u64));
    let last_gen = Rc::new(Cell::new(u64::MAX));
    let last_filter: Rc<RefCell<(u32, String)>> = Rc::new(RefCell::new((u32::MAX, String::new())));

    let render_logs = {
        let sub_dd = sub_dropdown.clone();
        let search = search_entry.clone();
        let tv = text_view.clone();
        let scroll_ref = scroll.clone();
        let seq_ref = last_seq.clone();
        let gen_ref = last_gen.clone();
        let filter_ref = last_filter.clone();

        Rc::new(move || {
            let sub_idx = sub_dd.selected();
            let selected_sub = match sub_idx {
                0 => None,
                idx => LogSubsystem::ALL.get((idx - 1) as usize).copied(),
            };
            let q = search.text().to_string().to_ascii_lowercase();
            let filter_changed = {
                let mut f = filter_ref.borrow_mut();
                if f.0 != sub_idx || f.1 != q {
                    *f = (sub_idx, q.clone());
                    true
                } else {
                    false
                }
            };

            let (entries, newest_seq, cur_gen, needs_reset) = if filter_changed {
                get_log_buffer().get_entries_since(0, u64::MAX)
            } else {
                get_log_buffer().get_entries_since(seq_ref.get(), gen_ref.get())
            };

            if !needs_reset && entries.is_empty() {
                return;
            }
            seq_ref.set(newest_seq);
            gen_ref.set(cur_gen);

            let adj = scroll_ref.vadjustment();
            let was_at_bottom = adj.upper() <= adj.page_size()
                || (adj.value() + adj.page_size() >= adj.upper() - 24.0);

            let mut chunk = String::new();
            format_matching_logs(&entries, selected_sub, &q, &mut chunk);

            let buf = tv.buffer();
            let mut changed = false;
            if needs_reset {
                buf.set_text(&chunk);
                changed = true;
            } else if !chunk.is_empty() {
                let mut end = buf.end_iter();
                buf.insert(&mut end, &chunk);
                changed = true;
            }

            if changed && was_at_bottom {
                let adj_idle = adj.clone();
                glib::idle_add_local_once(move || {
                    adj_idle.set_value((adj_idle.upper() - adj_idle.page_size()).max(0.0));
                });
            }
        })
    };

    render_logs();

    {
        let r = render_logs.clone();
        sub_dropdown.connect_selected_notify(move |_| r());
    }
    {
        let r = render_logs.clone();
        search_entry.connect_search_changed(move |_| r());
    }
    {
        let r = render_logs.clone();
        clear_btn.connect_clicked(move |_| {
            get_log_buffer().clear();
            r();
        });
    }
    {
        let tv_weak = text_view.downgrade();
        copy_btn.connect_clicked(move |_| {
            if let Some(tv) = tv_weak.upgrade() {
                let buf = tv.buffer();
                let start = buf.start_iter();
                let end = buf.end_iter();
                let text = buf.text(&start, &end, false);
                tv.display().clipboard().set_text(&text);
            }
        });
    }

    let dlg_weak = dialog.downgrade();
    let r_tick = render_logs;
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let Some(dlg) = dlg_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !dlg.is_visible() {
            return glib::ControlFlow::Break;
        }
        r_tick();
        glib::ControlFlow::Continue
    });

    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_log_buffer_incremental_seq_and_clear() {
        let buf = LogBuffer::new();
        buf.push(LogSubsystem::Ui, LogLevel::Info, "first".into());
        buf.push(LogSubsystem::Mpv, LogLevel::Warn, "second".into());

        let (all, seq1, gen1, reset1) = buf.get_entries_since(0, u64::MAX);
        assert!(reset1);
        assert_eq!(all.len(), 2);
        assert_eq!(seq1, 2);

        let (empty, seq_same, _, reset_same) = buf.get_entries_since(seq1, gen1);
        assert!(!reset_same);
        assert!(empty.is_empty());
        assert_eq!(seq_same, 2);

        buf.push(LogSubsystem::SyncWorker, LogLevel::Error, "third".into());
        let (delta, seq2, gen2, reset2) = buf.get_entries_since(seq1, gen1);
        assert!(!reset2);
        assert_eq!(gen2, gen1);
        assert_eq!(seq2, 3);
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].message, "third");

        buf.clear();
        let (after_clear, _, gen3, reset3) = buf.get_entries_since(seq2, gen2);
        assert!(reset3);
        assert_ne!(gen3, gen2);
        assert!(after_clear.is_empty());
    }
}
