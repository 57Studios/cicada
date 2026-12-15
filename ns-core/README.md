# ns-core

Tier 1 of Cicada: DeepFilterNet3 with a high-pass, a slow peak-aware gain stage
and a lookahead limiter. Reads raw PCM on stdin, writes raw PCM on stdout, so the
attach layer (NoiseTorch on Linux, a screamer on Windows) stays a separate
process — that boundary is what keeps this MIT while the NoiseTorch patch is
GPL-3.0.

**Pipeline order is high-pass -> DFN3 -> ramped gain -> limiter.** PLAN.md §3
originally put the gain before the model; measurement says otherwise (it steps at
every hop boundary straight into the model's STFT, and DFN3 normalises
internally). See `RESULTS.md`.

**The model is configured identically to upstream's `deep-filter`, and that is
load-bearing.** `RuntimeParams::default()` uses thresholds (-10, 30, 20) with
`ReduceMask::MEAN`, while upstream's CLI uses (-15, 35, 35) with `Max`. With the
library defaults this pipeline measured 6.9 dB SI-SDR on DFN's own asset pair;
with upstream's values it measures 20.0 dB, matching upstream to within 65 dB.

## Build

```bash
cargo build --release          # ~4-8 min the first time (tract is large)
```

The model runtime is **tract** (pure Rust ONNX) and the **DFN3 weights are baked
into the binary** via `include_bytes!` from `vendor/DeepFilterNet/models/`. No
CUDA, no ROCm, no download at runtime, nothing to checksum at install time.

## Protocol

| | |
|---|---|
| stdin | interleaved `f32` LE, mono, 48 kHz |
| stdout | same format, same length as input |
| fd 3 (`--stats-fd 3`) | one JSON object per second of audio, newline-delimited |

Input **must** be 48 kHz mono. Resampling is not implemented; the binary refuses
rather than silently doing the wrong thing.

Stats line fields: `t` (seconds of audio), `in_rms_db`, `out_rms_db`,
`out_peak_db`, `gain_db`, `limiter_gr_db`, `frames`, `dropouts`, `rtf`
(real-time factor; <1.0 means faster than real time).

## Usage

```bash
ns-core --stats-fd 3 < in.raw > out.raw 3> stats.jsonl
```

Useful flags for measurement:

| Flag | Meaning |
|---|---|
| `--dry` | Bypass the model: HPF + gain + limiter only. Plumbing check. |
| `--no-hpf --no-gain --no-limiter` | With the model on, this is **stock DFN3** — the baseline to beat. |
| `--atten-lim-db F` | DFN3 attenuation limit. 0 dB = no reduction, 100 = unlimited. |
| `--post-filter` | DFN3 post-filter, `--pf-beta` to tune. |
| `--target-rms-db`, `--limiter-ceiling-db` | Gain and peak targets. |
| `--mix-strength F` | VAD-gated raw mixing. **Default 0, and that is a measured decision:** every non-zero value lowered SI-SDR at 20/10/0 dB SNR, in the full band *and* in 4–8 kHz. See `RESULTS.md`. Exists for DNSMOS to adjudicate later. |
| `--floor-db F` | Raw bleed floor so silence is not a dead codec. −45 dB costs 0.03 dB SI-SDR; −30 dB costs 0.64 dB. |

## What is deliberately not implemented

- **Step 4, the VAD-gated mixer.** This is the whole claimed differentiator
  (PLAN.md §3) and it is Task 2. Without it, `ns-core` should measure ≈ stock
  DFN3. If it instead measures *better*, something is wrong with the comparison.
- **Step 5, the spectral floor.** Silence currently sounds like stock DFN3's
  silence, i.e. potentially like a dead codec.
- **True-peak detection.** The limiter uses sample peak, not oversampled true
  peak. Inter-sample overshoot after lossy encoding is not caught.
- **Fail-open at the device level.** R2 requires the *attach layer* to serve raw
  audio when this process is dead. Inside the process, a model error fails open
  per frame and is counted in `dropouts`.
- **Resampling, multichannel, 16 kHz Bluetooth paths.**

## Measuring it

```bash
tools/score_all.sh <audio-file>        # SIG/BAK/OVRL for every variant, one table
tools/dnsmos.py <audio-file> [...]     # raw scorer; --raw for f32le 48k mono
tools/gate.sh <speech> <interferer> <dir> [snr...]   # SI-SDR on known-SNR mixes
```

DNSMOS noise floor, measured: **per-segment OVRL std 0.178**. A 10 s clip gives one
segment, so do not believe OVRL deltas below ~0.18. SI-SDR remains useful only for
comparing model output against model output — it charges any IIR filter or AGC as
distortion (the 60 Hz high-pass alone costs it 8.8 dB while costing DNSMOS nothing).

## Vendor note

`vendor/DeepFilterNet` is Rikorose/DeepFilterNet at the commit vendored on
2026-12-15, with unrelated model archives pruned (only
`DeepFilterNet3_onnx.tar.gz` is kept because `include_bytes!` needs it).
Upstream code is MIT/Apache-2.0. Re-vendoring means re-checking that
`libDF/src/tract.rs` still references that exact filename.

`vendor/dnsmos` holds `sig_bak_ovr.onnx` (1.2 MB) and `model_v8.onnx` (225 KB) from
microsoft/DNS-Challenge, plus upstream's `dnsmos_local.py` for reference. The telephony
models are tiny, which is why scoring is cheap.
