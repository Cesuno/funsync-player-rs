use crate::config::{AppConfig, AspectRatioMode, MpvQualityPreset};
use crate::intiface::{ConnectionStatus, DiscoveredDevice, IntifaceState};
use crate::library::MediaItem;
use crate::sync_worker::LivePlaybackMetrics;
use crate::ui::timeline::format_time;
use crate::vibration_mapper::{MotorConfig, VibrationMode};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// Active tab inside the Player right-side slide-over inspector (`AdwOverlaySplitView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightDrawerTab {
    #[default]
    Haptics,
    Picture,
    Queue,
}

impl RightDrawerTab {
    pub fn stack_name(&self) -> &'static str {
        match self {
            Self::Haptics => "haptics",
            Self::Picture => "picture",
            Self::Queue => "queue",
        }
    }
}

/// Actions emitted by [`CalibrationInspector`] back to the main window controller.
#[derive(Debug, Clone)]
pub enum InspectorEvent {
    TogglePanic,
    ToggleOrgasm,
    ScanDevices,
    OpenIntifaceSettings,
    SetGlobalOffset(i64),
    AssignEdgeDevice(Option<u32>),
    AssignGushDevice(Option<u32>),
    SetDeviceEnabled(u32, bool),
    SetDeviceOffset(u32, i64),
    TestPulseDevice(u32),
    TestPulseMotor(u8, u32),
    MotorConfigChanged(usize, MotorConfig),
    SelectFunscript(PathBuf),
    GenerateAiForCurrent,
    SetAspectRatio(AspectRatioMode),
    SetQualityPreset(MpvQualityPreset),
    SetDeband(bool),
    SetBrightness(f64),
    SetContrast(f64),
    SetGamma(f64),
    SetSaturation(f64),
    ResetPicture,
    PlayQueueIndex(usize),
    ToggleShuffle,
    CycleRepeatMode,
    ClearQueue,
    CloseInspector,
}

struct ChannelMeta {
    channel_idx: usize,
    dev_type: u8,
    motor_idx: u32,
    title: &'static str,
    badge_css: &'static str,
}

type InspectorCallback = Rc<RefCell<Option<Box<dyn Fn(InspectorEvent)>>>>;

struct DeviceRowEntry {
    dev_index: u32,
    row: adw::ExpanderRow,
    en_switch: gtk4::Switch,
    offset_spin: adw::SpinRow,
    last_title: String,
    last_sub: String,
}

struct MotorChannelCard {
    row: adw::ExpanderRow,
    enabled_switch: gtk4::Switch,
    mute_btn: gtk4::ToggleButton,
    solo_btn: gtk4::ToggleButton,
    mode_combo: adw::ComboRow,
    floor_spin: adw::SpinRow,
    ceiling_spin: adw::SpinRow,
    gamma_spin: adw::SpinRow,
    offset_spin: adw::SpinRow,
    smoothing_spin: adw::SpinRow,
    prespin_spin: adw::SpinRow,
    smooth_curves_switch: adw::SwitchRow,
    extrema_switch: adw::SwitchRow,
    invert_switch: adw::SwitchRow,
    current_cfg: Rc<RefCell<MotorConfig>>,
}

impl MotorChannelCard {
    fn new(
        meta: ChannelMeta,
        initial: &MotorConfig,
        sync_guard: Rc<Cell<bool>>,
        on_event: InspectorCallback,
    ) -> Self {
        let ChannelMeta {
            channel_idx,
            dev_type,
            motor_idx,
            title,
            badge_css,
        } = meta;
        let current_cfg = Rc::new(RefCell::new(initial.clone()));
        let row = adw::ExpanderRow::builder().title(title).build();
        row.set_subtitle(initial.mode.display_name());

        let dot = gtk4::Label::builder().label("•").build();
        dot.add_css_class(badge_css);
        row.add_prefix(&dot);

        // Quick header controls (Enable / Mute / Solo / Pulse)
        let mute_btn = gtk4::ToggleButton::builder()
            .label("M")
            .tooltip_text("Mute channel")
            .valign(gtk4::Align::Center)
            .active(initial.mute)
            .build();
        mute_btn.add_css_class("flat");
        mute_btn.add_css_class("circular");

        let solo_btn = gtk4::ToggleButton::builder()
            .label("S")
            .tooltip_text("Solo channel")
            .valign(gtk4::Align::Center)
            .active(initial.solo)
            .build();
        solo_btn.add_css_class("flat");
        solo_btn.add_css_class("circular");

        let pulse_btn = gtk4::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Send 350ms test pulse")
            .valign(gtk4::Align::Center)
            .build();
        pulse_btn.add_css_class("flat");
        pulse_btn.add_css_class("circular");

        let enabled_switch = gtk4::Switch::builder()
            .active(initial.enabled)
            .valign(gtk4::Align::Center)
            .tooltip_text("Enable motor output")
            .build();

        row.add_suffix(&mute_btn);
        row.add_suffix(&solo_btn);
        row.add_suffix(&pulse_btn);
        row.add_suffix(&enabled_switch);

        // Mode ComboRow
        let mode_names: Vec<&str> = VibrationMode::ALL.iter().map(|m| m.display_name()).collect();
        let mode_model = gtk4::StringList::new(&mode_names);
        let initial_mode_idx = VibrationMode::ALL
            .iter()
            .position(|m| *m == initial.mode)
            .unwrap_or(0) as u32;
        let mode_combo = adw::ComboRow::builder()
            .title("Mapping Mode")
            .subtitle(initial.mode.description())
            .model(&mode_model)
            .selected(initial_mode_idx)
            .build();
        row.add_row(&mode_combo);

        let floor_spin = adw::SpinRow::with_range(0.0, 95.0, 1.0);
        floor_spin.set_title("Min Floor (%)");
        floor_spin.set_value((initial.floor * 100.0) as f64);
        row.add_row(&floor_spin);

        let ceiling_spin = adw::SpinRow::with_range(5.0, 100.0, 1.0);
        ceiling_spin.set_title("Max Ceiling (%)");
        ceiling_spin.set_value((initial.ceiling * 100.0) as f64);
        row.add_row(&ceiling_spin);

        let gamma_spin = adw::SpinRow::with_range(0.4, 3.0, 0.1);
        gamma_spin.set_digits(2);
        gamma_spin.set_title("Response Gamma");
        gamma_spin.set_value(initial.gamma as f64);
        row.add_row(&gamma_spin);

        let offset_spin = adw::SpinRow::with_range(-300.0, 300.0, 5.0);
        offset_spin.set_title("Channel Latency Offset (ms)");
        offset_spin.set_value(initial.offset_ms as f64);
        row.add_row(&offset_spin);

        let smoothing_spin = adw::SpinRow::with_range(0.0, 400.0, 10.0);
        smoothing_spin.set_title("Glide Smoothing (ms)");
        smoothing_spin.set_value(initial.smoothing_ms as f64);
        row.add_row(&smoothing_spin);

        let prespin_spin = adw::SpinRow::with_range(0.0, 150.0, 5.0);
        prespin_spin.set_title("Rotor Pre-Spin Lead (ms)");
        prespin_spin.set_value(initial.pre_spin_ms as f64);
        row.add_row(&prespin_spin);

        let smooth_curves_switch = adw::SwitchRow::builder()
            .title("Smooth Cosine Curves")
            .active(initial.smooth_curves)
            .build();
        row.add_row(&smooth_curves_switch);

        let extrema_switch = adw::SwitchRow::builder()
            .title("Extrema Sync Scheduling")
            .active(initial.extrema_sync)
            .build();
        row.add_row(&extrema_switch);

        let invert_switch = adw::SwitchRow::builder()
            .title("Invert Position / Stroke")
            .active(initial.inverted)
            .build();
        row.add_row(&invert_switch);

        // Emit helper
        let emit_cfg = {
            let sync_guard = sync_guard.clone();
            let current_cfg = current_cfg.clone();
            let on_event = on_event.clone();
            Rc::new(move |mutate: &dyn Fn(&mut MotorConfig)| {
                if sync_guard.get() {
                    return;
                }
                let updated = {
                    let mut c = current_cfg.borrow_mut();
                    mutate(&mut c);
                    c.clone()
                };
                if let Some(ref cb) = *on_event.borrow() {
                    cb(InspectorEvent::MotorConfigChanged(channel_idx, updated));
                }
            })
        };

        {
            let on_event = on_event.clone();
            pulse_btn.connect_clicked(move |_| {
                if let Some(ref cb) = *on_event.borrow() {
                    cb(InspectorEvent::TestPulseMotor(dev_type, motor_idx));
                }
            });
        }
        {
            let emit = emit_cfg.clone();
            enabled_switch.connect_active_notify(move |sw| {
                let val = sw.is_active();
                emit(&|c| c.enabled = val);
            });
        }
        {
            let emit = emit_cfg.clone();
            mute_btn.connect_toggled(move |btn| {
                let val = btn.is_active();
                emit(&|c| c.mute = val);
            });
        }
        {
            let emit = emit_cfg.clone();
            solo_btn.connect_toggled(move |btn| {
                let val = btn.is_active();
                emit(&|c| c.solo = val);
            });
        }
        {
            let emit = emit_cfg.clone();
            let row_ref = row.clone();
            mode_combo.connect_selected_notify(move |combo| {
                let idx = combo.selected() as usize;
                if let Some(&mode) = VibrationMode::ALL.get(idx) {
                    row_ref.set_subtitle(mode.display_name());
                    combo.set_subtitle(mode.description());
                    emit(&|c| c.mode = mode);
                }
            });
        }
        {
            let emit = emit_cfg.clone();
            let ceil_ref = ceiling_spin.clone();
            let guard_ref = sync_guard.clone();
            floor_spin.connect_value_notify(move |s| {
                if guard_ref.get() {
                    return;
                }
                let max_floor = ((ceil_ref.value() - 5.0).max(0.0)) as f32 / 100.0;
                let v = (s.value() / 100.0) as f32;
                let clamped = v.clamp(0.0, max_floor);
                if (clamped * 100.0 - s.value() as f32).abs() > 0.05 {
                    let prev = guard_ref.replace(true);
                    s.set_value((clamped * 100.0).round() as f64);
                    guard_ref.set(prev);
                }
                emit(&|c| c.floor = clamped);
            });
        }
        {
            let emit = emit_cfg.clone();
            let floor_ref = floor_spin.clone();
            let guard_ref = sync_guard.clone();
            ceiling_spin.connect_value_notify(move |s| {
                if guard_ref.get() {
                    return;
                }
                let min_ceil = ((floor_ref.value() + 5.0).min(100.0)) as f32 / 100.0;
                let v = (s.value() / 100.0) as f32;
                let clamped = v.clamp(min_ceil, 1.0);
                if (clamped * 100.0 - s.value() as f32).abs() > 0.05 {
                    let prev = guard_ref.replace(true);
                    s.set_value((clamped * 100.0).round() as f64);
                    guard_ref.set(prev);
                }
                emit(&|c| c.ceiling = clamped);
            });
        }
        {
            let emit = emit_cfg.clone();
            gamma_spin.connect_value_notify(move |s| {
                let v = s.value() as f32;
                emit(&|c| c.gamma = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            offset_spin.connect_value_notify(move |s| {
                let v = s.value().round() as i64;
                emit(&|c| c.offset_ms = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            smoothing_spin.connect_value_notify(move |s| {
                let v = s.value().round().max(0.0) as u32;
                emit(&|c| c.smoothing_ms = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            prespin_spin.connect_value_notify(move |s| {
                let v = s.value().round().max(0.0) as u32;
                emit(&|c| c.pre_spin_ms = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            smooth_curves_switch.connect_active_notify(move |sw| {
                let v = sw.is_active();
                emit(&|c| c.smooth_curves = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            extrema_switch.connect_active_notify(move |sw| {
                let v = sw.is_active();
                emit(&|c| c.extrema_sync = v);
            });
        }
        {
            let emit = emit_cfg.clone();
            invert_switch.connect_active_notify(move |sw| {
                let v = sw.is_active();
                emit(&|c| c.inverted = v);
            });
        }

        Self {
            row,
            enabled_switch,
            mute_btn,
            solo_btn,
            mode_combo,
            floor_spin,
            ceiling_spin,
            gamma_spin,
            offset_spin,
            smoothing_spin,
            prespin_spin,
            smooth_curves_switch,
            extrema_switch,
            invert_switch,
            current_cfg,
        }
    }

    fn sync_from_config(&self, cfg: &MotorConfig) {
        if *self.current_cfg.borrow() == *cfg {
            return;
        }
        *self.current_cfg.borrow_mut() = cfg.clone();
        self.row.set_subtitle(cfg.mode.display_name());
        if self.enabled_switch.is_active() != cfg.enabled {
            self.enabled_switch.set_active(cfg.enabled);
        }
        if self.mute_btn.is_active() != cfg.mute {
            self.mute_btn.set_active(cfg.mute);
        }
        if self.solo_btn.is_active() != cfg.solo {
            self.solo_btn.set_active(cfg.solo);
        }
        let mode_idx = VibrationMode::ALL
            .iter()
            .position(|m| *m == cfg.mode)
            .unwrap_or(0) as u32;
        if self.mode_combo.selected() != mode_idx {
            self.mode_combo.set_selected(mode_idx);
            self.mode_combo.set_subtitle(cfg.mode.description());
        }
        if (self.floor_spin.value() - (cfg.floor * 100.0) as f64).abs() > 0.1 {
            self.floor_spin.set_value((cfg.floor * 100.0) as f64);
        }
        if (self.ceiling_spin.value() - (cfg.ceiling * 100.0) as f64).abs() > 0.1 {
            self.ceiling_spin.set_value((cfg.ceiling * 100.0) as f64);
        }
        if (self.gamma_spin.value() - cfg.gamma as f64).abs() > 0.01 {
            self.gamma_spin.set_value(cfg.gamma as f64);
        }
        if (self.offset_spin.value() - cfg.offset_ms as f64).abs() > 0.1 {
            self.offset_spin.set_value(cfg.offset_ms as f64);
        }
        if (self.smoothing_spin.value() - cfg.smoothing_ms as f64).abs() > 0.1 {
            self.smoothing_spin.set_value(cfg.smoothing_ms as f64);
        }
        if (self.prespin_spin.value() - cfg.pre_spin_ms as f64).abs() > 0.1 {
            self.prespin_spin.set_value(cfg.pre_spin_ms as f64);
        }
        if self.smooth_curves_switch.is_active() != cfg.smooth_curves {
            self.smooth_curves_switch.set_active(cfg.smooth_curves);
        }
        if self.extrema_switch.is_active() != cfg.extrema_sync {
            self.extrema_switch.set_active(cfg.extrema_sync);
        }
        if self.invert_switch.is_active() != cfg.inverted {
            self.invert_switch.set_active(cfg.inverted);
        }
    }
}

/// Right-hand slide-over inspector (`AdwOverlaySplitView` sidebar) with Haptics, Picture, and Queue tabs.
pub struct CalibrationInspector {
    root: gtk4::Box,
    stack: gtk4::Stack,
    tab_haptics_btn: gtk4::ToggleButton,
    tab_picture_btn: gtk4::ToggleButton,
    tab_queue_btn: gtk4::ToggleButton,
    active_tab: Cell<RightDrawerTab>,
    sync_guard: Rc<Cell<bool>>,
    on_event: InspectorCallback,

    // Haptics page widgets
    orgasm_btn: gtk4::ToggleButton,
    last_orgasm_state: Cell<Option<bool>>,
    panic_btn: gtk4::Button,
    last_panic_state: Cell<Option<bool>>,
    intiface_status_row: adw::ActionRow,
    last_intiface_status: RefCell<(String, String)>,
    edge_assign_combo: adw::ComboRow,
    gush_assign_combo: adw::ComboRow,
    global_offset_spin: adw::SpinRow,
    edge_m1_bar: gtk4::LevelBar,
    edge_m1_pct: gtk4::Label,
    edge_m2_bar: gtk4::LevelBar,
    edge_m2_pct: gtk4::Label,
    gush_m1_bar: gtk4::LevelBar,
    gush_m1_pct: gtk4::Label,
    rhythm_bar: gtk4::LevelBar,
    last_meter_vals: Cell<(i32, i32, i32, i32)>,
    devices_group: adw::PreferencesGroup,
    device_rows: RefCell<Vec<DeviceRowEntry>>,
    empty_device_row: RefCell<Option<adw::ExpanderRow>>,
    last_device_indices: RefCell<Vec<u32>>,
    last_assigns: Cell<(Option<u32>, Option<u32>)>,
    motor_cards: [MotorChannelCard; 3],
    script_combo: adw::ComboRow,
    last_scripts_sig: RefCell<(std::sync::Arc<Vec<PathBuf>>, Option<PathBuf>)>,

    // Picture page widgets
    aspect_combo: adw::ComboRow,
    quality_combo: adw::ComboRow,
    deband_switch: adw::SwitchRow,
    brightness_scale: gtk4::Scale,
    contrast_scale: gtk4::Scale,
    gamma_scale: gtk4::Scale,
    saturation_scale: gtk4::Scale,

    // Queue page widgets
    queue_count_label: gtk4::Label,
    shuffle_btn: gtk4::ToggleButton,
    repeat_btn: gtk4::Button,
    last_repeat_label: Cell<&'static str>,
    queue_list: gtk4::ListBox,
    last_queue_sig: RefCell<(Vec<PathBuf>, Option<usize>)>,
}

impl CalibrationInspector {
    pub fn new(initial_cfg: &AppConfig) -> Rc<Self> {
        let sync_guard = Rc::new(Cell::new(false));
        let on_event: InspectorCallback = Rc::new(RefCell::new(None));

        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(368)
            .vexpand(true)
            .build();
        root.add_css_class("inspector-sidebar");

        // Top segmented header + close button
        let header_bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(10)
            .margin_top(10)
            .margin_bottom(8)
            .build();

        let seg_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .build();
        seg_box.add_css_class("linked");

        let tab_haptics_btn = gtk4::ToggleButton::builder()
            .label("Haptics")
            .active(true)
            .build();
        let tab_picture_btn = gtk4::ToggleButton::builder().label("Picture").build();
        let tab_queue_btn = gtk4::ToggleButton::builder().label("Queue").build();
        tab_picture_btn.set_group(Some(&tab_haptics_btn));
        tab_queue_btn.set_group(Some(&tab_haptics_btn));

        seg_box.append(&tab_haptics_btn);
        seg_box.append(&tab_picture_btn);
        seg_box.append(&tab_queue_btn);

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close Inspector")
            .build();
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");

        header_bar.append(&seg_box);
        header_bar.append(&close_btn);
        root.append(&header_bar);
        root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        let stack = gtk4::Stack::builder()
            .vexpand(true)
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .transition_duration(140)
            .build();

        // ===== PAGE 1: HAPTICS =====
        let haptics_outer = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .build();

        let haptics_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        let haptics_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(16)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(14)
            .build();

        // Intiface Group
        let intiface_group = adw::PreferencesGroup::builder()
            .title("Intiface Connection")
            .build();
        let scan_btn = gtk4::Button::builder()
            .label("Scan")
            .valign(gtk4::Align::Center)
            .build();
        scan_btn.add_css_class("flat");
        let conn_settings_btn = gtk4::Button::builder()
            .icon_name("preferences-system-symbolic")
            .tooltip_text("Configure Intiface server URL")
            .valign(gtk4::Align::Center)
            .build();
        conn_settings_btn.add_css_class("flat");
        let header_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        header_actions.append(&scan_btn);
        header_actions.append(&conn_settings_btn);
        intiface_group.set_header_suffix(Some(&header_actions));

        let intiface_status_row = adw::ActionRow::builder()
            .title("Disconnected")
            .subtitle(gtk4::glib::markup_escape_text(&initial_cfg.intiface_url).as_str())
            .build();
        intiface_group.add(&intiface_status_row);

        let auto_model = gtk4::StringList::new(&["Auto Detect"]);
        let edge_assign_combo = adw::ComboRow::builder()
            .title("Edge 2 Assignment")
            .model(&auto_model)
            .selected(0)
            .build();
        intiface_group.add(&edge_assign_combo);

        let auto_model2 = gtk4::StringList::new(&["Auto Detect"]);
        let gush_assign_combo = adw::ComboRow::builder()
            .title("Gush 2 Assignment")
            .model(&auto_model2)
            .selected(0)
            .build();
        intiface_group.add(&gush_assign_combo);

        let global_offset_spin = adw::SpinRow::with_range(-500.0, 500.0, 10.0);
        global_offset_spin.set_title("Global Sync Offset (ms)");
        global_offset_spin.set_subtitle("Z / C keys adjust by ±10ms");
        global_offset_spin.set_value(initial_cfg.global_offset_ms as f64);
        intiface_group.add(&global_offset_spin);

        haptics_box.append(&intiface_group);

        // Live Level Bars + Rhythm Guide Group
        let meters_group = adw::PreferencesGroup::builder()
            .title("Live Output Telemetry")
            .build();
        let (e1_row, edge_m1_bar, edge_m1_pct) =
            make_level_bar_row("Edge Tip (E1)", "meter-edge", "haptic-edge-label");
        let (e2_row, edge_m2_bar, edge_m2_pct) =
            make_level_bar_row("Edge Base (E2)", "meter-edge", "haptic-edge-label");
        let (g1_row, gush_m1_bar, gush_m1_pct) =
            make_level_bar_row("Gush (G1)", "meter-gush", "haptic-gush-label");
        let (rhythm_row, rhythm_bar, _) =
            make_level_bar_row("Rhythm Beat", "meter-rhythm", "caption");
        meters_group.add(&e1_row);
        meters_group.add(&e2_row);
        meters_group.add(&g1_row);
        meters_group.add(&rhythm_row);
        haptics_box.append(&meters_group);

        // Discovered Devices Group
        let devices_group = adw::PreferencesGroup::builder()
            .title("Hardware Devices")
            .description("Connected Bluetooth / Intiface actuators")
            .build();
        haptics_box.append(&devices_group);

        // Motor Channels Group
        let motors_group = adw::PreferencesGroup::builder()
            .title("Motor Channels")
            .build();
        let edge_m1_card = MotorChannelCard::new(
            ChannelMeta {
                channel_idx: 0,
                dev_type: 0,
                motor_idx: 0,
                title: "Edge 2 • Tip (M1)",
                badge_css: "haptic-edge-label",
            },
            &initial_cfg.edge_m1,
            sync_guard.clone(),
            on_event.clone(),
        );
        let edge_m2_card = MotorChannelCard::new(
            ChannelMeta {
                channel_idx: 1,
                dev_type: 0,
                motor_idx: 1,
                title: "Edge 2 • Base (M2)",
                badge_css: "haptic-edge-label",
            },
            &initial_cfg.edge_m2,
            sync_guard.clone(),
            on_event.clone(),
        );
        let gush_m1_card = MotorChannelCard::new(
            ChannelMeta {
                channel_idx: 2,
                dev_type: 1,
                motor_idx: 0,
                title: "Gush 2 • Motor (M1)",
                badge_css: "haptic-gush-label",
            },
            &initial_cfg.gush_m1,
            sync_guard.clone(),
            on_event.clone(),
        );
        motors_group.add(&edge_m1_card.row);
        motors_group.add(&edge_m2_card.row);
        motors_group.add(&gush_m1_card.row);
        haptics_box.append(&motors_group);

        // Active Funscript Group
        let script_group = adw::PreferencesGroup::builder()
            .title("Active Funscript")
            .build();
        let ai_btn = crate::ui::theme::icon_label_button("funsync-ai-symbolic", "Generate AI");
        ai_btn.set_valign(gtk4::Align::Center);
        ai_btn.add_css_class("flat");
        script_group.set_header_suffix(Some(&ai_btn));

        let empty_scripts = gtk4::StringList::new(&["No funscript loaded"]);
        let script_combo = adw::ComboRow::builder()
            .title("Funscript Track")
            .model(&empty_scripts)
            .sensitive(false)
            .build();
        script_group.add(&script_combo);
        haptics_box.append(&script_group);

        haptics_scroll.set_child(Some(&haptics_box));
        haptics_outer.append(&haptics_scroll);

        // Sticky Orgasm + Emergency Stop Footer
        let panic_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .margin_start(14)
            .margin_end(14)
            .margin_top(8)
            .margin_bottom(12)
            .build();
        let orgasm_btn = gtk4::ToggleButton::builder().hexpand(true).build();
        let orgasm_inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk4::Align::Center)
            .build();
        orgasm_inner.append(&gtk4::Image::from_icon_name("funsync-haptic-symbolic"));
        let orgasm_label = gtk4::Label::new(Some("ORGASM (MAX)"));
        orgasm_inner.append(&orgasm_label);
        orgasm_btn.set_child(Some(&orgasm_inner));
        orgasm_btn.set_tooltip_text(Some("Toggle Orgasm Mode — Crank all haptics to 100%"));
        orgasm_btn.add_css_class("orgasm-button");
        panic_box.append(&orgasm_btn);

        let panic_btn = gtk4::Button::builder().hexpand(true).build();
        let panic_inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk4::Align::Center)
            .build();
        panic_inner.append(&gtk4::Image::from_icon_name("funsync-panic-symbolic"));
        let panic_label = gtk4::Label::new(Some("EMERGENCY STOP ALL"));
        panic_inner.append(&panic_label);
        panic_btn.set_child(Some(&panic_inner));
        panic_btn.add_css_class("panic-stop-button");
        panic_box.append(&panic_btn);
        haptics_outer.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        haptics_outer.append(&panic_box);

        stack.add_named(&haptics_outer, Some("haptics"));

        // ===== PAGE 2: PICTURE =====
        let picture_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        let picture_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(16)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(14)
            .build();

        let render_group = adw::PreferencesGroup::builder()
            .title("Aspect &amp; Quality")
            .build();
        let aspect_names: Vec<&str> = AspectRatioMode::ALL
            .iter()
            .map(|a| a.display_name())
            .collect();
        let aspect_combo = adw::ComboRow::builder()
            .title("Aspect Ratio")
            .model(&gtk4::StringList::new(&aspect_names))
            .selected(
                AspectRatioMode::ALL
                    .iter()
                    .position(|a| *a == initial_cfg.aspect_ratio)
                    .unwrap_or(0) as u32,
            )
            .build();
        render_group.add(&aspect_combo);

        let quality_presets = [
            MpvQualityPreset::Performance,
            MpvQualityPreset::Balanced,
            MpvQualityPreset::HighQuality,
        ];
        let quality_names: Vec<&str> = quality_presets.iter().map(|q| q.display_name()).collect();
        let quality_combo = adw::ComboRow::builder()
            .title("MPV Render Profile")
            .model(&gtk4::StringList::new(&quality_names))
            .selected(
                quality_presets
                    .iter()
                    .position(|q| *q == initial_cfg.mpv_quality)
                    .unwrap_or(1) as u32,
            )
            .build();
        render_group.add(&quality_combo);

        let deband_switch = adw::SwitchRow::builder()
            .title("Hardware Deband Filter")
            .subtitle("Reduces banding artifacts in dark scenes")
            .active(initial_cfg.video_deband)
            .build();
        render_group.add(&deband_switch);
        picture_box.append(&render_group);

        let color_group = adw::PreferencesGroup::builder()
            .title("Color Calibration")
            .build();
        let reset_picture_btn = gtk4::Button::builder()
            .label("Reset All")
            .valign(gtk4::Align::Center)
            .build();
        reset_picture_btn.add_css_class("flat");
        color_group.set_header_suffix(Some(&reset_picture_btn));

        let (b_row, brightness_scale) =
            make_slider_row("Brightness", initial_cfg.video_brightness);
        let (c_row, contrast_scale) = make_slider_row("Contrast", initial_cfg.video_contrast);
        let (g_row, gamma_scale) = make_slider_row("Gamma", initial_cfg.video_gamma);
        let (s_row, saturation_scale) =
            make_slider_row("Saturation", initial_cfg.video_saturation);
        color_group.add(&b_row);
        color_group.add(&c_row);
        color_group.add(&g_row);
        color_group.add(&s_row);
        picture_box.append(&color_group);

        picture_scroll.set_child(Some(&picture_box));
        stack.add_named(&picture_scroll, Some("picture"));

        // ===== PAGE 3: QUEUE =====
        let queue_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(14)
            .build();

        let queue_toolbar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let queue_count_label = gtk4::Label::builder()
            .label("0 items")
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .build();
        queue_count_label.add_css_class("dim-caption");

        let shuffle_btn = gtk4::ToggleButton::builder()
            .icon_name("media-playlist-shuffle-symbolic")
            .tooltip_text("Shuffle Queue")
            .active(initial_cfg.shuffle_mode)
            .build();
        shuffle_btn.add_css_class("flat");

        let repeat_btn = gtk4::Button::builder()
            .label(initial_cfg.repeat_mode.short_label())
            .tooltip_text(initial_cfg.repeat_mode.display_name())
            .build();
        repeat_btn.add_css_class("flat");

        let clear_queue_btn = gtk4::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text("Clear Queue")
            .build();
        clear_queue_btn.add_css_class("flat");

        queue_toolbar.append(&queue_count_label);
        queue_toolbar.append(&shuffle_btn);
        queue_toolbar.append(&repeat_btn);
        queue_toolbar.append(&clear_queue_btn);
        queue_box.append(&queue_toolbar);

        let queue_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        let queue_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        queue_list.add_css_class("boxed-list");
        queue_scroll.set_child(Some(&queue_list));
        queue_box.append(&queue_scroll);

        stack.add_named(&queue_box, Some("queue"));
        root.append(&stack);

        let inspector = Rc::new(Self {
            root,
            stack,
            tab_haptics_btn,
            tab_picture_btn,
            tab_queue_btn,
            active_tab: Cell::new(RightDrawerTab::Haptics),
            sync_guard,
            on_event,
            orgasm_btn,
            last_orgasm_state: Cell::new(None),
            panic_btn,
            last_panic_state: Cell::new(None),
            intiface_status_row,
            last_intiface_status: RefCell::new((String::new(), String::new())),
            edge_assign_combo,
            gush_assign_combo,
            global_offset_spin,
            edge_m1_bar,
            edge_m1_pct,
            edge_m2_bar,
            edge_m2_pct,
            gush_m1_bar,
            gush_m1_pct,
            rhythm_bar,
            last_meter_vals: Cell::new((-1, -1, -1, -1)),
            devices_group,
            device_rows: RefCell::new(Vec::new()),
            empty_device_row: RefCell::new(None),
            last_device_indices: RefCell::new(Vec::new()),
            last_assigns: Cell::new((None, None)),
            motor_cards: [edge_m1_card, edge_m2_card, gush_m1_card],
            script_combo,
            last_scripts_sig: RefCell::new((std::sync::Arc::new(Vec::new()), None)),
            aspect_combo,
            quality_combo,
            deband_switch,
            brightness_scale,
            contrast_scale,
            gamma_scale,
            saturation_scale,
            queue_count_label,
            shuffle_btn,
            repeat_btn,
            last_repeat_label: Cell::new(""),
            queue_list,
            last_queue_sig: RefCell::new((Vec::new(), None)),
        });

        inspector.wire_signals(
            close_btn,
            scan_btn,
            conn_settings_btn,
            ai_btn,
            reset_picture_btn,
            clear_queue_btn,
        );
        inspector
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn orgasm_btn(&self) -> &gtk4::ToggleButton {
        &self.orgasm_btn
    }

    pub fn active_tab(&self) -> RightDrawerTab {
        self.active_tab.get()
    }

    pub fn set_tab(&self, tab: RightDrawerTab) {
        self.active_tab.set(tab);
        self.stack.set_visible_child_name(tab.stack_name());
        match tab {
            RightDrawerTab::Haptics => self.tab_haptics_btn.set_active(true),
            RightDrawerTab::Picture => self.tab_picture_btn.set_active(true),
            RightDrawerTab::Queue => self.tab_queue_btn.set_active(true),
        }
    }

    pub fn tab_haptics_btn(&self) -> &gtk4::ToggleButton {
        &self.tab_haptics_btn
    }

    pub fn tab_picture_btn(&self) -> &gtk4::ToggleButton {
        &self.tab_picture_btn
    }

    pub fn tab_queue_btn(&self) -> &gtk4::ToggleButton {
        &self.tab_queue_btn
    }

    pub fn brightness_scale(&self) -> &gtk4::Scale {
        &self.brightness_scale
    }

    pub fn deband_switch(&self) -> &adw::SwitchRow {
        &self.deband_switch
    }

    pub fn queue_list(&self) -> &gtk4::ListBox {
        &self.queue_list
    }

    pub fn queue_count_text(&self) -> String {
        self.queue_count_label.text().to_string()
    }

    pub fn connect_event<F>(&self, cb: F)
    where
        F: Fn(InspectorEvent) + 'static,
    {
        *self.on_event.borrow_mut() = Some(Box::new(cb));
    }

    fn emit(&self, ev: InspectorEvent) {
        if self.sync_guard.get() {
            return;
        }
        if let Some(ref cb) = *self.on_event.borrow() {
            cb(ev);
        }
    }

    fn wire_signals(
        self: &Rc<Self>,
        close_btn: gtk4::Button,
        scan_btn: gtk4::Button,
        conn_settings_btn: gtk4::Button,
        ai_btn: gtk4::Button,
        reset_picture_btn: gtk4::Button,
        clear_queue_btn: gtk4::Button,
    ) {
        for (btn, tab) in [
            (&self.tab_haptics_btn, RightDrawerTab::Haptics),
            (&self.tab_picture_btn, RightDrawerTab::Picture),
            (&self.tab_queue_btn, RightDrawerTab::Queue),
        ] {
            let weak = Rc::downgrade(self);
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    if let Some(this) = weak.upgrade() {
                        this.active_tab.set(tab);
                        this.stack.set_visible_child_name(tab.stack_name());
                    }
                }
            });
        }

        let weak = Rc::downgrade(self);
        close_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::CloseInspector);
            }
        });

        let weak = Rc::downgrade(self);
        self.orgasm_btn.connect_toggled(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::ToggleOrgasm);
            }
        });

        let weak = Rc::downgrade(self);
        self.panic_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::TogglePanic);
            }
        });

        let weak = Rc::downgrade(self);
        scan_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::ScanDevices);
            }
        });

        let weak = Rc::downgrade(self);
        conn_settings_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::OpenIntifaceSettings);
            }
        });

        let weak = Rc::downgrade(self);
        ai_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::GenerateAiForCurrent);
            }
        });

        let weak = Rc::downgrade(self);
        self.global_offset_spin.connect_value_notify(move |s| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::SetGlobalOffset(s.value().round() as i64));
            }
        });

        let weak = Rc::downgrade(self);
        self.edge_assign_combo.connect_selected_notify(move |c| {
            if let Some(this) = weak.upgrade() {
                if this.sync_guard.get() {
                    return;
                }
                let idx = c.selected() as usize;
                let indices = this.last_device_indices.borrow();
                let dev_idx = if idx == 0 {
                    None
                } else {
                    indices.get(idx - 1).copied()
                };
                this.emit(InspectorEvent::AssignEdgeDevice(dev_idx));
            }
        });

        let weak = Rc::downgrade(self);
        self.gush_assign_combo.connect_selected_notify(move |c| {
            if let Some(this) = weak.upgrade() {
                if this.sync_guard.get() {
                    return;
                }
                let idx = c.selected() as usize;
                let indices = this.last_device_indices.borrow();
                let dev_idx = if idx == 0 {
                    None
                } else {
                    indices.get(idx - 1).copied()
                };
                this.emit(InspectorEvent::AssignGushDevice(dev_idx));
            }
        });

        let weak = Rc::downgrade(self);
        self.script_combo.connect_selected_notify(move |c| {
            if let Some(this) = weak.upgrade() {
                if this.sync_guard.get() {
                    return;
                }
                let idx = c.selected() as usize;
                if let Some(path) = this.last_scripts_sig.borrow().0.get(idx).cloned() {
                    this.emit(InspectorEvent::SelectFunscript(path));
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.aspect_combo.connect_selected_notify(move |c| {
            if let Some(this) = weak.upgrade() {
                if let Some(&mode) = AspectRatioMode::ALL.get(c.selected() as usize) {
                    this.emit(InspectorEvent::SetAspectRatio(mode));
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.quality_combo.connect_selected_notify(move |c| {
            if let Some(this) = weak.upgrade() {
                let presets = [
                    MpvQualityPreset::Performance,
                    MpvQualityPreset::Balanced,
                    MpvQualityPreset::HighQuality,
                ];
                if let Some(&preset) = presets.get(c.selected() as usize) {
                    this.emit(InspectorEvent::SetQualityPreset(preset));
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.deband_switch.connect_active_notify(move |s| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::SetDeband(s.is_active()));
            }
        });

        let bind_pic_scale = |scale: &gtk4::Scale,
                              make_ev: fn(f64) -> InspectorEvent| {
            let weak = Rc::downgrade(self);
            scale.connect_value_changed(move |s| {
                if let Some(this) = weak.upgrade() {
                    this.emit(make_ev(s.value()));
                }
            });
        };
        bind_pic_scale(&self.brightness_scale, InspectorEvent::SetBrightness);
        bind_pic_scale(&self.contrast_scale, InspectorEvent::SetContrast);
        bind_pic_scale(&self.gamma_scale, InspectorEvent::SetGamma);
        bind_pic_scale(&self.saturation_scale, InspectorEvent::SetSaturation);

        let weak = Rc::downgrade(self);
        reset_picture_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::ResetPicture);
            }
        });

        let weak = Rc::downgrade(self);
        self.shuffle_btn.connect_toggled(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::ToggleShuffle);
            }
        });

        let weak = Rc::downgrade(self);
        repeat_btn_ref(&self.repeat_btn).connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::CycleRepeatMode);
            }
        });

        let weak = Rc::downgrade(self);
        clear_queue_btn.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.emit(InspectorEvent::ClearQueue);
            }
        });
    }

    /// Synchronizes live telemetry, device lists, picture sliders, and playback queue at up to 60Hz
    /// without rebuilding lists unless underlying items changed.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh(
        self: &Rc<Self>,
        cfg: &AppConfig,
        intiface: &IntifaceState,
        metrics: &LivePlaybackMetrics,
        is_panic: bool,
        is_orgasm_mode: bool,
        queue: &[MediaItem],
        queue_idx: Option<usize>,
    ) {
        self.sync_guard.set(true);

        // Orgasm Mode toggle styling (diff-gated)
        if self.last_orgasm_state.get() != Some(is_orgasm_mode) {
            self.last_orgasm_state.set(Some(is_orgasm_mode));
            if self.orgasm_btn.is_active() != is_orgasm_mode {
                self.orgasm_btn.set_active(is_orgasm_mode);
            }
            if is_orgasm_mode {
                self.orgasm_btn.remove_css_class("orgasm-button");
                self.orgasm_btn.add_css_class("orgasm-active-button");
                if let Some(inner) = self.orgasm_btn.child().and_downcast::<gtk4::Box>() {
                    if let Some(lbl) = inner.last_child().and_downcast::<gtk4::Label>() {
                        lbl.set_text("ORGASM ACTIVE • CLICK TO STOP");
                    }
                }
            } else {
                self.orgasm_btn.remove_css_class("orgasm-active-button");
                self.orgasm_btn.add_css_class("orgasm-button");
                if let Some(inner) = self.orgasm_btn.child().and_downcast::<gtk4::Box>() {
                    if let Some(lbl) = inner.last_child().and_downcast::<gtk4::Label>() {
                        lbl.set_text("ORGASM (MAX)");
                    }
                }
            }
        }

        // Emergency stop button styling (diff-gated)
        if self.last_panic_state.get() != Some(is_panic) {
            self.last_panic_state.set(Some(is_panic));
            if is_panic {
                self.panic_btn.remove_css_class("panic-stop-button");
                self.panic_btn.add_css_class("panic-active-button");
                if let Some(inner) = self.panic_btn.child().and_downcast::<gtk4::Box>() {
                    if let Some(lbl) = inner.last_child().and_downcast::<gtk4::Label>() {
                        lbl.set_text("PANIC ACTIVE • CLICK TO RESUME");
                    }
                }
            } else {
                self.panic_btn.remove_css_class("panic-active-button");
                self.panic_btn.add_css_class("panic-stop-button");
                if let Some(inner) = self.panic_btn.child().and_downcast::<gtk4::Box>() {
                    if let Some(lbl) = inner.last_child().and_downcast::<gtk4::Label>() {
                        lbl.set_text("EMERGENCY STOP ALL");
                    }
                }
            }
        }

        // Intiface connection header (diff-gated & Pango-escaped)
        let status_title = match intiface.status {
            ConnectionStatus::Connected => format!(
                "Connected ({})",
                if intiface.server_name.is_empty() {
                    "Intiface"
                } else {
                    &intiface.server_name
                }
            ),
            other => other.display_name().to_string(),
        };
        let status_sub = if intiface.connected {
            format!(
                "{} device(s) • {}ms ping • {}ms jitter",
                intiface.devices.len(),
                intiface.ping_ms.unwrap_or(0),
                intiface.jitter_ms.unwrap_or(0)
            )
        } else if let Some(ref err) = intiface.last_error {
            err.clone()
        } else {
            cfg.intiface_url.clone()
        };
        {
            let mut prev = self.last_intiface_status.borrow_mut();
            if prev.0 != status_title || prev.1 != status_sub {
                self.intiface_status_row
                    .set_title(gtk4::glib::markup_escape_text(&status_title).as_str());
                self.intiface_status_row
                    .set_subtitle(gtk4::glib::markup_escape_text(&status_sub).as_str());
                *prev = (status_title, status_sub);
            }
        }

        // Level bars & Rhythm Guide pulse (quantized diff gate)
        let e1 = metrics.edge_m1_power.clamp(0.0, 1.0);
        let e2 = metrics.edge_m2_power.clamp(0.0, 1.0);
        let g1 = metrics.gush_m1_power.clamp(0.0, 1.0);
        let rhythm_val = metrics
            .axis_positions
            .get("stroke")
            .copied()
            .unwrap_or_else(|| {
                if !metrics.curve_points.is_empty() && metrics.duration_ms > 0 {
                    let frac = (metrics.playhead_ms as f64 / metrics.duration_ms as f64).clamp(0.0, 1.0);
                    let idx = ((frac * (metrics.curve_points.len() - 1) as f64).round() as usize)
                        .min(metrics.curve_points.len() - 1);
                    metrics.curve_points[idx]
                } else {
                    0.0
                }
            })
            .clamp(0.0, 1.0);
        let quantized = (
            (e1 * 200.0).round() as i32,
            (e2 * 200.0).round() as i32,
            (g1 * 200.0).round() as i32,
            (rhythm_val * 200.0).round() as i32,
        );
        let prev_q = self.last_meter_vals.get();
        if quantized != prev_q {
            self.last_meter_vals.set(quantized);
            if quantized.0 != prev_q.0 {
                self.edge_m1_bar.set_value(e1 as f64);
                self.edge_m1_pct.set_text(&format!("{:.0}%", e1 * 100.0));
            }
            if quantized.1 != prev_q.1 {
                self.edge_m2_bar.set_value(e2 as f64);
                self.edge_m2_pct.set_text(&format!("{:.0}%", e2 * 100.0));
            }
            if quantized.2 != prev_q.2 {
                self.gush_m1_bar.set_value(g1 as f64);
                self.gush_m1_pct.set_text(&format!("{:.0}%", g1 * 100.0));
            }
            if quantized.3 != prev_q.3 {
                self.rhythm_bar.set_value(rhythm_val as f64);
            }
        }

        // Global offset + motor cards
        if (self.global_offset_spin.value() - cfg.global_offset_ms as f64).abs() > 0.5 {
            self.global_offset_spin.set_value(cfg.global_offset_ms as f64);
        }
        self.motor_cards[0].sync_from_config(&cfg.edge_m1);
        self.motor_cards[1].sync_from_config(&cfg.edge_m2);
        self.motor_cards[2].sync_from_config(&cfg.gush_m1);

        // Rebuild devices section only when connected device set changes; otherwise sync in place!
        let topo_changed = {
            let prev = self.last_device_indices.borrow();
            prev.len() != intiface.devices.len()
                || prev
                    .iter()
                    .zip(intiface.devices.iter())
                    .any(|(&a, b)| a != b.index)
        };
        let assigns = (intiface.user_assigned_edge, intiface.user_assigned_gush);
        if topo_changed {
            *self.last_device_indices.borrow_mut() =
                intiface.devices.iter().map(|d| d.index).collect();
            self.last_assigns.set(assigns);
            self.rebuild_device_widgets(intiface);
        } else {
            if self.last_assigns.get() != assigns {
                self.last_assigns.set(assigns);
                self.sync_device_assignments(intiface);
            }
            self.sync_device_rows_in_place(intiface);
        }

        // Available scripts combo
        let scripts_sig = (
            metrics.available_scripts.clone(),
            metrics.current_primary_script_path.clone(),
        );
        if *self.last_scripts_sig.borrow() != scripts_sig {
            *self.last_scripts_sig.borrow_mut() = scripts_sig;
            self.rebuild_script_combo(metrics);
        }

        // Picture settings
        let aspect_idx = AspectRatioMode::ALL
            .iter()
            .position(|a| *a == cfg.aspect_ratio)
            .unwrap_or(0) as u32;
        if self.aspect_combo.selected() != aspect_idx {
            self.aspect_combo.set_selected(aspect_idx);
        }
        let q_presets = [
            MpvQualityPreset::Performance,
            MpvQualityPreset::Balanced,
            MpvQualityPreset::HighQuality,
        ];
        let q_idx = q_presets
            .iter()
            .position(|q| *q == cfg.mpv_quality)
            .unwrap_or(1) as u32;
        if self.quality_combo.selected() != q_idx {
            self.quality_combo.set_selected(q_idx);
        }
        if self.deband_switch.is_active() != cfg.video_deband {
            self.deband_switch.set_active(cfg.video_deband);
        }
        if (self.brightness_scale.value() - cfg.video_brightness).abs() > 0.1 {
            self.brightness_scale.set_value(cfg.video_brightness);
        }
        if (self.contrast_scale.value() - cfg.video_contrast).abs() > 0.1 {
            self.contrast_scale.set_value(cfg.video_contrast);
        }
        if (self.gamma_scale.value() - cfg.video_gamma).abs() > 0.1 {
            self.gamma_scale.set_value(cfg.video_gamma);
        }
        if (self.saturation_scale.value() - cfg.video_saturation).abs() > 0.1 {
            self.saturation_scale.set_value(cfg.video_saturation);
        }

        // Queue tab (diff-gated without allocating Vec unless changed)
        if self.shuffle_btn.is_active() != cfg.shuffle_mode {
            self.shuffle_btn.set_active(cfg.shuffle_mode);
        }
        let repeat_short = cfg.repeat_mode.short_label();
        if self.last_repeat_label.get() != repeat_short {
            self.last_repeat_label.set(repeat_short);
            self.repeat_btn.set_label(repeat_short);
            self.repeat_btn
                .set_tooltip_text(Some(cfg.repeat_mode.display_name()));
        }

        let queue_changed = {
            let sig = self.last_queue_sig.borrow();
            sig.1 != queue_idx
                || sig.0.len() != queue.len()
                || sig
                    .0
                    .iter()
                    .zip(queue.iter())
                    .any(|(a, b)| a != &b.video_path)
        };
        if queue_changed {
            let queue_paths: Vec<PathBuf> = queue.iter().map(|m| m.video_path.clone()).collect();
            *self.last_queue_sig.borrow_mut() = (queue_paths, queue_idx);
            self.rebuild_queue(queue, queue_idx);
        }

        self.sync_guard.set(false);
    }

    fn sync_device_assignments(&self, intiface: &IntifaceState) {
        let edge_sel = intiface
            .user_assigned_edge
            .and_then(|idx| intiface.devices.iter().position(|d| d.index == idx))
            .map(|p| (p + 1) as u32)
            .unwrap_or(0);
        if self.edge_assign_combo.selected() != edge_sel {
            self.edge_assign_combo.set_selected(edge_sel);
        }

        let gush_sel = intiface
            .user_assigned_gush
            .and_then(|idx| intiface.devices.iter().position(|d| d.index == idx))
            .map(|p| (p + 1) as u32)
            .unwrap_or(0);
        if self.gush_assign_combo.selected() != gush_sel {
            self.gush_assign_combo.set_selected(gush_sel);
        }
    }

    fn sync_device_rows_in_place(&self, intiface: &IntifaceState) {
        let mut rows = self.device_rows.borrow_mut();
        for (entry, dev) in rows.iter_mut().zip(intiface.devices.iter()) {
            if entry.dev_index != dev.index {
                continue;
            }
            let (title, sub) = format_device_labels(dev);
            if entry.last_title != title {
                entry
                    .row
                    .set_title(gtk4::glib::markup_escape_text(&title).as_str());
                entry.last_title = title;
            }
            if entry.last_sub != sub {
                entry
                    .row
                    .set_subtitle(gtk4::glib::markup_escape_text(&sub).as_str());
                entry.last_sub = sub;
            }
            if entry.en_switch.is_active() != dev.enabled {
                entry.en_switch.set_active(dev.enabled);
            }
            if (entry.offset_spin.value() - dev.latency_offset_ms as f64).abs() > 0.5 {
                entry.offset_spin.set_value(dev.latency_offset_ms as f64);
            }
        }
    }

    fn rebuild_device_widgets(self: &Rc<Self>, intiface: &IntifaceState) {
        let mut names = vec!["Auto Detect".to_string()];
        for d in &intiface.devices {
            names.push(format!("#{} {}", d.index, d.display_name));
        }
        let str_refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        self.edge_assign_combo
            .set_model(Some(&gtk4::StringList::new(&str_refs)));
        self.gush_assign_combo
            .set_model(Some(&gtk4::StringList::new(&str_refs)));

        self.sync_device_assignments(intiface);

        for old in self.device_rows.borrow_mut().drain(..) {
            self.devices_group.remove(&old.row);
        }
        if let Some(empty) = self.empty_device_row.borrow_mut().take() {
            self.devices_group.remove(&empty);
        }

        if intiface.devices.is_empty() {
            let empty_row = adw::ExpanderRow::builder()
                .title("No Bluetooth/Intiface devices connected")
                .subtitle("Click Scan or open Settings to check ws:// address")
                .sensitive(false)
                .build();
            self.devices_group.add(&empty_row);
            *self.empty_device_row.borrow_mut() = Some(empty_row);
            return;
        }

        for dev in &intiface.devices {
            let entry = build_device_row(dev, self.sync_guard.clone(), self.on_event.clone());
            self.devices_group.add(&entry.row);
            self.device_rows.borrow_mut().push(entry);
        }
    }

    fn rebuild_script_combo(&self, metrics: &LivePlaybackMetrics) {
        if metrics.available_scripts.is_empty() {
            self.script_combo
                .set_model(Some(&gtk4::StringList::new(&["No funscript found"])));
            self.script_combo.set_selected(0);
            self.script_combo.set_sensitive(false);
            return;
        }
        let labels: Vec<String> = metrics
            .available_scripts
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("script.funscript")
                    .to_string()
            })
            .collect();
        let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
        self.script_combo
            .set_model(Some(&gtk4::StringList::new(&refs)));
        let selected_idx = metrics
            .current_primary_script_path
            .as_ref()
            .and_then(|cur| metrics.available_scripts.iter().position(|p| p == cur))
            .unwrap_or(0) as u32;
        self.script_combo.set_selected(selected_idx);
        self.script_combo.set_sensitive(true);
    }

    fn rebuild_queue(self: &Rc<Self>, queue: &[MediaItem], active_idx: Option<usize>) {
        while let Some(child) = self.queue_list.first_child() {
            self.queue_list.remove(&child);
        }
        self.queue_count_label
            .set_text(&format!("{} item(s)", queue.len()));

        if queue.is_empty() {
            let empty = adw::ActionRow::builder()
                .title("Queue is empty")
                .subtitle("Play a folder or playlist to build an active queue")
                .build();
            self.queue_list.append(&empty);
            return;
        }

        for (idx, item) in queue.iter().enumerate() {
            let is_active = active_idx == Some(idx);
            let dur_str = item
                .duration_secs
                .map(format_time)
                .unwrap_or_else(|| "--:--".to_string());
            let sub = if item.primary_funscript.is_some() {
                format!("{dur_str} • Scripted")
            } else {
                dur_str
            };

            let row = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(&item.title).as_str())
                .subtitle(sub)
                .activatable(true)
                .build();
            let prefix = gtk4::Image::from_icon_name(if is_active {
                "media-playback-start-symbolic"
            } else if item.primary_funscript.is_some() {
                "funsync-script-symbolic"
            } else {
                "video-x-generic-symbolic"
            });
            row.add_prefix(&prefix);
            if is_active {
                row.add_css_class("accent");
            }
            let weak = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.emit(InspectorEvent::PlayQueueIndex(idx));
                }
            });
            self.queue_list.append(&row);
        }
    }
}

fn repeat_btn_ref(b: &gtk4::Button) -> &gtk4::Button {
    b
}

fn make_level_bar_row(title: &str, bar_css: &str, label_css: &str) -> (adw::ActionRow, gtk4::LevelBar, gtk4::Label) {
    let row = adw::ActionRow::builder().title(title).build();
    let box_right = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk4::Align::Center)
        .build();
    let bar = gtk4::LevelBar::builder()
        .min_value(0.0)
        .max_value(1.0)
        .value(0.0)
        .width_request(112)
        .valign(gtk4::Align::Center)
        .build();
    bar.add_css_class(bar_css);
    let pct = gtk4::Label::builder()
        .label("0%")
        .width_chars(4)
        .xalign(1.0)
        .build();
    pct.add_css_class("numeric-tabular");
    pct.add_css_class(label_css);

    box_right.append(&bar);
    box_right.append(&pct);
    row.add_suffix(&box_right);
    (row, bar, pct)
}

fn make_slider_row(title: &str, initial: f64) -> (adw::ActionRow, gtk4::Scale) {
    let row = adw::ActionRow::builder().title(title).build();
    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, -100.0, 100.0, 1.0);
    scale.set_value(initial);
    scale.set_width_request(156);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk4::PositionType::Left);
    scale.set_valign(gtk4::Align::Center);
    row.add_suffix(&scale);
    (row, scale)
}

fn format_device_labels(dev: &DiscoveredDevice) -> (String, String) {
    let bat = dev
        .battery_level
        .map(|b| format!("Battery {:.0}%", b * 100.0))
        .unwrap_or_else(|| "Connected".to_string());
    let title = if dev.display_name.is_empty() {
        dev.name.clone()
    } else {
        dev.display_name.clone()
    };
    let sub = format!("{bat} • {} actuator(s)", dev.actuators_count);
    (title, sub)
}

fn build_device_row(
    dev: &DiscoveredDevice,
    sync_guard: Rc<Cell<bool>>,
    on_event: InspectorCallback,
) -> DeviceRowEntry {
    let (title, sub) = format_device_labels(dev);
    let row = adw::ExpanderRow::builder()
        .title(gtk4::glib::markup_escape_text(&title).as_str())
        .subtitle(gtk4::glib::markup_escape_text(&sub).as_str())
        .build();

    let en_switch = gtk4::Switch::builder()
        .active(dev.enabled)
        .valign(gtk4::Align::Center)
        .build();
    let dev_idx = dev.index;
    {
        let sync_guard = sync_guard.clone();
        let on_event = on_event.clone();
        en_switch.connect_active_notify(move |sw| {
            if sync_guard.get() {
                return;
            }
            if let Some(ref cb) = *on_event.borrow() {
                cb(InspectorEvent::SetDeviceEnabled(dev_idx, sw.is_active()));
            }
        });
    }
    row.add_prefix(&en_switch);

    let buzz_btn = gtk4::Button::builder()
        .label("Buzz")
        .valign(gtk4::Align::Center)
        .build();
    buzz_btn.add_css_class("flat");
    {
        let on_event = on_event.clone();
        buzz_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_event.borrow() {
                cb(InspectorEvent::TestPulseDevice(dev_idx));
            }
        });
    }
    row.add_suffix(&buzz_btn);

    let offset_spin = adw::SpinRow::with_range(-500.0, 500.0, 5.0);
    offset_spin.set_title("Device Offset (ms)");
    offset_spin.set_value(dev.latency_offset_ms as f64);
    offset_spin.connect_value_notify(move |s| {
        if sync_guard.get() {
            return;
        }
        if let Some(ref cb) = *on_event.borrow() {
            cb(InspectorEvent::SetDeviceOffset(
                dev_idx,
                s.value().round() as i64,
            ));
        }
    });
    row.add_row(&offset_spin);

    DeviceRowEntry {
        dev_index: dev_idx,
        row,
        en_switch,
        offset_spin,
        last_title: title,
        last_sub: sub,
    }
}
