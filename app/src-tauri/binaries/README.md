`ns-core.exe` is copied here by CI as `ns-core-<target-triple>.exe` so Tauri can
bundle it as a sidecar. It is not committed: build it with

    cargo build --release --manifest-path ../../ns-core/Cargo.toml

The files present during a `cargo check` are placeholders.
