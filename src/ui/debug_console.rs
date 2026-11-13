use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use parking_lot::RwLock;
use std::cell::RefCell;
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
    pub timestamp: String,
    pub subsystem: LogSubsystem,
    pub level: LogLevel,
    pub message: String,
}

pub struct LogBuffer {
    entries: RwLock<VecDeque<LogEntry>>,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)),
        }
    }

    pub fn push(&self, subsystem: LogSubsystem, level: LogLevel, message: String) {
        let timestamp = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
        let mut entries = self.entries.write();
        if entries.len() >= MAX_LOG_ENTRIES {
            entries.pop_front();
        }
        entries.push_back(LogEntry {
            timestamp,
            subsystem,
            level,
            message,
        });
    }

    pub fn get_entries(&self) -> Vec<LogEntry> {
        self.entries.read().iter().cloned().collect()
    }

    pub fn clear(&self) {
        self.entries.write().clear();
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

    let last_rendered = Rc::new(RefCell::new(String::new()));

    let render_logs = {
        let sub_dd = sub_dropdown.clone();
        let search = search_entry.clone();
        let tv = text_view.clone();
        let last_ref = last_rendered.clone();

        Rc::new(move || {
            let selected_sub = match sub_dd.selected() {
                0 => None,
                idx => LogSubsystem::ALL.get((idx - 1) as usize).copied(),
            };
            let q = search.text().to_string().to_ascii_lowercase();
            let logs = get_log_buffer().get_entries();
            let mut buf_str = String::new();
            for entry in logs {
                if let Some(sub) = selected_sub {
                    if entry.subsystem != sub {
                        continue;
                    }
                }
                if !q.is_empty()
                    && !entry.message.to_ascii_lowercase().contains(&q)
                    && !entry.subsystem.display_name().to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                buf_str.push_str(&format!(
                    "[{}] [{}] [{}] {}\n",
                    entry.timestamp,
                    entry.level.label(),
                    entry.subsystem.display_name(),
                    entry.message
                ));
            }
            if *last_ref.borrow() != buf_str {
                tv.buffer().set_text(&buf_str);
                *last_ref.borrow_mut() = buf_str;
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
        let last_ref = last_rendered.clone();
        let tv_weak = text_view.downgrade();
        copy_btn.connect_clicked(move |_| {
            if let Some(tv) = tv_weak.upgrade() {
                tv.display().clipboard().set_text(&last_ref.borrow());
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
