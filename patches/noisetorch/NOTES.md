# NoiseTorch + DeepFilterNet (ns-core) — Linux attach layer

Status: **working end-to-end on PipeWire 1.6.2 / Ubuntu 26.04**, with the
qualifications below. Patch lives in this directory
(`dfn-backend.patch`, plus the files it adds).

## What the patch does

`c/ladspa/dfn.{c,h}` — a DeepFilterNet backend for NoiseTorch's LADSPA module.
On `instantiate()` it spawns `~/.local/bin/ns-core` (override with
`NOISETORCH_DFN_BIN`) via `posix_spawn`, pipes float32 audio through it
non-blocking, keeps a 2 s output FIFO, and fails open to the raw mic if the
child ever dies. RNNoise stays as the fallback path and is used only when the
binary is missing.

`module.c` — `runFilter()` returns early when the DFN backend is active, so
there is no `*32767` scaling and no RNNoise VAD zeroing.

## Verified

| Check | Result |
| --- | --- |
| Plugin loads, descriptor found | `plugin_ladspa.c: successfully opened`, `descriptor_load: using port 0 ('Input') as input 0`, ports 1/2 as output/control |
| Child spawns on a live chain | `ns-core --quiet` running, parent = `pipewire-pulse` |
| Audio really flows through it | 3 s capture: 570 339 B written to the child, 551 373 B back |
| Output is the model's, not a bypass | 10 s of the music sample played into a null sink, captured from the filtered source: RMS 0.0602 in → 0.0117 out (−14 dB) |
| Fail-open | child death → pass-through, no audio server crash |

## Root cause of "the plugin never instantiates"

It is not a bug. `spa.filter-graph` calls `desc->instantiate()` at **graph
prepare**, which only happens when the filter-chain node is actually driven —
i.e. when a client captures the filtered source. Loading the module alone
leaves both chain nodes `suspended`, so no `instantiate`, no `ns-core`, and the
source is a dead node that still looks fine in `wpctl`.

Two testing traps that produced false readings, worth remembering:

1. `pw-cat --target <node-id>` silently falls back to the **default** source
   when the id does not resolve; the recording then contains raw mic audio and
   looks like a pass-through bug. Use `wpctl set-default <id>` and record with
   no `--target`.
2. `pw-cat` is a native PipeWire client and cannot record a PulseAudio
   `<sink>.monitor` pseudo-source by name.

## Bugs found and fixed (real, important)

1. **SIGPIPE kills the audio server.** Writing to a dead child terminated
   `pipewire-pulse`. Fixed: block SIGPIPE per call, drain it with
   `sigtimedwait`, reap with `waitpid(WNOHANG)` before writing.
2. **`ns-core` flushed in 8 KB BufWriter bursts** (2048 samples), starving the
   downstream FIFO. Fixed in `ns-core`: per-frame `writer.flush()`.
3. **Blocking `waitpid()` in `dfn_stop()` wedged module unload.** `noisetorch -u`
   hung for minutes and the filtered source stayed behind, inside the audio
   server. Fixed: close the child's stdin first (EOF makes `ns-core` exit on its
   own), then poll `WNOHANG` for 300 ms, then `SIGKILL`.

## Known rough edges

- The control port is named `VAD %%` while `pipewire-pulse` passes
  `control = { "0" = 95 }`; `filter-graph` then logs
  `control 'VAD %' can not be set`. The threshold never reaches the plugin.
  Harmless today (the DFN path ignores the threshold — the model does its own
  gating), but rename the port to `VAD` before this ships.
- `ns-core` reaps only on stdin EOF, so a hard crash of the server leaves it
  alive until it notices; consider `PR_SET_PDEATHSIG`.
- Measured RTF inside the live chain reports ≈1.0 because the process is
  input-starved (it blocks on the pipe), not because it is slow. Offline RTF is
  ≈0.05.
- This machine's ALSA input currently delivers near digital silence
  (RMS 9.7e-05), so any live-mic verification needs a real signal source.

## Build (no root needed)

```sh
make -C vendor/DeepFilterNet/libDF   # or reuse the prebuilt libDF
make -C c/ladspa                     # needs libpulse-dev headers + pkg-config
go build -o bin/noisetorch .
install -m755 target/release/ns-core ~/.local/bin/ns-core
./bin/noisetorch -i -s <pulse source name>   # then pick the filtered source
./bin/noisetorch -u                          # unload
```

`./bin/noisetorch -l` lists device IDs; `-log` prints the module arguments.
