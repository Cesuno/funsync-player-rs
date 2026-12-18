use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::ui::debug_console::{log as debug_log, LogLevel, LogSubsystem};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConnectionStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

impl ConnectionStatus {
    #[allow(dead_code)]
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::Connected => "Connected",
            Self::Reconnecting => "Reconnecting",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct IntifaceState {
    pub status: ConnectionStatus,
    pub connected: bool,
    pub is_scanning: bool,
    pub server_name: String,
    pub devices: Vec<DiscoveredDevice>,
    pub edge_device_index: Option<u32>,
    pub gush_device_index: Option<u32>,
    pub user_assigned_edge: Option<u32>,
    pub user_assigned_gush: Option<u32>,
    pub last_error: Option<String>,
    pub ping_ms: Option<u32>,
    pub jitter_ms: Option<u32>,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceCmdKind {
    Scalar,
    Vibrate,
    Linear,
    Rotate,
    Stop,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct ScalarEntry {
    index: u32,
    scalar: f64,
    actuator_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct VibrateEntry {
    index: u32,
    speed: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct LinearVector {
    index: u32,
    duration: u32,
    position: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct RotateEntry {
    index: u32,
    speed: f64,
    clockwise: bool,
}

#[derive(Debug, Clone, Serialize)]
enum WireMsg {
    RequestServerInfo {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "ClientName")]
        client_name: &'static str,
        #[serde(rename = "MessageVersion")]
        message_version: u32,
    },
    RequestDeviceList {
        #[serde(rename = "Id")]
        id: u32,
    },
    StartScanning {
        #[serde(rename = "Id")]
        id: u32,
    },
    StopScanning {
        #[serde(rename = "Id")]
        id: u32,
    },
    Ping {
        #[serde(rename = "Id")]
        id: u32,
    },
    StopAllDevices {
        #[serde(rename = "Id")]
        id: u32,
    },
    StopDeviceCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
    },
    SensorReadCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
        #[serde(rename = "SensorIndex")]
        sensor_index: u32,
        #[serde(rename = "SensorType")]
        sensor_type: &'static str,
    },
    ScalarCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
        #[serde(rename = "Scalars")]
        scalars: Vec<ScalarEntry>,
    },
    VibrateCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
        #[serde(rename = "Speeds")]
        speeds: Vec<VibrateEntry>,
    },
    LinearCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
        #[serde(rename = "Vectors")]
        vectors: Vec<LinearVector>,
    },
    RotateCmd {
        #[serde(rename = "Id")]
        id: u32,
        #[serde(rename = "DeviceIndex")]
        device_index: u32,
        #[serde(rename = "Rotations")]
        rotations: Vec<RotateEntry>,
    },
}

impl WireMsg {
    fn device_cmd_key(&self) -> Option<(u32, DeviceCmdKind)> {
        match self {
            Self::ScalarCmd { device_index, .. } => Some((*device_index, DeviceCmdKind::Scalar)),
            Self::VibrateCmd { device_index, .. } => Some((*device_index, DeviceCmdKind::Vibrate)),
            Self::LinearCmd { device_index, .. } => Some((*device_index, DeviceCmdKind::Linear)),
            Self::RotateCmd { device_index, .. } => Some((*device_index, DeviceCmdKind::Rotate)),
            Self::StopDeviceCmd { device_index, .. } => Some((*device_index, DeviceCmdKind::Stop)),
            _ => None,
        }
    }

    fn id(&self) -> u32 {
        match self {
            Self::RequestServerInfo { id, .. }
            | Self::RequestDeviceList { id }
            | Self::StartScanning { id }
            | Self::StopScanning { id }
            | Self::Ping { id }
            | Self::StopAllDevices { id }
            | Self::StopDeviceCmd { id, .. }
            | Self::SensorReadCmd { id, .. }
            | Self::ScalarCmd { id, .. }
            | Self::VibrateCmd { id, .. }
            | Self::LinearCmd { id, .. }
            | Self::RotateCmd { id, .. } => *id,
        }
    }

    fn is_stop_all(&self) -> bool {
        matches!(self, Self::StopAllDevices { .. })
    }

    fn is_stop_device(&self) -> bool {
        matches!(self, Self::StopDeviceCmd { .. })
    }

    fn is_sensor_read(&self) -> bool {
        matches!(self, Self::SensorReadCmd { .. })
    }

    fn serialize_single_batch(&self) -> Option<String> {
        serde_json::to_string(&[self]).ok()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    pub index: u32,
    pub name: String,
    pub display_name: String,
    pub actuators_count: u32,
    pub supports_scalar: bool,
    pub supports_vibrate: bool,
    pub supports_linear: bool,
    pub supports_rotate: bool,
    pub supports_battery: bool,
    pub battery_sensor_index: Option<u32>,
    pub linear_actuators_count: u32,
    pub rotate_actuators_count: u32,
    pub scalar_actuators: Vec<String>,
    pub battery_level: Option<f32>,
    pub enabled: bool,
    pub latency_offset_ms: i64,
}

pub struct IntifaceClient {
    state: Arc<RwLock<IntifaceState>>,
    state_rev: Arc<AtomicU64>,
    cmd_tx: mpsc::Sender<WireMsg>,
    server_url: Arc<RwLock<String>>,
    reconnect_notify: Arc<tokio::sync::Notify>,
    stop_notify: Arc<tokio::sync::Notify>,
    stop_requested: Arc<AtomicBool>,
    config_ref: Arc<RwLock<Option<Arc<RwLock<crate::config::AppConfig>>>>>,
    #[allow(dead_code)]
    is_running: Arc<AtomicBool>,
    msg_id: AtomicU32,
}

impl IntifaceClient {
    fn bump_revision(s: &mut IntifaceState, rev_counter: &AtomicU64) {
        let next = rev_counter.fetch_add(1, Ordering::AcqRel) + 1;
        s.revision = next;
    }

    pub fn new(server_url: String) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(RwLock::new(IntifaceState::default()));
        let state_rev = Arc::new(AtomicU64::new(0));
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<WireMsg>(256);
        let server_url = Arc::new(RwLock::new(server_url));
        let reconnect_notify = Arc::new(tokio::sync::Notify::new());
        let stop_notify = Arc::new(tokio::sync::Notify::new());
        let stop_requested = Arc::new(AtomicBool::new(false));
        let config_ref: Arc<RwLock<Option<Arc<RwLock<crate::config::AppConfig>>>>> =
            Arc::new(RwLock::new(None));
        let is_running = Arc::new(AtomicBool::new(true));

        let client = Arc::new(Self {
            state: state.clone(),
            state_rev: state_rev.clone(),
            cmd_tx: cmd_tx.clone(),
            server_url: server_url.clone(),
            reconnect_notify: reconnect_notify.clone(),
            stop_notify: stop_notify.clone(),
            stop_requested: stop_requested.clone(),
            config_ref: config_ref.clone(),
            is_running: is_running.clone(),
            msg_id: AtomicU32::new(10),
        });

        let handle = tokio::spawn(async move {
            let mut reconnect_attempt: u32 = 0;
            let battery_poll_id = Arc::new(AtomicU32::new(50_000));
            while is_running.load(Ordering::Relaxed) {
                while cmd_rx.try_recv().is_ok() {}
                stop_requested.store(false, Ordering::SeqCst);

                let current_url = server_url.read().clone();
                {
                    let mut s = state.write();
                    s.status = if reconnect_attempt > 0 {
                        ConnectionStatus::Reconnecting
                    } else {
                        ConnectionStatus::Connecting
                    };
                    Self::bump_revision(&mut s, &state_rev);
                }

                match connect_async(&current_url).await {
                    Ok((ws_stream, _)) => {
                        reconnect_attempt = 0;
                        {
                            let mut s = state.write();
                            s.connected = true;
                            s.status = ConnectionStatus::Connected;
                            s.last_error = None;
                            Self::bump_revision(&mut s, &state_rev);
                        }
                        debug_log(
                            LogSubsystem::Intiface,
                            LogLevel::Info,
                            format!("Connected to Intiface at {current_url}"),
                        );

                        let (mut write, mut read) = ws_stream.split();

                        // 1. Handshake + 2. Device list + 3. Start scanning
                        let initial_cmds = [
                            WireMsg::RequestServerInfo {
                                id: 1,
                                client_name: "FunSync-Player-RS",
                                message_version: 3,
                            },
                            WireMsg::RequestDeviceList { id: 2 },
                            WireMsg::StartScanning { id: 3 },
                        ];
                        for init_cmd in initial_cmds {
                            if let Some(txt) = init_cmd.serialize_single_batch() {
                                let _ = write.send(Message::Text(txt)).await;
                            }
                        }
                        {
                            let mut s = state.write();
                            s.is_scanning = true;
                            Self::bump_revision(&mut s, &state_rev);
                        }

                        let mut ping_interval = tokio::time::interval(Duration::from_secs(3));
                        let mut battery_interval = tokio::time::interval(Duration::from_secs(30));
                        let mut watchdog_interval = tokio::time::interval(Duration::from_millis(40));

                        let mut pending_in_flight: HashMap<u32, (u32, DeviceCmdKind)> = HashMap::new();
                        let mut busy_lanes: HashSet<(u32, DeviceCmdKind)> = HashSet::new();
                        let mut lane_last_sent: HashMap<(u32, DeviceCmdKind), Instant> = HashMap::new();
                        let mut pending_by_lane: HashMap<(u32, DeviceCmdKind), WireMsg> = HashMap::new();
                        let mut last_ping_sent: Option<Instant> = None;

                        loop {
                            if stop_requested.swap(false, Ordering::SeqCst) {
                                while cmd_rx.try_recv().is_ok() {}
                                pending_by_lane.clear();
                                busy_lanes.clear();
                                pending_in_flight.clear();
                                lane_last_sent.clear();
                                let stop_batch = Self::build_stop_all_batch_json(&state);
                                if write.send(Message::Text(stop_batch)).await.is_err() {
                                    break;
                                }
                            }

                            tokio::select! {
                                _ = stop_notify.notified() => {
                                    while cmd_rx.try_recv().is_ok() {}
                                    pending_by_lane.clear();
                                    busy_lanes.clear();
                                    pending_in_flight.clear();
                                    lane_last_sent.clear();
                                    stop_requested.store(false, Ordering::SeqCst);
                                    let stop_batch = Self::build_stop_all_batch_json(&state);
                                    if write.send(Message::Text(stop_batch)).await.is_err() {
                                        break;
                                    }
                                }
                                Some(msg) = read.next() => {
                                    match msg {
                                        Ok(Message::Text(text)) => {
                                            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                                                let cfg_arc = config_ref.read().clone();
                                                let new_battery_targets = Self::handle_incoming_message_rev(
                                                    &val,
                                                    &state,
                                                    Some(&state_rev),
                                                    cfg_arc.as_ref(),
                                                );
                                                for (dev_idx, sensor_idx) in new_battery_targets {
                                                    let poll_id = battery_poll_id.fetch_add(1, Ordering::Relaxed);
                                                    let cmd = WireMsg::SensorReadCmd {
                                                        id: poll_id,
                                                        device_index: dev_idx,
                                                        sensor_index: sensor_idx,
                                                        sensor_type: "Battery",
                                                    };
                                                    if let Some(txt) = cmd.serialize_single_batch() {
                                                        let _ = write.send(Message::Text(txt)).await;
                                                    }
                                                }

                                                if let Some(arr) = val.as_array() {
                                                    for item in arr {
                                                        if let Some(ok_obj) = item.get("Ok") {
                                                            if let Some(id) = ok_obj.get("Id").and_then(|i| i.as_u64()).map(|i| i as u32) {
                                                                if id == 999 {
                                                                    if let Some(sent) = last_ping_sent.take() {
                                                                        let rtt = sent.elapsed().as_millis().min(9999) as u32;
                                                                        let mut s = state.write();
                                                                        let prev_ping = s.ping_ms.unwrap_or(rtt);
                                                                        let jitter = rtt.abs_diff(prev_ping);
                                                                        s.ping_ms = Some(((prev_ping as u64 * 3 + rtt as u64) / 4) as u32);
                                                                        let prev_jitter = s.jitter_ms.unwrap_or(jitter);
                                                                        s.jitter_ms = Some(((prev_jitter as u64 * 3 + jitter as u64) / 4) as u32);
                                                                        Self::bump_revision(&mut s, &state_rev);
                                                                    }
                                                                }
                                                                if let Some(lane) = pending_in_flight.remove(&id) {
                                                                    busy_lanes.remove(&lane);
                                                                    if let Some(next_cmd) = pending_by_lane.remove(&lane) {
                                                                        let next_id = next_cmd.id();
                                                                        pending_in_flight.insert(next_id, lane);
                                                                        busy_lanes.insert(lane);
                                                                        lane_last_sent.insert(lane, Instant::now());
                                                                        if let Some(txt) = next_cmd.serialize_single_batch() {
                                                                            let _ = write.send(Message::Text(txt)).await;
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        } else if let Some(err_obj) = item.get("Error") {
                                                            if let Some(id) = err_obj.get("Id").and_then(|i| i.as_u64()).map(|i| i as u32) {
                                                                if let Some(lane) = pending_in_flight.remove(&id) {
                                                                    busy_lanes.remove(&lane);
                                                                }
                                                            }
                                                            let err_msg = err_obj
                                                                .get("ErrorMessage")
                                                                .and_then(|m| m.as_str())
                                                                .unwrap_or("Unknown Buttplug error")
                                                                .to_string();
                                                            let err_code = err_obj
                                                                .get("ErrorCode")
                                                                .and_then(|c| c.as_u64())
                                                                .unwrap_or(0);
                                                            let formatted = format!("Server error ({err_code}): {err_msg}");
                                                            debug_log(LogSubsystem::Intiface, LogLevel::Error, formatted.clone());
                                                            let mut s = state.write();
                                                            s.last_error = Some(formatted);
                                                            Self::bump_revision(&mut s, &state_rev);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        Ok(Message::Close(_)) | Err(_) => {
                                            break;
                                        }
                                        _ => {}
                                    }
                                }
                                Some(cmd) = cmd_rx.recv() => {
                                    let mut batch = vec![cmd];
                                    while let Ok(next_cmd) = cmd_rx.try_recv() {
                                        batch.push(next_cmd);
                                    }

                                    if batch.iter().any(WireMsg::is_stop_all) {
                                        pending_by_lane.clear();
                                        busy_lanes.clear();
                                        pending_in_flight.clear();
                                        lane_last_sent.clear();
                                        stop_requested.store(false, Ordering::SeqCst);
                                        let stop_batch = Self::build_stop_all_batch_json(&state);
                                        if write.send(Message::Text(stop_batch)).await.is_err() {
                                            break;
                                        }
                                        continue;
                                    }

                                    let batch = Self::coalesce_wire_commands(batch);

                                    for item in batch {
                                        if item.is_sensor_read() {
                                            if let Some(txt) = item.serialize_single_batch() {
                                                if write.send(Message::Text(txt)).await.is_err() {
                                                    break;
                                                }
                                            }
                                            continue;
                                        }

                                        if let Some(lane) = item.device_cmd_key() {
                                            let dev_idx = lane.0;
                                            if item.is_stop_device() {
                                                pending_by_lane.retain(|&(d, _), _| d != dev_idx);
                                                busy_lanes.retain(|&(d, _)| d != dev_idx);
                                                pending_in_flight.retain(|_, &mut (d, _)| d != dev_idx);
                                                lane_last_sent.retain(|&(d, _), _| d != dev_idx);
                                                if let Some(txt) = item.serialize_single_batch() {
                                                    if write.send(Message::Text(txt)).await.is_err() {
                                                        break;
                                                    }
                                                }
                                            } else if busy_lanes.contains(&lane) {
                                                pending_by_lane.insert(lane, item);
                                            } else {
                                                let id = item.id();
                                                pending_in_flight.insert(id, lane);
                                                busy_lanes.insert(lane);
                                                lane_last_sent.insert(lane, Instant::now());
                                                if let Some(txt) = item.serialize_single_batch() {
                                                    if write.send(Message::Text(txt)).await.is_err() {
                                                        break;
                                                    }
                                                }
                                            }
                                        } else if let Some(txt) = item.serialize_single_batch() {
                                            if write.send(Message::Text(txt)).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                _ = watchdog_interval.tick() => {
                                    if busy_lanes.is_empty() {
                                        continue;
                                    }
                                    let now = Instant::now();
                                    let timed_out: Vec<(u32, DeviceCmdKind)> = busy_lanes
                                        .iter()
                                        .filter(|lane| {
                                            lane_last_sent
                                                .get(lane)
                                                .is_some_and(|t| now.duration_since(*t) >= Duration::from_millis(150))
                                        })
                                        .copied()
                                        .collect();

                                    for lane in timed_out {
                                        busy_lanes.remove(&lane);
                                        pending_in_flight.retain(|_, &mut l| l != lane);
                                        if let Some(next_cmd) = pending_by_lane.remove(&lane) {
                                            let next_id = next_cmd.id();
                                            pending_in_flight.insert(next_id, lane);
                                            busy_lanes.insert(lane);
                                            lane_last_sent.insert(lane, Instant::now());
                                            if let Some(txt) = next_cmd.serialize_single_batch() {
                                                if write.send(Message::Text(txt)).await.is_err() {
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                _ = ping_interval.tick() => {
                                    last_ping_sent = Some(Instant::now());
                                    if let Some(txt) = (WireMsg::Ping { id: 999 }).serialize_single_batch() {
                                        let _ = write.send(Message::Text(txt)).await;
                                    }
                                }
                                _ = battery_interval.tick() => {
                                    let battery_targets: Vec<(u32, u32)> = {
                                        let s = state.read();
                                        s.devices
                                            .iter()
                                            .filter(|d| d.supports_battery && d.enabled)
                                            .map(|d| (d.index, d.battery_sensor_index.unwrap_or(0)))
                                            .collect()
                                    };
                                    for (dev_idx, sensor_idx) in battery_targets {
                                        let poll_id = battery_poll_id.fetch_add(1, Ordering::Relaxed);
                                        let cmd = WireMsg::SensorReadCmd {
                                            id: poll_id,
                                            device_index: dev_idx,
                                            sensor_index: sensor_idx,
                                            sensor_type: "Battery",
                                        };
                                        if let Some(txt) = cmd.serialize_single_batch() {
                                            if write.send(Message::Text(txt)).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                _ = reconnect_notify.notified() => {
                                    reconnect_attempt = 0;
                                    break;
                                }
                            }
                        }

                        while cmd_rx.try_recv().is_ok() {}
                        {
                            let mut s = state.write();
                            s.connected = false;
                            s.status = ConnectionStatus::Disconnected;
                            s.is_scanning = false;
                            s.devices.clear();
                            s.edge_device_index = None;
                            s.gush_device_index = None;
                            s.ping_ms = None;
                            s.jitter_ms = None;
                            Self::bump_revision(&mut s, &state_rev);
                        }
                        debug_log(
                            LogSubsystem::Intiface,
                            LogLevel::Warn,
                            "Intiface WebSocket disconnected; waiting to reconnect".to_string(),
                        );
                    }
                    Err(e) => {
                        reconnect_attempt = reconnect_attempt.saturating_add(1);
                        while cmd_rx.try_recv().is_ok() {}
                        let err_str = format!("Could not connect to {current_url}: {e}");
                        {
                            let mut s = state.write();
                            s.connected = false;
                            s.status = ConnectionStatus::Disconnected;
                            s.last_error = Some(err_str.clone());
                            Self::bump_revision(&mut s, &state_rev);
                        }
                        if reconnect_attempt <= 2 || reconnect_attempt.is_multiple_of(4) {
                            debug_log(LogSubsystem::Intiface, LogLevel::Warn, err_str);
                        }
                        let backoff_ms = 1500u64
                            .saturating_mul(1u64 << (reconnect_attempt.saturating_sub(1).min(4)))
                            .min(15_000);
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                            _ = reconnect_notify.notified() => {
                                reconnect_attempt = 0;
                            }
                        }
                    }
                }
            }
        });

        (client, handle)
    }

    pub fn state_revision(&self) -> u64 {
        self.state_rev.load(Ordering::Acquire)
    }

    pub fn set_config(&self, config: Arc<RwLock<crate::config::AppConfig>>) {
        *self.config_ref.write() = Some(config.clone());
        let (disabled, offsets) = {
            let cfg = config.read();
            (cfg.disabled_devices.clone(), cfg.device_offsets_ms.clone())
        };
        let mut s = self.state.write();
        Self::apply_override_maps(&mut s, &disabled, &offsets);
        Self::resolve_active_devices(&mut s);
        Self::bump_revision(&mut s, &self.state_rev);
    }

    pub fn apply_config(&self, cfg: &crate::config::AppConfig) {
        let mut s = self.state.write();
        Self::apply_override_maps(&mut s, &cfg.disabled_devices, &cfg.device_offsets_ms);
        Self::resolve_active_devices(&mut s);
        Self::bump_revision(&mut s, &self.state_rev);
    }

    pub fn set_server_url(&self, new_url: String) {
        *self.server_url.write() = new_url;
        self.reconnect_notify.notify_waiters();
    }

    #[cfg(test)]
    fn extract_device_cmd_key(item: &Value) -> Option<(u32, DeviceCmdKind)> {
        let pairs: [(&str, DeviceCmdKind); 5] = [
            ("ScalarCmd", DeviceCmdKind::Scalar),
            ("VibrateCmd", DeviceCmdKind::Vibrate),
            ("LinearCmd", DeviceCmdKind::Linear),
            ("RotateCmd", DeviceCmdKind::Rotate),
            ("StopDeviceCmd", DeviceCmdKind::Stop),
        ];
        for (field, kind) in pairs {
            if let Some(idx) = item
                .get(field)
                .and_then(|o| o.get("DeviceIndex"))
                .and_then(|i| i.as_u64())
            {
                return Some((idx as u32, kind));
            }
        }
        None
    }

    fn build_stop_all_batch_json(state: &Arc<RwLock<IntifaceState>>) -> String {
        let mut stop_batch = vec![WireMsg::StopAllDevices { id: 9999 }];
        let devices_info: Vec<(u32, Vec<String>, bool, bool)> = {
            let s = state.read();
            s.devices
                .iter()
                .map(|d| {
                    (
                        d.index,
                        d.scalar_actuators.clone(),
                        d.supports_rotate,
                        d.actuators_count >= 2,
                    )
                })
                .collect()
        };
        for (dev_idx, scalar_types, supports_rotate, has_dual_fallback) in devices_info {
            stop_batch.push(WireMsg::StopDeviceCmd {
                id: 9998,
                device_index: dev_idx,
            });
            let scalars: Vec<ScalarEntry> = if !scalar_types.is_empty() {
                scalar_types
                    .into_iter()
                    .enumerate()
                    .map(|(i, actuator_type)| ScalarEntry {
                        index: i as u32,
                        scalar: 0.0,
                        actuator_type,
                    })
                    .collect()
            } else if has_dual_fallback {
                vec![
                    ScalarEntry {
                        index: 0,
                        scalar: 0.0,
                        actuator_type: "Vibrate".to_string(),
                    },
                    ScalarEntry {
                        index: 1,
                        scalar: 0.0,
                        actuator_type: "Vibrate".to_string(),
                    },
                ]
            } else {
                vec![ScalarEntry {
                    index: 0,
                    scalar: 0.0,
                    actuator_type: "Vibrate".to_string(),
                }]
            };
            stop_batch.push(WireMsg::ScalarCmd {
                id: 9997,
                device_index: dev_idx,
                scalars,
            });
            if supports_rotate {
                stop_batch.push(WireMsg::RotateCmd {
                    id: 9996,
                    device_index: dev_idx,
                    rotations: vec![RotateEntry {
                        index: 0,
                        speed: 0.0,
                        clockwise: true,
                    }],
                });
            }
        }
        serde_json::to_string(&stop_batch).unwrap_or_else(|_| "[]".to_string())
    }

    #[cfg(test)]
    pub fn build_sensor_read_cmd(msg_id: u32, device_idx: u32, sensor_idx: u32) -> Value {
        serde_json::to_value(WireMsg::SensorReadCmd {
            id: msg_id,
            device_index: device_idx,
            sensor_index: sensor_idx,
            sensor_type: "Battery",
        })
        .unwrap_or(Value::Null)
    }

    fn apply_override_maps(
        s: &mut IntifaceState,
        disabled_devices: &HashSet<String>,
        device_offsets_ms: &HashMap<String, i64>,
    ) {
        for d in &mut s.devices {
            d.enabled = !disabled_devices.contains(&d.name);
            d.latency_offset_ms = device_offsets_ms.get(&d.name).copied().unwrap_or(0);
        }
    }

    fn handle_incoming_message_rev(
        val: &Value,
        state: &Arc<RwLock<IntifaceState>>,
        state_rev: Option<&Arc<AtomicU64>>,
        config_ref: Option<&Arc<RwLock<crate::config::AppConfig>>>,
    ) -> Vec<(u32, u32)> {
        let mut battery_probes = Vec::new();
        if let Some(arr) = val.as_array() {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    if let Some(server_info) = obj.get("ServerInfo") {
                        let name = server_info
                            .get("ServerName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Intiface")
                            .to_string();
                        let mut s = state.write();
                        s.server_name = name;
                        if let Some(rev) = state_rev {
                            Self::bump_revision(&mut s, rev);
                        }
                    } else if let Some(dev_list) = obj.get("DeviceList") {
                        if let Some(devices) = dev_list.get("Devices").and_then(|d| d.as_array()) {
                            let parsed: Vec<DiscoveredDevice> =
                                devices.iter().map(Self::parse_device).collect();
                            for d in &parsed {
                                if d.supports_battery {
                                    battery_probes.push((d.index, d.battery_sensor_index.unwrap_or(0)));
                                }
                            }
                            let overrides = config_ref.map(|c| {
                                let cfg = c.read();
                                (cfg.disabled_devices.clone(), cfg.device_offsets_ms.clone())
                            });
                            let mut s = state.write();
                            s.devices = parsed;
                            if let Some((ref disabled, ref offsets)) = overrides {
                                Self::apply_override_maps(&mut s, disabled, offsets);
                            }
                            Self::resolve_active_devices(&mut s);
                            if let Some(rev) = state_rev {
                                Self::bump_revision(&mut s, rev);
                            }
                        }
                    } else if let Some(dev_added) = obj.get("DeviceAdded") {
                        let d = Self::parse_device(dev_added);
                        if d.supports_battery {
                            battery_probes.push((d.index, d.battery_sensor_index.unwrap_or(0)));
                        }
                        debug_log(
                            LogSubsystem::Intiface,
                            LogLevel::Info,
                            format!("Device connected: {} (idx {})", d.display_name, d.index),
                        );
                        let overrides = config_ref.map(|c| {
                            let cfg = c.read();
                            (cfg.disabled_devices.clone(), cfg.device_offsets_ms.clone())
                        });
                        let mut s = state.write();
                        s.devices.retain(|existing| existing.index != d.index);
                        s.devices.push(d);
                        if let Some((ref disabled, ref offsets)) = overrides {
                            Self::apply_override_maps(&mut s, disabled, offsets);
                        }
                        Self::resolve_active_devices(&mut s);
                        if let Some(rev) = state_rev {
                            Self::bump_revision(&mut s, rev);
                        }
                    } else if let Some(dev_removed) = obj.get("DeviceRemoved") {
                        if let Some(idx) = dev_removed.get("DeviceIndex").and_then(|i| i.as_u64()) {
                            debug_log(
                                LogSubsystem::Intiface,
                                LogLevel::Info,
                                format!("Device removed (idx {idx})"),
                            );
                            let mut s = state.write();
                            s.devices.retain(|d| d.index != idx as u32);
                            Self::resolve_active_devices(&mut s);
                            if let Some(rev) = state_rev {
                                Self::bump_revision(&mut s, rev);
                            }
                        }
                    } else if obj.get("ScanningFinished").is_some() {
                        let mut s = state.write();
                        s.is_scanning = false;
                        if let Some(rev) = state_rev {
                            Self::bump_revision(&mut s, rev);
                        }
                    } else if let Some(reading) = obj.get("SensorReading") {
                        if let Some(idx) = reading.get("DeviceIndex").and_then(|i| i.as_u64()) {
                            let s_type = reading.get("SensorType").and_then(|t| t.as_str()).unwrap_or("");
                            if s_type.eq_ignore_ascii_case("battery") {
                                if let Some(data) = reading
                                    .get("Data")
                                    .and_then(|d| d.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|v| v.as_f64())
                                {
                                    let mut s = state.write();
                                    if let Some(dev) = s.devices.iter_mut().find(|d| d.index == idx as u32) {
                                        let level = if data > 1.0 { (data / 100.0) as f32 } else { data as f32 };
                                        dev.battery_level = Some(level.clamp(0.0, 1.0));
                                    }
                                    if let Some(rev) = state_rev {
                                        Self::bump_revision(&mut s, rev);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        battery_probes
    }

    /// Processes incoming Intiface server messages and returns `(device_index, battery_sensor_index)`
    /// pairs that should be polled immediately for initial battery readings.
    #[cfg(test)]
    fn handle_incoming_message(
        val: &Value,
        state: &Arc<RwLock<IntifaceState>>,
        config_ref: Option<&Arc<RwLock<crate::config::AppConfig>>>,
    ) -> Vec<(u32, u32)> {
        Self::handle_incoming_message_rev(val, state, None, config_ref)
    }

    fn parse_device(dev: &Value) -> DiscoveredDevice {
        let idx = dev.get("DeviceIndex").and_then(|i| i.as_u64()).unwrap_or(0) as u32;
        let name = dev.get("DeviceName").and_then(|n| n.as_str()).unwrap_or("Unknown Device").to_string();
        let display_name = dev.get("DeviceDisplayName").and_then(|n| n.as_str()).unwrap_or(&name).to_string();

        let msgs = dev.get("DeviceMessages");
        let supports_scalar = msgs.and_then(|m| m.get("ScalarCmd")).is_some();
        let supports_vibrate = msgs.and_then(|m| m.get("VibrateCmd")).is_some();
        let supports_linear = msgs.and_then(|m| m.get("LinearCmd")).is_some();
        let supports_rotate = msgs.and_then(|m| m.get("RotateCmd")).is_some();
        let battery_sensor_index = msgs
            .and_then(|m| m.get("SensorReadCmd"))
            .and_then(|s| s.as_array())
            .and_then(|arr| {
                arr.iter().enumerate().find_map(|(i, item)| {
                    let is_battery = item
                        .get("SensorType")
                        .and_then(|t| t.as_str())
                        .is_some_and(|t| t.eq_ignore_ascii_case("battery"));
                    if is_battery {
                        Some(
                            item.get("SensorIndex")
                                .and_then(|v| v.as_u64())
                                .map(|v| v as u32)
                                .unwrap_or(i as u32),
                        )
                    } else {
                        None
                    }
                })
            });
        let supports_battery = battery_sensor_index.is_some();

        let scalar_actuators: Vec<String> = msgs
            .and_then(|m| m.get("ScalarCmd"))
            .and_then(|s| s.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| {
                        item.get("ActuatorType")
                            .and_then(|t| t.as_str())
                            .unwrap_or("Vibrate")
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let linear_actuators_count = msgs
            .and_then(|m| m.get("LinearCmd"))
            .and_then(|s| s.as_array())
            .map(|arr| arr.len() as u32)
            .unwrap_or(0);

        let rotate_actuators_count = msgs
            .and_then(|m| m.get("RotateCmd"))
            .and_then(|s| s.as_array())
            .map(|arr| arr.len() as u32)
            .unwrap_or(0);

        let mut actuators = 1;
        if !scalar_actuators.is_empty() {
            actuators = scalar_actuators.len() as u32;
        } else if linear_actuators_count > 0 {
            actuators = linear_actuators_count;
        } else if let Some(vib_obj) = msgs.and_then(|m| m.get("VibrateCmd")) {
            actuators = vib_obj.get("FeatureCount").and_then(|f| f.as_u64()).unwrap_or(1) as u32;
        }

        DiscoveredDevice {
            index: idx,
            name,
            display_name,
            actuators_count: actuators.max(1),
            supports_scalar,
            supports_vibrate,
            supports_linear,
            supports_rotate,
            supports_battery,
            battery_sensor_index,
            linear_actuators_count,
            rotate_actuators_count,
            scalar_actuators,
            battery_level: None,
            enabled: true,
            latency_offset_ms: 0,
        }
    }

    fn resolve_active_devices(s: &mut parking_lot::RwLockWriteGuard<'_, IntifaceState>) {
        // Edge 2 resolution
        if let Some(manual_edge) = s.user_assigned_edge {
            s.edge_device_index = Some(manual_edge);
        } else {
            // Auto-detect by name
            let found = s.devices.iter().find(|d| {
                let l = d.name.to_lowercase();
                l.contains("edge") || l.contains("lvs-edge")
            });
            if let Some(dev) = found {
                s.edge_device_index = Some(dev.index);
            } else if !s.devices.is_empty() {
                s.edge_device_index = Some(s.devices[0].index);
            } else {
                s.edge_device_index = None;
            }
        }

        // Gush 2 resolution
        if let Some(manual_gush) = s.user_assigned_gush {
            s.gush_device_index = Some(manual_gush);
        } else {
            // Auto-detect by name
            let found = s.devices.iter().find(|d| {
                let l = d.name.to_lowercase();
                l.contains("gush") || l.contains("lvs-gush")
            });
            if let Some(dev) = found {
                s.gush_device_index = Some(dev.index);
            } else if s.devices.len() > 1 {
                if s.edge_device_index == Some(s.devices[0].index) {
                    s.gush_device_index = Some(s.devices[1].index);
                } else {
                    s.gush_device_index = Some(s.devices[0].index);
                }
            } else {
                s.gush_device_index = None;
            }
        }
    }

    pub fn start_scanning(&self) {
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::StartScanning { id });
        let mut s = self.state.write();
        s.is_scanning = true;
        Self::bump_revision(&mut s, &self.state_rev);
    }

    #[allow(dead_code)]
    pub fn stop_scanning(&self) {
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::StopScanning { id });
        let mut s = self.state.write();
        s.is_scanning = false;
        Self::bump_revision(&mut s, &self.state_rev);
    }

    pub fn set_user_assigned_edge(&self, idx: Option<u32>) {
        let mut s = self.state.write();
        s.user_assigned_edge = idx;
        Self::resolve_active_devices(&mut s);
        Self::bump_revision(&mut s, &self.state_rev);
    }

    pub fn set_user_assigned_gush(&self, idx: Option<u32>) {
        let mut s = self.state.write();
        s.user_assigned_gush = idx;
        Self::resolve_active_devices(&mut s);
        Self::bump_revision(&mut s, &self.state_rev);
    }

    pub fn set_device_enabled(&self, device_idx: u32, enabled: bool) {
        let mut should_stop = false;
        {
            let mut s = self.state.write();
            if let Some(d) = s.devices.iter_mut().find(|d| d.index == device_idx) {
                d.enabled = enabled;
                Self::bump_revision(&mut s, &self.state_rev);
                should_stop = !enabled;
            }
        }
        if should_stop {
            self.stop_device(device_idx);
        }
    }

    pub fn set_device_latency_offset(&self, device_idx: u32, offset_ms: i64) {
        let mut s = self.state.write();
        if let Some(d) = s.devices.iter_mut().find(|d| d.index == device_idx) {
            d.latency_offset_ms = offset_ms;
            Self::bump_revision(&mut s, &self.state_rev);
        }
    }

    pub fn get_device_latency_offset(&self, device_idx: u32) -> i64 {
        let s = self.state.read();
        s.devices
            .iter()
            .find(|d| d.index == device_idx)
            .map(|d| d.latency_offset_ms)
            .unwrap_or(0)
    }

    fn coalesce_wire_commands(batch: Vec<WireMsg>) -> Vec<WireMsg> {
        if batch.len() <= 1 {
            return batch;
        }
        let has_stop_all = batch.iter().any(WireMsg::is_stop_all);
        if has_stop_all {
            let mut result = Vec::new();
            let mut stop_all_seen = false;
            for cmd in batch.into_iter().rev() {
                if cmd.is_stop_all() {
                    if !stop_all_seen {
                        result.push(cmd);
                        stop_all_seen = true;
                    }
                } else if cmd.device_cmd_key().is_none() {
                    result.push(cmd);
                }
            }
            result.reverse();
            return result;
        }

        let mut seen_lanes: HashSet<(u32, DeviceCmdKind)> = HashSet::new();
        let mut retained = Vec::with_capacity(batch.len());
        for cmd in batch.into_iter().rev() {
            if let Some(lane) = cmd.device_cmd_key() {
                if seen_lanes.insert(lane) {
                    retained.push(cmd);
                }
            } else {
                retained.push(cmd);
            }
        }
        retained.reverse();
        retained
    }

    /// Coalesces a batch of queued commands per `(DeviceIndex, CmdKind)` to eliminate stale
    /// intermediate movements while keeping distinct axis types (e.g. Linear + Rotate + Scalar) intact.
    #[cfg(test)]
    pub fn coalesce_commands(batch: Vec<Value>) -> Vec<Value> {
        if batch.len() <= 1 {
            return batch;
        }

        let has_stop_all = batch.iter().any(|v| v.get("StopAllDevices").is_some());
        if has_stop_all {
            let mut result = Vec::new();
            let mut stop_all_seen = false;
            for cmd in batch.into_iter().rev() {
                if cmd.get("StopAllDevices").is_some() {
                    if !stop_all_seen {
                        result.push(cmd);
                        stop_all_seen = true;
                    }
                } else if Self::extract_device_cmd_key(&cmd).is_none() {
                    result.push(cmd);
                }
            }
            result.reverse();
            return result;
        }

        let mut seen_lanes: HashSet<(u32, DeviceCmdKind)> = HashSet::new();
        let mut retained = Vec::with_capacity(batch.len());

        for cmd in batch.into_iter().rev() {
            if let Some(lane) = Self::extract_device_cmd_key(&cmd) {
                if seen_lanes.insert(lane) {
                    retained.push(cmd);
                }
            } else {
                retained.push(cmd);
            }
        }

        retained.reverse();
        retained
    }

    /// Sends multi-axis LinearCmd vectors `(actuator_index, duration_ms, target_pos)` atomically.
    pub fn send_linear_vectors(&self, device_idx: u32, vectors: &[(u32, u32, f64)]) {
        if vectors.is_empty() {
            return;
        }
        let is_enabled = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| d.enabled && d.supports_linear)
                .unwrap_or(false)
        };
        if !is_enabled {
            return;
        }

        let vector_objs: Vec<LinearVector> = vectors
            .iter()
            .map(|&(index, duration_ms, pos)| LinearVector {
                index,
                duration: duration_ms.max(20),
                position: pos.clamp(0.0, 1.0),
            })
            .collect();

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::LinearCmd {
            id,
            device_index: device_idx,
            vectors: vector_objs,
        });
    }

    /// Sends a LinearCmd to move a linear actuator device to a target position (0.0..=1.0) over duration_ms.
    pub fn send_linear(&self, device_idx: u32, duration_ms: u32, target_pos: f64) {
        let is_enabled = {
            let s = self.state.read();
            s.devices.iter().find(|d| d.index == device_idx).map(|d| d.enabled).unwrap_or(true)
        };
        if !is_enabled {
            return;
        }

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::LinearCmd {
            id,
            device_index: device_idx,
            vectors: vec![LinearVector {
                index: 0,
                duration: duration_ms.max(20),
                position: target_pos.clamp(0.0, 1.0),
            }],
        });
    }

    /// Sends a RotateCmd to a device supporting rotational axis control (e.g. twist/spin).
    pub fn send_rotate(&self, device_idx: u32, actuator_idx: u32, speed: f64, clockwise: bool) {
        let allowed = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| d.enabled && d.supports_rotate)
                .unwrap_or(false)
        };
        if !allowed {
            return;
        }

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::RotateCmd {
            id,
            device_index: device_idx,
            rotations: vec![RotateEntry {
                index: actuator_idx,
                speed: speed.clamp(0.0, 1.0),
                clockwise,
            }],
        });
    }

    /// Sends a ScalarCmd targeting actuators matching `actuator_type` (e.g. `"Oscillate"`, `"Constrict"`, `"Inflate"`).
    /// Returns `true` if the device advertises at least one matching actuator.
    pub fn send_scalar_actuator(&self, device_idx: u32, actuator_type: &str, value: f32) -> bool {
        let matching_indices: Vec<(u32, String)> = {
            let s = self.state.read();
            let Some(dev) = s.devices.iter().find(|d| d.index == device_idx && d.enabled) else {
                return false;
            };
            dev.scalar_actuators
                .iter()
                .enumerate()
                .filter(|(_, t)| t.eq_ignore_ascii_case(actuator_type))
                .map(|(i, t)| (i as u32, t.clone()))
                .collect()
        };
        if matching_indices.is_empty() {
            return false;
        }

        let scalar_val = (value as f64).clamp(0.0, 1.0);
        let scalars: Vec<ScalarEntry> = matching_indices
            .into_iter()
            .map(|(index, actuator_type)| ScalarEntry {
                index,
                scalar: scalar_val,
                actuator_type,
            })
            .collect();

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::ScalarCmd {
            id,
            device_index: device_idx,
            scalars,
        });
        true
    }

    /// Sends dual-actuator vibration command (both motor 0 and motor 1) in one atomic message.
    pub fn send_vibrate_dual(&self, device_idx: u32, m0_speed: f32, m1_speed: f32) {
        let (is_enabled, supports_scalar) = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| (d.enabled, d.supports_scalar))
                .unwrap_or((true, true))
        };
        if !is_enabled {
            return;
        }

        let s0 = (m0_speed as f64).clamp(0.0, 1.0);
        let s1 = (m1_speed as f64).clamp(0.0, 1.0);
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = if supports_scalar {
            WireMsg::ScalarCmd {
                id,
                device_index: device_idx,
                scalars: vec![
                    ScalarEntry {
                        index: 0,
                        scalar: s0,
                        actuator_type: "Vibrate".to_string(),
                    },
                    ScalarEntry {
                        index: 1,
                        scalar: s1,
                        actuator_type: "Vibrate".to_string(),
                    },
                ],
            }
        } else {
            WireMsg::VibrateCmd {
                id,
                device_index: device_idx,
                speeds: vec![
                    VibrateEntry { index: 0, speed: s0 },
                    VibrateEntry { index: 1, speed: s1 },
                ],
            }
        };
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Sends single-actuator vibration command.
    pub fn send_vibrate_single(&self, device_idx: u32, actuator_idx: u32, speed: f32) {
        let (is_enabled, supports_scalar) = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| (d.enabled, d.supports_scalar))
                .unwrap_or((true, true))
        };
        if !is_enabled {
            return;
        }

        let s = (speed as f64).clamp(0.0, 1.0);
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = if supports_scalar {
            WireMsg::ScalarCmd {
                id,
                device_index: device_idx,
                scalars: vec![ScalarEntry {
                    index: actuator_idx,
                    scalar: s,
                    actuator_type: "Vibrate".to_string(),
                }],
            }
        } else {
            WireMsg::VibrateCmd {
                id,
                device_index: device_idx,
                speeds: vec![VibrateEntry {
                    index: actuator_idx,
                    speed: s,
                }],
            }
        };
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Drives all scalar (`Vibrate`, `Oscillate`, `Constrict`, `Inflate`, etc.) or legacy
    /// `Vibrate` actuators on an enabled device to maximum (`1.0`).
    pub fn send_device_scalars_max(&self, device_idx: u32) {
        let (is_enabled, supports_scalar, supports_vibrate, actuators_count, scalar_actuators) = {
            let s = self.state.read();
            let Some(dev) = s.devices.iter().find(|d| d.index == device_idx && d.enabled) else {
                return;
            };
            (
                dev.enabled,
                dev.supports_scalar,
                dev.supports_vibrate,
                dev.actuators_count,
                dev.scalar_actuators.clone(),
            )
        };
        if !is_enabled {
            return;
        }
        if supports_scalar && !scalar_actuators.is_empty() {
            let scalars: Vec<ScalarEntry> = scalar_actuators
                .into_iter()
                .enumerate()
                .map(|(i, actuator_type)| ScalarEntry {
                    index: i as u32,
                    scalar: 1.0,
                    actuator_type,
                })
                .collect();
            let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
            let _ = self.cmd_tx.try_send(WireMsg::ScalarCmd {
                id,
                device_index: device_idx,
                scalars,
            });
        } else if supports_vibrate {
            let count = actuators_count.max(1);
            let speeds: Vec<VibrateEntry> = (0..count)
                .map(|i| VibrateEntry {
                    index: i,
                    speed: 1.0,
                })
                .collect();
            let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
            let _ = self.cmd_tx.try_send(WireMsg::VibrateCmd {
                id,
                device_index: device_idx,
                speeds,
            });
        }
    }

    /// Stops a single device immediately.
    pub fn stop_device(&self, device_idx: u32) {
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(WireMsg::StopDeviceCmd {
            id,
            device_index: device_idx,
        });
    }

    /// Emergency panic: stops all devices immediately without queueing redundant stop batches.
    pub fn emergency_stop_all(&self) {
        debug_log(
            LogSubsystem::Intiface,
            LogLevel::Warn,
            "Emergency stop all devices requested".to_string(),
        );
        self.stop_requested.store(true, Ordering::SeqCst);
        self.stop_notify.notify_waiters();
    }

    pub fn get_state(&self) -> IntifaceState {
        self.state.read().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_lovense_device_resolution() {
        let state = IntifaceState {
            devices: vec![
                DiscoveredDevice {
                    index: 0,
                    name: "LVS-Edge2".to_string(),
                    display_name: "Edge 2".to_string(),
                    actuators_count: 2,
                    supports_scalar: true,
                    supports_vibrate: true,
                    supports_linear: false,
                    supports_rotate: false,
                    supports_battery: true,
                    battery_sensor_index: Some(0),
                    battery_level: Some(0.85),
                    enabled: true,
                    latency_offset_ms: 0,
                    ..Default::default()
                },
                DiscoveredDevice {
                    index: 1,
                    name: "LVS-Gush2".to_string(),
                    display_name: "Gush 2".to_string(),
                    actuators_count: 1,
                    supports_scalar: true,
                    supports_vibrate: true,
                    supports_linear: false,
                    supports_rotate: false,
                    supports_battery: false,
                    battery_level: None,
                    enabled: true,
                    latency_offset_ms: 0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let state_rw = Arc::new(RwLock::new(state));
        {
            let mut s = state_rw.write();
            IntifaceClient::resolve_active_devices(&mut s);
            assert_eq!(s.edge_device_index, Some(0));
            assert_eq!(s.gush_device_index, Some(1));
        }

        // Test manual override
        {
            let mut s = state_rw.write();
            s.user_assigned_edge = Some(1);
            s.user_assigned_gush = Some(0);
            IntifaceClient::resolve_active_devices(&mut s);
            assert_eq!(s.edge_device_index, Some(1));
            assert_eq!(s.gush_device_index, Some(0));
        }
    }

    #[test]
    fn test_coalesce_commands_deduplication() {
        let batch = vec![
            json!({ "ScalarCmd": { "Id": 1, "DeviceIndex": 0, "Scalars": [{ "Index": 0, "Scalar": 0.2 }] } }),
            json!({ "ScalarCmd": { "Id": 2, "DeviceIndex": 0, "Scalars": [{ "Index": 0, "Scalar": 0.5 }] } }),
            json!({ "ScalarCmd": { "Id": 3, "DeviceIndex": 1, "Scalars": [{ "Index": 0, "Scalar": 0.8 }] } }),
            json!({ "ScalarCmd": { "Id": 4, "DeviceIndex": 0, "Scalars": [{ "Index": 0, "Scalar": 1.0 }] } }),
        ];

        let coalesced = IntifaceClient::coalesce_commands(batch);
        assert_eq!(coalesced.len(), 2);
        assert_eq!(coalesced[0]["ScalarCmd"]["DeviceIndex"], 1);
        assert_eq!(coalesced[0]["ScalarCmd"]["Id"], 3);
        assert_eq!(coalesced[1]["ScalarCmd"]["DeviceIndex"], 0);
        assert_eq!(coalesced[1]["ScalarCmd"]["Id"], 4);
    }

    #[test]
    fn test_coalesce_commands_stop_all_priority() {
        let batch = vec![
            json!({ "ScalarCmd": { "Id": 1, "DeviceIndex": 0, "Scalars": [{ "Index": 0, "Scalar": 0.5 }] } }),
            json!({ "StopAllDevices": { "Id": 9999 } }),
            json!({ "ScalarCmd": { "Id": 2, "DeviceIndex": 0, "Scalars": [{ "Index": 0, "Scalar": 0.8 }] } }),
        ];

        let coalesced = IntifaceClient::coalesce_commands(batch);
        assert_eq!(coalesced.len(), 1);
        assert!(coalesced[0].get("StopAllDevices").is_some());
    }

    #[test]
    fn test_battery_sensor_read_cmd_is_not_double_wrapped() {
        let cmd = IntifaceClient::build_sensor_read_cmd(77, 1, 2);
        assert!(cmd.is_object(), "SensorReadCmd item must be a JSON object");
        assert_eq!(cmd["SensorReadCmd"]["Id"], 77);
        assert_eq!(cmd["SensorReadCmd"]["DeviceIndex"], 1);
        assert_eq!(cmd["SensorReadCmd"]["SensorIndex"], 2);
        assert_eq!(cmd["SensorReadCmd"]["SensorType"], "Battery");

        let wire_msg = Value::Array(vec![cmd]);
        assert!(wire_msg[0].is_object(), "Wire array must contain objects, not nested arrays");
    }

    #[test]
    fn test_config_overrides_restored_on_device_list_and_added() {
        let mut cfg = crate::config::AppConfig::default();
        cfg.disabled_devices.insert("LVS-Edge2".to_string());
        cfg.device_offsets_ms.insert("OSR2".to_string(), -45);
        let cfg_arc = Arc::new(RwLock::new(cfg));
        let state = Arc::new(RwLock::new(IntifaceState::default()));

        let device_list_msg = json!([{
            "DeviceList": {
                "Id": 2,
                "Devices": [
                    {
                        "DeviceIndex": 0,
                        "DeviceName": "LVS-Edge2",
                        "DeviceMessages": {
                            "ScalarCmd": [
                                { "ActuatorType": "Vibrate" },
                                { "ActuatorType": "Vibrate" }
                            ],
                            "SensorReadCmd": [
                                { "SensorIndex": 0, "SensorType": "RSSI" },
                                { "SensorIndex": 1, "SensorType": "Battery" }
                            ]
                        }
                    }
                ]
            }
        }]);

        let battery_targets =
            IntifaceClient::handle_incoming_message(&device_list_msg, &state, Some(&cfg_arc));
        assert_eq!(battery_targets, vec![(0, 1)]);

        {
            let s = state.read();
            assert!(!s.devices[0].enabled, "disabled_devices override must persist");
            assert_eq!(s.devices[0].battery_sensor_index, Some(1));
        }

        let dev_added_msg = json!([{
            "DeviceAdded": {
                "DeviceIndex": 1,
                "DeviceName": "OSR2",
                "DeviceMessages": {
                    "LinearCmd": [{}, {}, {}],
                    "RotateCmd": [{}]
                }
            }
        }]);
        IntifaceClient::handle_incoming_message(&dev_added_msg, &state, Some(&cfg_arc));
        let s = state.read();
        let osr = s.devices.iter().find(|d| d.index == 1).unwrap();
        assert!(osr.enabled);
        assert_eq!(osr.latency_offset_ms, -45);
        assert_eq!(osr.linear_actuators_count, 3);
        assert_eq!(osr.rotate_actuators_count, 1);
    }

    #[test]
    fn test_coalesce_preserves_multi_axis_combo_device_lanes() {
        let batch = vec![
            json!({ "LinearCmd": { "Id": 1, "DeviceIndex": 0, "Vectors": [] } }),
            json!({ "ScalarCmd": { "Id": 2, "DeviceIndex": 0, "Scalars": [] } }),
            json!({ "RotateCmd": { "Id": 3, "DeviceIndex": 0, "Rotations": [] } }),
            json!({ "LinearCmd": { "Id": 4, "DeviceIndex": 0, "Vectors": [] } }),
        ];
        let coalesced = IntifaceClient::coalesce_commands(batch);
        assert_eq!(coalesced.len(), 3);
        assert_eq!(coalesced[0]["ScalarCmd"]["Id"], 2);
        assert_eq!(coalesced[1]["RotateCmd"]["Id"], 3);
        assert_eq!(coalesced[2]["LinearCmd"]["Id"], 4);

        let wire_sample = WireMsg::ScalarCmd {
            id: 42,
            device_index: 1,
            scalars: vec![ScalarEntry {
                index: 0,
                scalar: 0.75,
                actuator_type: "Vibrate".to_string(),
            }],
        };
        let v = serde_json::to_value(&wire_sample).unwrap();
        assert_eq!(v["ScalarCmd"]["Id"], 42);
        assert_eq!(v["ScalarCmd"]["DeviceIndex"], 1);
        assert_eq!(v["ScalarCmd"]["Scalars"][0]["ActuatorType"], "Vibrate");
    }
}
