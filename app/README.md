# Cicada

A small desktop utility that turns DeepFilterNet3 noise suppression on and off
for your microphone. Tauri v2 (Rust) + React + shadcn/ui.


## What it does

It publishes a **virtual microphone** called `Filtered Microphone for <device>`
and streams your real mic through DeepFilterNet3 before anyone hears it. In
Meet, Discord or Firefox you pick that device once, and Cicada's switch controls
whether it carries cleaned audio or nothing at all.

Audio never leaves the machine. The model runs on the CPU at roughly 5 % of one
core (RTF ≈ 0.03) and adds **30 ms** of latency.

## Architecture

```
┌────────────────────┐   commands   ┌──────────────────┐  module  ┌────────────────────────┐
│  React / shadcn UI │ ───────────► │  Rust (Tauri v2) │ ───────► │  patched NoiseTorch    │
│  toggle, picker    │ ◄─────────── │  engine.rs       │ ◄─────── │  -i / -u / -l          │
└────────────────────┘   status     └──────────────────┘  stdout  └───────────┬────────────┘
                                        polls pw-dump                        │ loads
                                                                             ▼
                                                          module-ladspa-source ──► LADSPA
                                                          plugin (dfn.c) ──spawn──► ns-core
                                                                                  (DFN3)
```

The app owns no audio code. Three moving parts, each replaceable:

| part | role | where |
| --- | --- | --- |
| `engine.rs` | lists devices, flips the module, reads the graph | this crate |
| `noisetorch` (patched) | loads/unloads the PipeWire module | `~/.local/bin/noisetorch` |
| `ns-core` | the DFN3 model on stdio | `~/.local/bin/ns-core` |

Override either binary without rebuilding:

```sh
CICADA_NOISETORCH=/path/to/noisetorch CICADA_NS_CORE=/path/to/ns-core npm run tauri dev
```

The patch that teaches NoiseTorch to use `ns-core` is in
[`../patches/noisetorch/`](../patches/noisetorch/NOTES.md). Cicada shells out to
it and never links it, which keeps this app MIT while the fork stays GPL-3.0.

## Run

```sh
npm install
npm run tauri dev      # hot reload
npm run tauri build    # release + bundles in src-tauri/target/release
```

Requires `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, plus the two
binaries above.

## Headless mode

Every button in the UI is also a command, which is how the app is tested without
a display:

```sh
cargo run -- --status            # JSON: active, node id, state, ns-core pids
cargo run -- --devices           # JSON: sources and sinks, best first
cargo run -- --on <device-id>    # default: last used device
cargo run -- --off               # unload, and reap abandoned ns-core children
cargo run -- --paths             # which engine binaries would be used
```

`--on` is idempotent: asking for the device that is already loaded returns the
existing chain instead of stacking a second filtered source.

## Notes and limits

- The filtered source sits `suspended` until something captures it. That is
  correct, not a failure: PipeWire only instantiates the LADSPA plugin when a
  client listens, so `ns-core` starts on the first call, not at load time.
- The device list ranks physical inputs first, then virtual taps
  (`vencord-screen-share`), then sink monitors, then sinks. A monitor is never
  the right pick for a microphone.
- Changing the device while live reloads the chain; a call in progress will hear
  a short gap.
- The first ~300 ms after the chain goes live carries no audio while `ns-core`
  loads the model. Fixing that means pre-warming the child (see the repo's
  `patches/noisetorch/NOTES.md`).
