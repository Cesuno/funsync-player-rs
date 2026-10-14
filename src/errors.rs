#![allow(dead_code)]

use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum FunscriptError {
    #[error("I/O error reading funscript: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON parsing error in funscript: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Funscript actions list is empty")]
    EmptyScript,

    #[error("Invalid timestamp or bounds: {0} ms")]
    InvalidTimestamp(i64),

    #[error("Script file does not exist: {0}")]
    NotFound(PathBuf),
}

#[derive(Error, Debug, Clone)]
pub enum IntifaceError {
    #[error("Failed to connect to Intiface server at {0}: {1}")]
    ConnectionFailed(String, String),

    #[error("Intiface handshake failed: {0}")]
    HandshakeFailed(String),

    #[error("Device #{0} not found in connected registry")]
    DeviceNotFound(u32),

    #[error("Device #{0} is currently busy processing BLE commands")]
    DeviceBusy(u32),

    #[error("Intiface client disconnected: {0}")]
    Disconnected(String),

    #[error("Intiface protocol error: {0}")]
    ProtocolError(String),

    #[error("Rate-limit buffer overflow: {0} commands dropped")]
    RateLimitOverflow(usize),
}

#[derive(Error, Debug, Clone)]
pub enum SyncError {
    #[error("No media file is currently active")]
    NoMediaLoaded,

    #[error("MPV playback error: {0}")]
    MpvError(String),

    #[error("Clock synchronization skew detected: {0:.3}s")]
    ClockSkew(f64),

    #[error("Funscript not found at path: {0}")]
    ScriptNotFound(PathBuf),

    #[error("Invalid A/B loop boundaries: start ({start_sec:.2}s) >= end ({end_sec:.2}s)")]
    InvalidLoopBounds { start_sec: f64, end_sec: f64 },

    #[error("Sync command channel closed")]
    ChannelClosed,
}
