# Cicada

Noise suppression for your microphone, free, on Linux and Windows.

DeepFilterNet3 does the work, locally, on the CPU: about 5 % of one core at
48 kHz and **30 ms** of added latency. Cicada publishes a virtual microphone
that every app can pick, so Meet, Discord or Firefox hears a clean signal while
your real mic stays untouched.

## Layout

```
app/                Tauri v2 desktop app (Rust backend + React/shadcn UI)
ns-core/            the model pipeline: 48 kHz f32 on stdin/stdout
patches/noisetorch/ the Linux attach layer: NoiseTorch taught to run ns-core
tools/              DNSMOS scoring, icon generation, measurement scripts
output/             measurement artifacts (audio A/B clips, not shipped)
```

### How the audio actually moves

| platform | attach layer | what apps see |
| --- | --- | --- |
| Linux | patched NoiseTorch loads `module-ladspa-source`; its LADSPA plugin spawns `ns-core` and streams f32 through a pipe | `Filtered Microphone for <device>` |
| Windows | the app captures with cpal, pumps f32 through `ns-core.exe`, and sends 16-bit PCM to Scream over UDP :4010 | Scream's signed virtual device |

Windows needs [Scream](https://github.com/duncanthrax/scream) installed first —
Windows has no user-space virtual microphone, and shipping our own signed kernel
driver is out of scope for a free project. Linux needs the patched NoiseTorch
binary at `~/.local/bin/noisetorch` and `ns-core` at `~/.local/bin/ns-core`.

## Build

```sh
npm install --prefix app
npm run tauri build --prefix app          # local bundle for this platform
```

`ns-core` is built with `cargo build --release --manifest-path ns-core/Cargo.toml`
and depends on DeepFilterNet's `libDF` by path, so clone it to
`vendor/DeepFilterNet` first.

Windows installers are built by CI on a real Windows runner — Tauri's NSIS
bundler does not cross-compile:

```sh
gh workflow run windows-installer          # .github/workflows/windows.yml
```

## Testing

```sh
cargo test --manifest-path app/src-tauri/Cargo.toml --lib
cicada --status        # JSON: what is loaded, which node, which pid
cicada --on <device>   # idempotent
cicada --off
```

Every GUI action is also a CLI command, which is how this is verified without
clicking.

## Licence

MIT for the app and `ns-core`. The NoiseTorch fork it drives is GPL-3.0 and is
shipped as a separate binary, never linked; Scream is MS-PL and stays a
separate install.
