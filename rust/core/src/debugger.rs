//! Cooperative debugging at explicit source-level checkpoints.
//!
//! A target publishes a private local endpoint and controls exactly what it
//! reports. Readers receive only these values, stack frames and source labels.
//! No process handles, executable payloads or arbitrary file lookups are used.
//! The optional sidecar is a separate, range-limited LiveHost endpoint.

mod demo;
mod endpoint;
mod host;
mod model;
mod trace;

pub use demo::{DemoTarget, LocalDemo};
pub use endpoint::{DebugClient, TargetInfo, TargetList, linked_buffer_path, list_targets};
pub use host::{DebugHost, HostOptions};
pub use model::{
    Breakpoint, Checkpoint, Comparison, Condition, DebugCommand, DebugState, DebugValue, Frame,
    MAX_BREAKPOINTS, MAX_EVENTS, Phase, Reason, Receipt, Rule, SourceExcerpt, StepMode, Trace,
    TraceEvent, Trigger, Variable,
};

use crate::{Error, Result, live::protocol::retry_lock};
use std::time::{SystemTime, UNIX_EPOCH};

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn json_write<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| invalid("无法编码调试数据"))
}

fn json_read<T: serde::de::DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| invalid("无法解析调试数据"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
