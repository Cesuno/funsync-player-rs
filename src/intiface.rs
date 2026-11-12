use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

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
    cmd_tx: mpsc::Sender<Value>,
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
    pub fn new(server_url: String) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(RwLock::new(IntifaceState::default()));
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<Value>(256);
        let server_url = Arc::new(RwLock::new(server_url));
        let reconnect_notify = Arc::new(tokio::sync::Notify::new());
        let stop_notify = Arc::new(tokio::sync::Notify::new());
        let stop_requested = Arc::new(AtomicBool::new(false));
        let config_ref: Arc<RwLock<Option<Arc<RwLock<crate::config::AppConfig>>>>> =
            Arc::new(RwLock::new(None));
        let is_running = Arc::new(AtomicBool::new(true));

        let client = Arc::new(Self {
            state: state.clone(),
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
            let mut reconnect_attempt = 0;
            let battery_poll_id = Arc::new(AtomicU32::new(50_000));
            while is_running.load(Ordering::Relaxed) {
                // Discard any stale actuator commands accumulated while disconnected
                // so reconnecting never replays outdated motion bursts.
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
                }

                // Attempt connection
                match connect_async(&current_url).await {
                    Ok((ws_stream, _)) => {
                        reconnect_attempt = 0;
                        {
                            let mut s = state.write();
                            s.connected = true;
                            s.status = ConnectionStatus::Connected;
                            s.last_error = None;
                        }

                        let (mut write, mut read) = ws_stream.split();

                        // 1. Handshake: RequestServerInfo
                        let handshake = json!([{
                            "RequestServerInfo": {
                                "Id": 1,
                                "ClientName": "FunSync-Player-RS",
                                "MessageVersion": 3
                            }
                        }]);
                        let _ = write.send(Message::Text(handshake.to_string().into())).await;

                        // 2. Request device list
                        let req_devs = json!([{
                            "RequestDeviceList": { "Id": 2 }
                        }]);
                        let _ = write.send(Message::Text(req_devs.to_string().into())).await;

                        // 3. Start scanning for Bluetooth devices automatically
                        let start_scan = json!([{
                            "StartScanning": { "Id": 3 }
                        }]);
                        let _ = write.send(Message::Text(start_scan.to_string().into())).await;
                        state.write().is_scanning = true;

                        let mut ping_interval = tokio::time::interval(Duration::from_secs(3));
                        let mut battery_interval = tokio::time::interval(Duration::from_secs(30));
                        let mut watchdog_interval = tokio::time::interval(Duration::from_millis(40));

                        let mut pending_in_flight: HashMap<u32, u32> = HashMap::new(); // msg_id -> device_index
                        let mut busy_devices: HashSet<u32> = HashSet::new(); // device_index set currently awaiting BLE ack
                        let mut device_last_sent: HashMap<u32, Instant> = HashMap::new();
                        let mut pending_by_device: HashMap<u32, Value> = HashMap::new();
                        let mut last_ping_sent: Option<Instant> = None;

                        loop {
                            if stop_requested.swap(false, Ordering::SeqCst) {
                                pending_by_device.clear();
                                busy_devices.clear();
                                pending_in_flight.clear();
                                device_last_sent.clear();
                                let stop_batch = Self::build_stop_all_batch(&state);
                                if write.send(Message::Text(stop_batch.to_string().into())).await.is_err() {
                                    break;
                                }
                            }

                            tokio::select! {
                                _ = stop_notify.notified() => {
                                    pending_by_device.clear();
                                    busy_devices.clear();
                                    pending_in_flight.clear();
                                    device_last_sent.clear();
                                    stop_requested.store(false, Ordering::SeqCst);
                                    let stop_batch = Self::build_stop_all_batch(&state);
                                    if write.send(Message::Text(stop_batch.to_string().into())).await.is_err() {
                                        break;
                                    }
                                }
                                Some(msg) = read.next() => {
                                    match msg {
                                        Ok(Message::Text(text)) => {
                                            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                                                let cfg_guard = config_ref.read().clone();
                                                let new_battery_targets = Self::handle_incoming_message(
                                                    &val,
                                                    &state,
                                                    cfg_guard.as_ref(),
                                                );
                                                for (dev_idx, sensor_idx) in new_battery_targets {
                                                    let poll_id = battery_poll_id.fetch_add(1, Ordering::Relaxed);
                                                    let cmd = Self::build_sensor_read_cmd(poll_id, dev_idx, sensor_idx);
                                                    let wrapped = Value::Array(vec![cmd]);
                                                    let _ = write.send(Message::Text(wrapped.to_string().into())).await;
                                                }

                                                // Check for "Ok" responses to release busy devices
                                                if let Some(arr) = val.as_array() {
                                                    for item in arr {
                                                        if let Some(ok_obj) = item.get("Ok") {
                                                            if let Some(id) = ok_obj.get("Id").and_then(|i| i.as_u64()).map(|i| i as u32) {
                                                                if id == 999 {
                                                                    if let Some(sent) = last_ping_sent.take() {
                                                                        let rtt = sent.elapsed().as_millis().min(9999) as u32;
                                                                        let mut s = state.write();
                                                                        let prev_ping = s.ping_ms.unwrap_or(rtt);
                                                                        let jitter = if rtt > prev_ping { rtt - prev_ping } else { prev_ping - rtt };
                                                                        s.ping_ms = Some(((prev_ping as u64 * 3 + rtt as u64) / 4) as u32);
                                                                        let prev_jitter = s.jitter_ms.unwrap_or(jitter);
                                                                        s.jitter_ms = Some(((prev_jitter as u64 * 3 + jitter as u64) / 4) as u32);
                                                                    }
                                                                }
                                                                if let Some(dev_idx) = pending_in_flight.remove(&id) {
                                                                    busy_devices.remove(&dev_idx);

                                                                    // Dispatch queued pending command for this device immediately
                                                                    if let Some(next_cmd) = pending_by_device.remove(&dev_idx) {
                                                                        let next_id = Self::extract_device_cmd_id(&next_cmd);
                                                                        pending_in_flight.insert(next_id, dev_idx);
                                                                        busy_devices.insert(dev_idx);
                                                                        device_last_sent.insert(dev_idx, Instant::now());

                                                                        let wrapped = Value::Array(vec![next_cmd]);
                                                                        let _ = write.send(Message::Text(wrapped.to_string().into())).await;
                                                                    }
                                                                }
                                                            }
                                                        } else if let Some(err_obj) = item.get("Error") {
                                                            if let Some(id) = err_obj.get("Id").and_then(|i| i.as_u64()).map(|i| i as u32) {
                                                                if let Some(dev_idx) = pending_in_flight.remove(&id) {
                                                                    busy_devices.remove(&dev_idx);
                                                                }
                                                            }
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

                                    let has_stop_all = batch.iter().any(|c| c.get("StopAllDevices").is_some());
                                    if has_stop_all {
                                        // Emergency stop: flush queues, reset busy flags, and halt all hardware immediately
                                        pending_by_device.clear();
                                        busy_devices.clear();
                                        pending_in_flight.clear();
                                        device_last_sent.clear();
                                        stop_requested.store(false, Ordering::SeqCst);

                                        let stop_batch = Self::build_stop_all_batch(&state);
                                        if write.send(Message::Text(stop_batch.to_string().into())).await.is_err() {
                                            break;
                                        }
                                        continue;
                                    }

                                    // Coalesce stale actuator commands per device before pacing
                                    let batch = Self::coalesce_commands(batch);

                                    // Process commands in batch
                                    for item in batch {
                                        if item.get("SensorReadCmd").is_some() {
                                            let wrapped = Value::Array(vec![item]);
                                            if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                                break;
                                            }
                                            continue;
                                        }

                                        let dev_idx = Self::extract_device_cmd_index(&item);

                                        if let Some(d) = dev_idx {
                                            if item.get("StopDeviceCmd").is_some() {
                                                pending_by_device.remove(&d);
                                                busy_devices.remove(&d);
                                                pending_in_flight.retain(|_, &mut dev| dev != d);
                                                let wrapped = Value::Array(vec![item]);
                                                if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                                    break;
                                                }
                                            } else if busy_devices.contains(&d) {
                                                // Device is currently busy transmitting previous command to Bluetooth hardware.
                                                // Store latest requested target; do NOT send to Intiface to prevent buffer bloat
                                                pending_by_device.insert(d, item);
                                            } else {
                                                let msg_id = Self::extract_device_cmd_id(&item);
                                                pending_in_flight.insert(msg_id, d);
                                                busy_devices.insert(d);
                                                device_last_sent.insert(d, Instant::now());

                                                let wrapped = Value::Array(vec![item]);
                                                if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                                    break;
                                                }
                                            }
                                        } else {
                                            // Other commands (StartScanning, Ping, etc.)
                                            let wrapped = Value::Array(vec![item]);
                                            if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                _ = watchdog_interval.tick() => {
                                    let now = Instant::now();
                                    let timed_out: Vec<u32> = busy_devices
                                        .iter()
                                        .filter(|&&d| {
                                            device_last_sent.get(&d).map_or(false, |&t| now.duration_since(t) >= Duration::from_millis(150))
                                        })
                                        .copied()
                                        .collect();

                                    for d in timed_out {
                                        busy_devices.remove(&d);
                                        pending_in_flight.retain(|_, &mut dev| dev != d);
                                        if let Some(next_cmd) = pending_by_device.remove(&d) {
                                            let next_id = Self::extract_device_cmd_id(&next_cmd);
                                            pending_in_flight.insert(next_id, d);
                                            busy_devices.insert(d);
                                            device_last_sent.insert(d, Instant::now());

                                            let wrapped = Value::Array(vec![next_cmd]);
                                            if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                _ = ping_interval.tick() => {
                                    last_ping_sent = Some(Instant::now());
                                    let ping_cmd = json!([{
                                        "Ping": { "Id": 999 }
                                    }]);
                                    let _ = write.send(Message::Text(ping_cmd.to_string().into())).await;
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
                                        let cmd = Self::build_sensor_read_cmd(poll_id, dev_idx, sensor_idx);
                                        let wrapped = Value::Array(vec![cmd]);
                                        if write.send(Message::Text(wrapped.to_string().into())).await.is_err() {
                                            break;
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
                        }
                    }
                    Err(e) => {
                        reconnect_attempt += 1;
                        while cmd_rx.try_recv().is_ok() {}
                        {
                            let mut s = state.write();
                            s.connected = false;
                            s.status = ConnectionStatus::Disconnected;
                            s.last_error = Some(format!("Could not connect to {}: {}", current_url, e));
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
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

    pub fn set_config(&self, config: Arc<RwLock<crate::config::AppConfig>>) {
        *self.config_ref.write() = Some(config.clone());
        let cfg_snapshot = config.read().clone();
        self.apply_config(&cfg_snapshot);
    }

    pub fn apply_config(&self, cfg: &crate::config::AppConfig) {
        let mut s = self.state.write();
        Self::apply_config_overrides(&mut s, cfg);
        Self::resolve_active_devices(&mut s);
    }

    pub fn set_server_url(&self, new_url: String) {
        *self.server_url.write() = new_url;
        self.reconnect_notify.notify_waiters();
    }

    fn extract_device_cmd_id(item: &Value) -> u32 {
        item.get("ScalarCmd")
            .or_else(|| item.get("LinearCmd"))
            .or_else(|| item.get("VibrateCmd"))
            .or_else(|| item.get("RotateCmd"))
            .and_then(|o| o.get("Id"))
            .and_then(|i| i.as_u64())
            .unwrap_or(0) as u32
    }

    fn extract_device_cmd_index(item: &Value) -> Option<u32> {
        item.get("ScalarCmd")
            .or_else(|| item.get("LinearCmd"))
            .or_else(|| item.get("VibrateCmd"))
            .or_else(|| item.get("RotateCmd"))
            .or_else(|| item.get("StopDeviceCmd"))
            .and_then(|o| o.get("DeviceIndex"))
            .and_then(|i| i.as_u64())
            .map(|i| i as u32)
    }

    fn build_stop_all_batch(state: &Arc<RwLock<IntifaceState>>) -> Value {
        let mut stop_batch = vec![json!({ "StopAllDevices": { "Id": 9999 } })];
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
            stop_batch.push(json!({
                "StopDeviceCmd": {
                    "Id": 9998,
                    "DeviceIndex": dev_idx
                }
            }));
            let scalars: Vec<Value> = if !scalar_types.is_empty() {
                scalar_types
                    .into_iter()
                    .enumerate()
                    .map(|(i, act_type)| {
                        json!({ "Index": i, "Scalar": 0.0, "ActuatorType": act_type })
                    })
                    .collect()
            } else if has_dual_fallback {
                vec![
                    json!({ "Index": 0, "Scalar": 0.0, "ActuatorType": "Vibrate" }),
                    json!({ "Index": 1, "Scalar": 0.0, "ActuatorType": "Vibrate" }),
                ]
            } else {
                vec![json!({ "Index": 0, "Scalar": 0.0, "ActuatorType": "Vibrate" })]
            };
            stop_batch.push(json!({
                "ScalarCmd": {
                    "Id": 9997,
                    "DeviceIndex": dev_idx,
                    "Scalars": scalars
                }
            }));
            if supports_rotate {
                stop_batch.push(json!({
                    "RotateCmd": {
                        "Id": 9996,
                        "DeviceIndex": dev_idx,
                        "Rotations": [{ "Index": 0, "Speed": 0.0, "Clockwise": true }]
                    }
                }));
            }
        }
        Value::Array(stop_batch)
    }

    pub fn build_sensor_read_cmd(msg_id: u32, device_idx: u32, sensor_idx: u32) -> Value {
        json!({
            "SensorReadCmd": {
                "Id": msg_id,
                "DeviceIndex": device_idx,
                "SensorIndex": sensor_idx,
                "SensorType": "Battery"
            }
        })
    }

    fn apply_config_overrides(
        s: &mut IntifaceState,
        cfg: &crate::config::AppConfig,
    ) {
        for d in &mut s.devices {
            d.enabled = !cfg.disabled_devices.contains(&d.name);
            d.latency_offset_ms = cfg.device_offsets_ms.get(&d.name).copied().unwrap_or(0);
        }
    }

    /// Processes incoming Intiface server messages and returns `(device_index, battery_sensor_index)`
    /// pairs that should be polled immediately for initial battery readings.
    fn handle_incoming_message(
        val: &Value,
        state: &Arc<RwLock<IntifaceState>>,
        config_ref: Option<&Arc<RwLock<crate::config::AppConfig>>>,
    ) -> Vec<(u32, u32)> {
        let mut battery_probes = Vec::new();
        if let Some(arr) = val.as_array() {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    if let Some(server_info) = obj.get("ServerInfo") {
                        let name = server_info.get("ServerName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Intiface")
                            .to_string();
                        state.write().server_name = name;
                    } else if let Some(dev_list) = obj.get("DeviceList") {
                        if let Some(devices) = dev_list.get("Devices").and_then(|d| d.as_array()) {
                            let cfg_snapshot = config_ref.map(|c| c.read().clone());
                            let mut s = state.write();
                            s.devices.clear();
                            for dev in devices {
                                let d = Self::parse_device(dev);
                                if d.supports_battery {
                                    battery_probes.push((d.index, d.battery_sensor_index.unwrap_or(0)));
                                }
                                s.devices.push(d);
                            }
                            if let Some(ref cfg) = cfg_snapshot {
                                Self::apply_config_overrides(&mut s, cfg);
                            }
                            Self::resolve_active_devices(&mut s);
                        }
                    } else if let Some(dev_added) = obj.get("DeviceAdded") {
                        let cfg_snapshot = config_ref.map(|c| c.read().clone());
                        let mut s = state.write();
                        let d = Self::parse_device(dev_added);
                        if d.supports_battery {
                            battery_probes.push((d.index, d.battery_sensor_index.unwrap_or(0)));
                        }
                        s.devices.retain(|existing| existing.index != d.index);
                        s.devices.push(d);
                        if let Some(ref cfg) = cfg_snapshot {
                            Self::apply_config_overrides(&mut s, cfg);
                        }
                        Self::resolve_active_devices(&mut s);
                    } else if let Some(dev_removed) = obj.get("DeviceRemoved") {
                        if let Some(idx) = dev_removed.get("DeviceIndex").and_then(|i| i.as_u64()) {
                            let mut s = state.write();
                            s.devices.retain(|d| d.index != idx as u32);
                            Self::resolve_active_devices(&mut s);
                        }
                    } else if obj.get("ScanningFinished").is_some() {
                        state.write().is_scanning = false;
                    } else if let Some(reading) = obj.get("SensorReading") {
                        if let Some(idx) = reading.get("DeviceIndex").and_then(|i| i.as_u64()) {
                            let s_type = reading.get("SensorType").and_then(|t| t.as_str()).unwrap_or("");
                            if s_type.eq_ignore_ascii_case("battery") {
                                if let Some(data) = reading.get("Data").and_then(|d| d.as_array()).and_then(|a| a.first()).and_then(|v| v.as_f64()) {
                                    let mut s = state.write();
                                    if let Some(dev) = s.devices.iter_mut().find(|d| d.index == idx as u32) {
                                        let level = if data > 1.0 { (data / 100.0) as f32 } else { data as f32 };
                                        dev.battery_level = Some(level.clamp(0.0, 1.0));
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
                        .map_or(false, |t| t.eq_ignore_ascii_case("battery"));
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
        let cmd = json!({
            "StartScanning": { "Id": id }
        });
        let _ = self.cmd_tx.try_send(cmd);
        self.state.write().is_scanning = true;
    }

    #[allow(dead_code)]
    pub fn stop_scanning(&self) {
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = json!({
            "StopScanning": { "Id": id }
        });
        let _ = self.cmd_tx.try_send(cmd);
        self.state.write().is_scanning = false;
    }

    pub fn set_user_assigned_edge(&self, idx: Option<u32>) {
        let mut s = self.state.write();
        s.user_assigned_edge = idx;
        Self::resolve_active_devices(&mut s);
    }

    pub fn set_user_assigned_gush(&self, idx: Option<u32>) {
        let mut s = self.state.write();
        s.user_assigned_gush = idx;
        Self::resolve_active_devices(&mut s);
    }

    pub fn set_device_enabled(&self, device_idx: u32, enabled: bool) {
        let mut s = self.state.write();
        if let Some(d) = s.devices.iter_mut().find(|d| d.index == device_idx) {
            d.enabled = enabled;
            if !enabled {
                drop(s);
                self.stop_device(device_idx);
            }
        }
    }

    pub fn set_device_latency_offset(&self, device_idx: u32, offset_ms: i64) {
        let mut s = self.state.write();
        if let Some(d) = s.devices.iter_mut().find(|d| d.index == device_idx) {
            d.latency_offset_ms = offset_ms;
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

    pub fn poll_battery(&self, device_idx: u32) {
        let sensor_idx = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .and_then(|d| d.battery_sensor_index)
                .unwrap_or(0)
        };
        let msg_id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = Self::build_sensor_read_cmd(msg_id, device_idx, sensor_idx);
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Coalesces a batch of queued commands to eliminate stale intermediate movements,
    /// prevent BLE buffer bloat, and ensure stop commands execute instantaneously.
    pub fn coalesce_commands(batch: Vec<Value>) -> Vec<Value> {
        if batch.len() <= 1 {
            return batch;
        }

        // 1. If StopAllDevices is present, it supersedes all actuator commands.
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
                } else if Self::extract_device_cmd_index(&cmd).is_none() {
                    result.push(cmd);
                }
            }
            result.reverse();
            return result;
        }

        // 2. Otherwise, retain only the newest command per device index
        let mut seen_device_actions = std::collections::HashSet::new();
        let mut retained = Vec::new();

        for cmd in batch.into_iter().rev() {
            if let Some(idx) = Self::extract_device_cmd_index(&cmd) {
                if seen_device_actions.insert(idx) {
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

        let vector_objs: Vec<Value> = vectors
            .iter()
            .map(|&(idx, duration_ms, pos)| {
                json!({
                    "Index": idx,
                    "Duration": duration_ms.max(20),
                    "Position": pos.clamp(0.0, 1.0)
                })
            })
            .collect();

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = json!({
            "LinearCmd": {
                "Id": id,
                "DeviceIndex": device_idx,
                "Vectors": vector_objs
            }
        });
        let _ = self.cmd_tx.try_send(cmd);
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

        let pos = target_pos.clamp(0.0, 1.0);
        let dur = duration_ms.max(20);
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = json!({
            "LinearCmd": {
                "Id": id,
                "DeviceIndex": device_idx,
                "Vectors": [
                    {
                        "Index": 0,
                        "Duration": dur,
                        "Position": pos
                    }
                ]
            }
        });
        let _ = self.cmd_tx.try_send(cmd);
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
        let cmd = json!({
            "RotateCmd": {
                "Id": id,
                "DeviceIndex": device_idx,
                "Rotations": [
                    {
                        "Index": actuator_idx,
                        "Speed": speed.clamp(0.0, 1.0),
                        "Clockwise": clockwise
                    }
                ]
            }
        });
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Sends a ScalarCmd targeting actuators matching `actuator_type` (e.g. `"Oscillate"`, `"Constrict"`, `"Inflate"`).
    /// Returns `true` if the device advertises at least one matching actuator.
    pub fn send_scalar_actuator(&self, device_idx: u32, actuator_type: &str, value: f32) -> bool {
        let matching_indices: Vec<(usize, String)> = {
            let s = self.state.read();
            let Some(dev) = s.devices.iter().find(|d| d.index == device_idx && d.enabled) else {
                return false;
            };
            dev.scalar_actuators
                .iter()
                .enumerate()
                .filter(|(_, t)| t.eq_ignore_ascii_case(actuator_type))
                .map(|(i, t)| (i, t.clone()))
                .collect()
        };
        if matching_indices.is_empty() {
            return false;
        }

        let scalar_val = (value as f64).clamp(0.0, 1.0);
        let scalars: Vec<Value> = matching_indices
            .into_iter()
            .map(|(i, act)| {
                json!({
                    "Index": i,
                    "Scalar": scalar_val,
                    "ActuatorType": act
                })
            })
            .collect();

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = json!({
            "ScalarCmd": {
                "Id": id,
                "DeviceIndex": device_idx,
                "Scalars": scalars
            }
        });
        let _ = self.cmd_tx.try_send(cmd);
        true
    }

    /// Sends dual-actuator vibration command (both motor 0 and motor 1) in one atomic message.
    pub fn send_vibrate_dual(&self, device_idx: u32, m0_speed: f32, m1_speed: f32) {
        let is_enabled = {
            let s = self.state.read();
            s.devices.iter().find(|d| d.index == device_idx).map(|d| d.enabled).unwrap_or(true)
        };
        if !is_enabled {
            return;
        }

        let s0 = (m0_speed as f64).clamp(0.0, 1.0);
        let s1 = (m1_speed as f64).clamp(0.0, 1.0);

        let supports_scalar = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| d.supports_scalar)
                .unwrap_or(true)
        };

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = if supports_scalar {
            json!({
                "ScalarCmd": {
                    "Id": id,
                    "DeviceIndex": device_idx,
                    "Scalars": [
                        {
                            "Index": 0,
                            "Scalar": s0,
                            "ActuatorType": "Vibrate"
                        },
                        {
                            "Index": 1,
                            "Scalar": s1,
                            "ActuatorType": "Vibrate"
                        }
                    ]
                }
            })
        } else {
            json!({
                "VibrateCmd": {
                    "Id": id,
                    "DeviceIndex": device_idx,
                    "Speeds": [
                        { "Index": 0, "Speed": s0 },
                        { "Index": 1, "Speed": s1 }
                    ]
                }
            })
        };
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Sends single-actuator vibration command.
    pub fn send_vibrate_single(&self, device_idx: u32, actuator_idx: u32, speed: f32) {
        let is_enabled = {
            let s = self.state.read();
            s.devices.iter().find(|d| d.index == device_idx).map(|d| d.enabled).unwrap_or(true)
        };
        if !is_enabled {
            return;
        }

        let s = (speed as f64).clamp(0.0, 1.0);

        let supports_scalar = {
            let s = self.state.read();
            s.devices
                .iter()
                .find(|d| d.index == device_idx)
                .map(|d| d.supports_scalar)
                .unwrap_or(true)
        };

        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let cmd = if supports_scalar {
            json!({
                "ScalarCmd": {
                    "Id": id,
                    "DeviceIndex": device_idx,
                    "Scalars": [
                        {
                            "Index": actuator_idx,
                            "Scalar": s,
                            "ActuatorType": "Vibrate"
                        }
                    ]
                }
            })
        } else {
            json!({
                "VibrateCmd": {
                    "Id": id,
                    "DeviceIndex": device_idx,
                    "Speeds": [
                        { "Index": actuator_idx, "Speed": s }
                    ]
                }
            })
        };
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Stops a single device immediately.
    pub fn stop_device(&self, device_idx: u32) {
        let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(json!({
            "StopDeviceCmd": {
                "Id": id,
                "DeviceIndex": device_idx
            }
        }));
    }

    /// Emergency panic: stops all devices immediately, bypassing channel fullness.
    pub fn emergency_stop_all(&self) {
        self.stop_requested.store(true, Ordering::SeqCst);
        self.stop_notify.notify_waiters();
        let id_all = self.msg_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.cmd_tx.try_send(json!({
            "StopAllDevices": { "Id": id_all }
        }));
        let s = self.state.read();
        for dev in &s.devices {
            let id = self.msg_id.fetch_add(1, Ordering::Relaxed);
            let _ = self.cmd_tx.try_send(json!({
                "StopDeviceCmd": {
                    "Id": id,
                    "DeviceIndex": dev.index
                }
            }));
        }
    }

    pub fn get_state(&self) -> IntifaceState {
        self.state.read().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lovense_device_resolution() {
        let mut state = IntifaceState::default();
        state.devices = vec![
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
        ];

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
}
