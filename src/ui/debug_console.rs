use parking_lot::RwLock;
use std::collections::VecDeque;
use std::sync::OnceLock;
use egui::{Color32, RichText, ScrollArea, Vec2};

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

    pub fn color(&self) -> Color32 {
        match self {
            Self::Intiface => Color32::from_rgb(168, 85, 247),   // Neon Violet
            Self::Mpv => Color32::from_rgb(0, 240, 255),         // Cyan
            Self::SyncWorker => Color32::from_rgb(52, 211, 153), // Emerald
            Self::Ui => Color32::from_rgb(245, 158, 11),         // Amber
            Self::General => Color32::from_rgb(148, 163, 184),   // Slate
        }
    }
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

    pub fn color(&self) -> Color32 {
        match self {
            Self::Info => Color32::from_rgb(226, 232, 240),
            Self::Warn => Color32::from_rgb(245, 158, 11),
            Self::Error => Color32::from_rgb(244, 63, 94),
            Self::Debug => Color32::from_rgb(148, 163, 184),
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

pub struct DebugConsoleState {
    pub filter_subsystem: Option<LogSubsystem>,
    pub search_query: String,
    pub auto_scroll: bool,
}

impl Default for DebugConsoleState {
    fn default() -> Self {
        Self {
            filter_subsystem: None,
            search_query: String::new(),
            auto_scroll: true,
        }
    }
}

impl DebugConsoleState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn render(&mut self, ctx: &egui::Context, open: &mut bool) {
        if !*open {
            return;
        }

        let mut is_open = *open;
        egui::Window::new("🛠️ Diagnostics & Telemetry Log Console (F12)")
            .open(&mut is_open)
            .default_size(Vec2::new(760.0, 420.0))
            .min_size(Vec2::new(450.0, 250.0))
            .resizable(true)
            .show(ctx, |ui| {
                // Header Bar: Subsystem filters, search, copy all, clear
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter:").strong());

                    if ui.selectable_label(self.filter_subsystem.is_none(), "All").clicked() {
                        self.filter_subsystem = None;
                    }
                    for sub in [
                        LogSubsystem::Intiface,
                        LogSubsystem::Mpv,
                        LogSubsystem::SyncWorker,
                        LogSubsystem::Ui,
                    ] {
                        let is_sel = self.filter_subsystem == Some(sub);
                        let pill = ui.selectable_label(is_sel, sub.display_name());
                        if pill.clicked() {
                            self.filter_subsystem = if is_sel { None } else { Some(sub) };
                        }
                    }

                    ui.separator();
                    ui.add_sized([130.0, 20.0], egui::TextEdit::singleline(&mut self.search_query).hint_text("🔍 Search..."));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("🗑 Clear").on_hover_text("Clear all logs").clicked() {
                            get_log_buffer().clear();
                        }

                        let logs = get_log_buffer().get_entries();
                        let filtered: Vec<_> = logs
                            .into_iter()
                            .filter(|e| {
                                if let Some(sub) = self.filter_subsystem {
                                    if e.subsystem != sub {
                                        return false;
                                    }
                                }
                                if !self.search_query.is_empty() {
                                    let q = self.search_query.to_lowercase();
                                    return e.message.to_lowercase().contains(&q)
                                        || e.subsystem.display_name().to_lowercase().contains(&q);
                                }
                                true
                            })
                            .collect();

                        if ui.button("📋 Copy All").on_hover_text("Copy filtered logs to clipboard").clicked() {
                            let text = filtered
                                .iter()
                                .map(|e| format!("[{}] [{}] [{}] {}", e.timestamp, e.subsystem.display_name(), e.level.label(), e.message))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.output_mut(|o| o.copied_text = text);
                        }

                        ui.checkbox(&mut self.auto_scroll, "Auto-scroll");
                    });
                });

                ui.separator();

                // Log Output Table
                let logs = get_log_buffer().get_entries();
                let filtered: Vec<_> = logs
                    .into_iter()
                    .filter(|e| {
                        if let Some(sub) = self.filter_subsystem {
                            if e.subsystem != sub {
                                return false;
                            }
                        }
                        if !self.search_query.is_empty() {
                            let q = self.search_query.to_lowercase();
                            return e.message.to_lowercase().contains(&q)
                                || e.subsystem.display_name().to_lowercase().contains(&q);
                        }
                        true
                    })
                    .collect();

                let scroll = ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .stick_to_bottom(self.auto_scroll);

                scroll.show(ui, |ui| {
                    if filtered.is_empty() {
                        ui.add_space(20.0);
                        ui.centered_and_justified(|ui| {
                            ui.label(RichText::new("No log entries match the current filter.").color(Color32::from_rgb(148, 163, 184)));
                        });
                    } else {
                        for e in filtered {
                            ui.horizontal(|ui| {
                                // Timestamp
                                ui.label(RichText::new(&e.timestamp).monospace().size(11.0).color(Color32::from_rgb(100, 116, 139)));

                                // Subsystem badge
                                let sub_col = e.subsystem.color();
                                ui.label(RichText::new(format!("[{}]", e.subsystem.display_name())).monospace().size(11.0).color(sub_col).strong());

                                // Level
                                let lvl_col = e.level.color();
                                ui.label(RichText::new(e.level.label()).monospace().size(11.0).color(lvl_col));

                                // Message
                                ui.label(RichText::new(&e.message).monospace().size(11.5).color(Color32::from_rgb(226, 232, 240)));
                            });
                        }
                    }
                });
            });

        *open = is_open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_log_buffer_bounded_capacity() {
        let buffer = LogBuffer::new();
        for i in 0..600 {
            buffer.push(LogSubsystem::Intiface, LogLevel::Info, format!("Message #{i}"));
        }
        let entries = buffer.get_entries();
        assert_eq!(entries.len(), MAX_LOG_ENTRIES);
        assert_eq!(entries.first().unwrap().message, "Message #100");
        assert_eq!(entries.last().unwrap().message, "Message #599");
    }

    #[test]
    fn test_log_buffer_filtering_and_clear() {
        let buffer = LogBuffer::new();
        buffer.push(LogSubsystem::Intiface, LogLevel::Info, "Intiface connected".into());
        buffer.push(LogSubsystem::Mpv, LogLevel::Warn, "MPV dropped frame".into());
        buffer.push(LogSubsystem::SyncWorker, LogLevel::Error, "Sync drift".into());

        let entries = buffer.get_entries();
        assert_eq!(entries.len(), 3);

        buffer.clear();
        assert!(buffer.get_entries().is_empty());
    }
}
