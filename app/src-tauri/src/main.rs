// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Headless mode. The GUI is the product, but every action it takes is also
/// reachable here, which is what makes the thing testable without a display:
///
///     cicada --status            // JSON
///     cicada --devices           // JSON
///     cicada --on [device-id]    // default: last used
///     cicada --off
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        cicada_lib::run();
        return;
    }

    fn json<T: serde::Serialize>(value: T) -> Result<String, String> {
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
    }

    let result: Result<String, String> = match args[0].as_str() {
        "--status" => cicada_lib::engine::status().and_then(json),
        "--devices" => cicada_lib::engine::list_devices().and_then(json),
        "--off" => cicada_lib::engine::disable().and_then(json),
        "--on" => {
            let device = args
                .get(1)
                .cloned()
                .or_else(cicada_lib::engine::last_device);
            match device {
                Some(d) => cicada_lib::engine::enable(&d).and_then(json),
                None => {
                    eprintln!("no device given and none remembered; pass a device id");
                    std::process::exit(2);
                }
            }
        }
        "--paths" => {
            let (engine, ns_core) = cicada_lib::engine::paths();
            Ok(format!("{engine}\n{ns_core}"))
        }
        other => {
            eprintln!(
                "unknown argument {other:?}\n\
                 usage: cicada [--status|--devices|--on [device]|--off|--paths]"
            );
            std::process::exit(2);
        }
    };

    match result {
        Ok(text) => println!("{text}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
