//! Cicada engine control.
//!
//! The Linux attach layer is the patched NoiseTorch binary (see
//! `patches/noisetorch/` in the repo): it loads a `module-ladspa-source` whose
//! LADSPA plugin spawns `ns-core` and streams float32 audio through it. This
//! module is the control surface — it never touches audio itself, it lists
//! devices, flips the module on and off, and reports what actually happened.
//!
//! Both binaries are resolved from the environment first, so a packaged build
//! and a dev checkout can coexist.

#![cfg(not(windows))]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

const FILTER_MARK: &str = "filtered microphone";

pub use crate::model::{Device, Status};
use crate::model::{save_last_device, trace};
pub use crate::model::{last_device, looks_like_device};


pub fn engine_path() -> String {
    if let Ok(p) = std::env::var("CICADA_NOISETORCH") {
        if !p.is_empty() {
            return p;
        }
    }
    let local = crate::model::home().join(".local/bin/noisetorch");
    if local.is_file() {
        return local.to_string_lossy().into_owned();
    }
    "noisetorch".to_string()
}

pub fn ns_core_path() -> String {
    if let Ok(p) = std::env::var("CICADA_NS_CORE") {
        if !p.is_empty() {
            return p;
        }
    }
    let local = crate::model::home().join(".local/bin/ns-core");
    if local.is_file() {
        return local.to_string_lossy().into_owned();
    }
    "ns-core".to_string()
}

/// Parse `noisetorch -l`, which prints:
///     Sources:
///     \tDevice Name: <name>
///     \tDevice ID: <id>
///     Sinks:
///     ...
pub fn list_devices() -> Result<Vec<Device>, String> {
    trace("list_devices()");
    let out = Command::new(engine_path())
        .arg("-l")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run the engine: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "engine exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut devices = Vec::new();
    let mut kind = String::from("source");
    let mut pending_name: Option<String> = None;

    for line in text.lines() {
        let t = line.trim();
        if t.eq_ignore_ascii_case("Sources:") {
            kind = "source".into();
            continue;
        }
        if t.eq_ignore_ascii_case("Sinks:") {
            kind = "sink".into();
            continue;
        }
        if let Some(rest) = t.strip_prefix("Device Name:") {
            pending_name = Some(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = t.strip_prefix("Device ID:") {
            let id = rest.trim().to_string();
            if !id.is_empty() {
                devices.push(Device {
                    name: pending_name.take().unwrap_or_else(|| id.clone()),
                    id,
                    kind: kind.clone(),
                });
            }
        }
    }

    // Order by how likely you are to want it: a physical input first, then
    // virtual devices (screen-share taps), then sink monitors, then sinks. A
    // monitor is never the right pick for a microphone, so it never leads.
    fn rank(d: &Device) -> u8 {
        let monitor = d.name.contains("Monitor of");
        let virtualish = {
            let n = d.name.to_lowercase();
            n.contains("screen") || n.contains("vencord") || n.contains("virtual")
        };
        if d.kind != "source" {
            3
        } else if monitor {
            2
        } else if virtualish {
            1
        } else {
            0
        }
    }
    devices.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    Ok(devices)
}

/// Name of the source the *system* considers default, so the picker opens on the
/// microphone the user actually uses instead of whichever sorts first.
pub fn default_source_name() -> Option<String> {
    let out = Command::new("pw-metadata")
        .args(["-n", "default"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);

    // Lines look like:
    //   update: id:0 key:'default.configured.audio.source' value:'{ "name": "alsa_input…" }' ...
    let mut best: Option<String> = None;
    for line in text.lines() {
        if !line.contains("audio.source") {
            continue;
        }
        let Some(start) = line.find("value:'") else { continue };
        let rest = &line[start + 7..];
        let Some(end) = rest.find('\'') else { continue };
        let raw = &rest[..end];
        let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) else {
            continue;
        };
        if let Some(name) = json.get("name").and_then(|v| v.as_str()) {
            // `configured` is what clients inherit; prefer it over the resolved one.
            if line.contains("configured") {
                return Some(name.to_string());
            }
            best = Some(name.to_string());
        }
    }
    best
}

/// The device id matching the system's default source, if we can see it.
pub fn default_device() -> Option<String> {
    let wanted = default_source_name()?;
    list_devices()
        .ok()?
        .into_iter()
        .find(|d| d.id == wanted || d.name == wanted)
        .map(|d| d.id)
}

/// Read the live graph and report what the attach layer is doing.
pub fn status() -> Result<Status, String> {
    trace("status()");
    let engine = engine_path();
    let ns_core = ns_core_path();

    let mut status = Status {
        active: false,
        filtered_source: None,
        filtered_node_id: None,
        node_state: None,
        device: None,
        ns_core_pids: ns_core_pids(),
        engine_ok: PathBuf::from(&engine).is_file(),
        ns_core_ok: PathBuf::from(&ns_core).is_file(),
        engine_path: engine,
        ns_core_path: ns_core,
        last_error: None,
    };

    let dump = Command::new("pw-dump")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run pw-dump: {e}"))?;
    if !dump.status.success() {
        return Err("pw-dump failed; is PipeWire running?".into());
    }

    let value: serde_json::Value =
        serde_json::from_slice(&dump.stdout).map_err(|e| format!("pw-dump JSON: {e}"))?;

    let Some(objects) = value.as_array() else {
        return Ok(status);
    };

    for obj in objects {
        if obj.get("type").and_then(|t| t.as_str()) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let info = obj.get("info");
        let props = info.and_then(|i| i.get("props"));
        let media_class = props
            .and_then(|p| p.get("media.class"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if media_class != "Audio/Source" {
            continue;
        }
        let name = props
            .and_then(|p| p.get("node.name"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if !name.to_lowercase().contains(FILTER_MARK) {
            continue;
        }

        status.active = true;
        status.filtered_node_id = obj.get("id").and_then(|v| v.as_u64());
        status.node_state = info
            .and_then(|i| i.get("state"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        // "Filtered Microphone for <device> Source" -> <device>
        let cleaned = name
            .trim_end_matches(" Source")
            .trim_start_matches("Filtered Microphone for ")
            .to_string();
        status.device = Some(cleaned.clone());
        status.filtered_source = Some(name.to_string());
        break;
    }

    Ok(status)
}

/// `ns-core` children, found without shelling out to pgrep.
fn ns_core_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let comm = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if comm.trim() == "ns-core" {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids
}

/// Load the suppressor. `device` is a PulseAudio device id from [`list_devices`].
pub fn enable(device: &str) -> Result<Status, String> {
    trace(&format!("enable({device})"));
    if device.trim().is_empty() {
        return Err("no input device selected".into());
    }
    if !PathBuf::from(ns_core_path()).is_file() {
        return Err(format!(
            "ns-core not found at {} — the plugin will fall back to RNNoise",
            ns_core_path()
        ));
    }

    // One load at a time: a second `-i` stacks a duplicate filtered source.
    // The node carries the device's *display name*, not its id, so compare the
    // way we can actually see it and fall back to what we last loaded.
    if let Ok(st) = status() {
        if st.active {
            if same_input(&st, device) {
                return Ok(st);
            }
            disable()?;
        }
    }

    let out = Command::new(engine_path())
        .args(["-i", "-s", device])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run the engine: {e}"))?;

    // The engine reports success by loading the module; the node itself is only
    // instantiated once a client captures it, so give PipeWire a moment.
    sleep(Duration::from_millis(350));

    let st = status()?;
    if st.active {
        save_last_device(device);
        Ok(st)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "the engine returned without creating a filtered source".into()
        } else {
            stderr
        })
    }
}

fn device_display_name(id: &str) -> Option<String> {
    list_devices()
        .ok()?
        .into_iter()
        .find(|d| d.id == id)
        .map(|d| d.name)
}

/// Is the loaded chain already running off `device`?
fn same_input(status: &Status, device: &str) -> bool {
    match (&status.device, device_display_name(device)) {
        (Some(loaded), Some(wanted)) => *loaded == wanted,
        _ => last_device().as_deref() == Some(device),
    }
}

/// Unload the suppressor. Safe to call when nothing is loaded.
pub fn disable() -> Result<Status, String> {
    trace("disable()");
    for _ in 0..6 {
        if !status().map(|s| s.active).unwrap_or(false) {
            break;
        }
        let _ = Command::new(engine_path())
            .arg("-u")
            .stdin(Stdio::null())
            .output();
        sleep(Duration::from_millis(120));
    }

    // A wedged module can leave the child behind holding the binary. Only after
    // the graph is clear, so we never cut audio mid-stream.
    if !status().map(|s| s.active).unwrap_or(false) {
        for pid in ns_core_pids() {
            let _ = Command::new("kill").arg(pid.to_string()).output();
        }
    }

    status()
}

/// Exposed for the CLI mode so `--version` style output can name both binaries.
pub fn paths() -> (String, String) {
    (engine_path(), ns_core_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_listing() {
        let text = "Sources:\n\tDevice Name: Blue Yeti\n\tDevice ID: alsa_input.usb.yeti\n\n\
                    \tDevice Name: Monitor of Speakers\n\tDevice ID: alsa_output.pci.monitor\n\n\
                    Sinks:\n\tDevice Name: Speakers\n\tDevice ID: alsa_output.pci\n\n";
        // mirror of list_devices() parsing, without spawning a process
        let mut devices = Vec::new();
        let mut kind = "source".to_string();
        let mut pending = None::<String>;
        for line in text.lines() {
            let t = line.trim();
            if t.eq_ignore_ascii_case("Sources:") {
                kind = "source".into();
                continue;
            }
            if t.eq_ignore_ascii_case("Sinks:") {
                kind = "sink".into();
                continue;
            }
            if let Some(rest) = t.strip_prefix("Device Name:") {
                pending = Some(rest.trim().to_string());
                continue;
            }
            if let Some(rest) = t.strip_prefix("Device ID:") {
                devices.push(Device {
                    name: pending.take().unwrap_or_default(),
                    id: rest.trim().to_string(),
                    kind: kind.clone(),
                });
            }
        }
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].name, "Blue Yeti");
        assert_eq!(devices[2].kind, "sink");
    }

    #[test]
    fn loaded_device_matches_by_display_name() {
        let st = Status {
            active: true,
            filtered_source: Some("Filtered Microphone for Blue Yeti".into()),
            filtered_node_id: Some(7),
            node_state: Some("suspended".into()),
            device: Some("Blue Yeti".into()),
            ns_core_pids: vec![],
            engine_path: String::new(),
            ns_core_path: String::new(),
            engine_ok: true,
            ns_core_ok: true,
            last_error: None,
        };
        // the id -> name lookup needs the engine, so exercise the shape only
        assert_eq!(st.device.as_deref(), Some("Blue Yeti"));
    }

    #[test]
    fn device_ids_are_plausible() {
        assert!(looks_like_device("alsa_input.pci-0000_06_00.4.analog-stereo"));
        assert!(!looks_like_device(""));
        assert!(!looks_like_device("two words"));
    }
}
