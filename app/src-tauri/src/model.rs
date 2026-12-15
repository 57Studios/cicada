//! Types and configuration shared by both attach layers.
//!
//! Linux loads a LADSPA module through the patched NoiseTorch; Windows pumps
//! PCM into Scream's signed driver. Everything the UI sees is in here so the
//! frontend never learns which platform it is talking to.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// "source" or "sink". Windows only ever produces sources.
    pub kind: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    /// The suppressor is loaded / the pump is running.
    pub active: bool,
    /// What apps should pick: the filtered source on Linux, Scream's device on
    /// Windows.
    pub filtered_source: Option<String>,
    /// PipeWire node id. Always `None` on Windows.
    pub filtered_node_id: Option<u64>,
    /// `suspended` / `idle` / `running`.
    pub node_state: Option<String>,
    /// Which physical input is being processed.
    pub device: Option<String>,
    /// Pids of running `ns-core` children.
    pub ns_core_pids: Vec<u32>,
    /// Human-readable name of the attach mechanism.
    pub engine_path: String,
    pub ns_core_path: String,
    pub engine_ok: bool,
    pub ns_core_ok: bool,
    pub last_error: Option<String>,
}

/// Opt-in tracing (`CICADA_LOG=1`). Neither build has a console worth reading.
pub fn trace(msg: &str) {
    let on = std::env::var("CICADA_LOG")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(false);
    if on {
        eprintln!("[cicada] {msg}");
    }
}

pub fn home() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    #[cfg(not(windows))]
    let base = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    PathBuf::from(base)
}

pub fn config_path() -> PathBuf {
    #[cfg(windows)]
    {
        home().join("Cicada").join("config.json")
    }
    #[cfg(not(windows))]
    {
        home().join(".config/cicada/config.json")
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Config {
    last_device: Option<String>,
}

pub fn last_device() -> Option<String> {
    let text = fs::read_to_string(config_path()).ok()?;
    serde_json::from_str::<Config>(&text).ok()?.last_device
}

pub fn save_last_device(device: &str) {
    let path = config_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let cfg = Config {
        last_device: Some(device.to_string()),
    };
    if let Ok(text) = serde_json::to_string_pretty(&cfg) {
        let _ = fs::write(path, text);
    }
}

/// A device id is anything non-empty without whitespace.
pub fn looks_like_device(id: &str) -> bool {
    !id.trim().is_empty() && !id.contains(char::is_whitespace)
}
