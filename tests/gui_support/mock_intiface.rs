use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Default)]
pub struct RecordedIntifacePackets {
    pub handshakes: usize,
    pub nonzero_scalar_cmds: usize,
    pub zero_scalar_cmds: usize,
    pub stop_all_cmds: usize,
    pub last_scalar_speeds: Vec<f64>,
}

pub struct MockIntifaceServer {
    pub url: String,
    pub recorded: Arc<Mutex<RecordedIntifacePackets>>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl MockIntifaceServer {
    pub fn start(rt: &tokio::runtime::Runtime) -> Self {
        let recorded = Arc::new(Mutex::new(RecordedIntifacePackets::default()));
        let rec_clone = recorded.clone();
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<std::net::SocketAddr>();
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

        rt.spawn(async move {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock intiface WS");
            let addr = listener.local_addr().expect("local addr");
            let _ = addr_tx.send(addr);

            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let Ok((stream, _)) = accept_res else { continue };
                        let rec = rec_clone.clone();
                        tokio::spawn(async move {
                            let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                                return;
                            };
                            let (mut write, mut read) = ws.split();
                            while let Some(Ok(msg)) = read.next().await {
                                let Message::Text(txt) = msg else { continue };
                                let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&txt) else {
                                    continue;
                                };
                                let mut replies: Vec<Value> = Vec::new();
                                for item in items {
                                    let Some(obj) = item.as_object() else { continue };
                                    if let Some(req) = obj.get("RequestServerInfo") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(1);
                                        rec.lock().handshakes += 1;
                                        replies.push(json!({
                                            "ServerInfo": {
                                                "Id": id,
                                                "ServerName": "Mock Intiface Engine",
                                                "MessageVersion": 3,
                                                "MaxPingTime": 0
                                            }
                                        }));
                                    } else if let Some(req) = obj.get("RequestDeviceList") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(2);
                                        replies.push(json!({
                                            "DeviceList": {
                                                "Id": id,
                                                "Devices": [
                                                    {
                                                        "DeviceName": "Lovense Edge 2",
                                                        "DeviceIndex": 0,
                                                        "DeviceMessages": {
                                                            "ScalarCmd": [
                                                                { "FeatureDescriptor": "Motor 1", "StepCount": 20, "ActuatorType": "Vibrate" },
                                                                { "FeatureDescriptor": "Motor 2", "StepCount": 20, "ActuatorType": "Vibrate" }
                                                            ],
                                                            "StopDeviceCmd": {}
                                                        }
                                                    }
                                                ]
                                            }
                                        }));
                                    } else if let Some(req) = obj.get("StartScanning") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(3);
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    } else if let Some(req) = obj.get("StopScanning") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(0);
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    } else if let Some(req) = obj.get("Ping") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(999);
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    } else if let Some(req) = obj.get("ScalarCmd") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(0);
                                        let scalars = req.get("Scalars").and_then(|s| s.as_array());
                                        let mut speeds = Vec::new();
                                        if let Some(arr) = scalars {
                                            for sc in arr {
                                                if let Some(sp) = sc.get("Scalar").and_then(|v| v.as_f64()) {
                                                    speeds.push(sp);
                                                }
                                            }
                                        }
                                        {
                                            let mut g = rec.lock();
                                            if speeds.iter().any(|&s| s > 0.001) {
                                                g.nonzero_scalar_cmds += 1;
                                            } else {
                                                g.zero_scalar_cmds += 1;
                                            }
                                            g.last_scalar_speeds = speeds;
                                        }
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    } else if let Some(req) = obj.get("StopAllDevices") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(0);
                                        rec.lock().stop_all_cmds += 1;
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    } else if let Some(req) = obj.get("StopDeviceCmd") {
                                        let id = req.get("Id").and_then(|v| v.as_u64()).unwrap_or(0);
                                        rec.lock().zero_scalar_cmds += 1;
                                        replies.push(json!({ "Ok": { "Id": id } }));
                                    }
                                }
                                if !replies.is_empty() {
                                    let _ = write
                                        .send(Message::Text(Value::Array(replies).to_string()))
                                        .await;
                                }
                            }
                        });
                    }
                }
            }
        });

        let addr = addr_rx.recv().expect("mock intiface addr");
        Self {
            url: format!("ws://{addr}"),
            recorded,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    pub fn snapshot(&self) -> (usize, usize, usize, usize) {
        let g = self.recorded.lock();
        (
            g.handshakes,
            g.nonzero_scalar_cmds,
            g.zero_scalar_cmds,
            g.stop_all_cmds,
        )
    }
}

impl Drop for MockIntifaceServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}
