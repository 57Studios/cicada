pub mod model;

#[cfg(not(windows))]
pub mod engine;

/// One name for whichever attach layer this platform has, so the commands
/// below never mention the platform.
#[cfg(windows)]
pub mod engine {
    pub use crate::win_engine::*;
}

#[cfg(windows)]
pub mod win_engine;

use engine::{Device, Status};

#[tauri::command]
async fn engine_status() -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(engine::status)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_devices() -> Result<Vec<Device>, String> {
    tauri::async_runtime::spawn_blocking(engine::list_devices)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_enabled(enabled: bool, device: Option<String>) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if enabled {
            let id = match device {
                Some(d) if !d.trim().is_empty() => d,
                _ => engine::last_device().ok_or("no input device selected")?,
            };
            engine::enable(&id)
        } else {
            engine::disable()
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn last_device() -> Option<String> {
    engine::last_device()
}

#[tauri::command]
async fn default_device() -> Option<String> {
    tauri::async_runtime::spawn_blocking(engine::default_device)
        .await
        .ok()
        .flatten()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            engine_status,
            list_devices,
            set_enabled,
            last_device,
            default_device
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
