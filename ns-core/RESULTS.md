# Tier 1 build — verification record

Date: 2026-12-15. Machine: Ubuntu 26.04, Ryzen 5 5600, 15 GB RAM (Polaris GPU,
no CUDA/ROCm — irrelevant for Tier 1, which is CPU-only).

## What was built

`ns-core` — Rust binary, DeepFilterNet3 via **tract** (pure-Rust ONNX) with the
weights baked in by `include_bytes!` from the vendored repo. No CUDA, no ROCm, no
runtime download. Reads raw `f32` LE mono 48 kHz on stdin, writes the same on
stdout, emits per-second JSON on fd 3.

Harness: `tools/run_case.sh` (four variants on one clip), `tools/gate.sh`
(known-SNR mixes + SI-SDR), `tools/mix_sisdr.py` (stdlib only — this box has no
numpy and no pip).

## Measured results

**Gate: DeepFilterNet's own asset pair** (`clean_freesound_33711.wav` vs
`noisy_snr0.wav`), 48 kHz mono, 10.6 s, aligned clean/noisy pair — real ground
truth, unlike the two supplied call recordings.

SI-SDR vs clean reference:

| Variant | SI-SDR | Note |
|---|---|---|
| noisy input | 6.05 dB | |
| **upstream `deep-filter -D`** | **20.01 dB** | the reference to match |
| **`ns-core` model only** | **20.01 dB** | matches upstream exactly |
| `ns-core` + HPF | 11.18 dB | see metric caveat below |
| `ns-core` full (HPF+gain+limiter) | 10.61 dB | |

Faithfulness check — my output against upstream's on the same input:
**corr = 1.0000, SI-SDR 65.48 dB, level delta +0.0 dB.** The integration is
numerically equivalent to the reference implementation.

Speed: **RTF ≈ 0.03** in the model path (≈30× faster than real time on one core of
a 5600), ≈0.0005 in `--dry`.

Latency, re-measured 2026-12-16 with a single-sample click (output length equals
input length, so shifts are directly comparable):

| configuration | click shift | added latency |
| --- | --- | --- |
| `--dry --no-limiter` (HPF + gain) | 0 samples | 0 ms |
| `--dry` (limiter on) | 0 samples | 0 ms |
| `--no-limiter` (model + skip) | −1440 samples | **−30 ms** |
| default (model + limiter) | −1440 samples | **−30 ms** |

`ns-core` prints its own compensation constant at startup:
`hop=480 dfn_delay=1440`. The click test shows the shipped binary lands the audio
**exactly one lookahead (1440 samples, 30 ms) ahead of the input**, and that the
limiter contributes **nothing** to that figure — its one-frame hold-back is
cancelled by the frame it drops when priming. So:

* **Steady-state added latency ≈ 30 ms**, not the 40 ms claimed earlier in this
  file; the 10 ms limiter lookahead was assumed rather than measured, and the
  measurement says it nets to zero.
* **Session start costs ≈ 300 ms of silence** before the first processed sample
  (child spawn + ONNX model load, with `DFN_PREROLL=0`). Measured 14 300–15 800
  missed samples across runs. This is a one-off per load, and it is the number a
  user will actually notice the first time they speak.
* PipeWire adds its own quantum on top (1024 samples at 48 kHz = 21.3 ms), so the
  in-app total is ≈50 ms against the 80 ms Tier 1 budget.
* Not yet measured: true end-to-end latency in a live Meet/Discord call.

Length parity: output length equals input length exactly (checked byte-for-byte
on a 13 s clip).

## Four real bugs found and fixed

1. **Latency compensation was backwards.** A delay line *adds* the model's
   latency; compensation must **skip** the model's leading samples. Caught by
   cross-correlating against the reference.
2. **Final partial frame over-emitted.** Zero-padding the last frame to a full hop
   then writing it all made output 448 samples longer than input. Fixed with a
   one-frame hold-back and an exact end-of-stream trim.
3. **The gain stage was in the wrong place.** PLAN.md §3 has it before the model.
   Measured: that ordering put a step discontinuity at every 10 ms hop boundary
   straight into the model's STFT and cost **2.7 dB**. DFN3 also normalises
   internally, so pre-gain duplicates its work. Moved after the model, applied
   with a per-sample ramp.
4. **`RuntimeParams::default()` is not the reference configuration.** The library
   defaults are thresholds **(-10, 30, 20)** with `ReduceMask::MEAN`; upstream's
   CLI uses **(-15, 35, 35)** with `Max`. These gate which decoder stages run per
   frame, and the gap is enormous: **6.91 dB vs 20.01 dB** on the same input.
   Anyone integrating libDF through its API and trusting the defaults gets a
   pipeline a third the quality of the shipped one. Now pinned explicitly.

## Metric caveats — why SI-SDR cannot be the gate

Two measured artifacts, both verified rather than assumed:

- **Time-varying gain.** Any AGC is invisible to a single global scale factor, so
  SI-SDR charges it as distortion. The full chain loses ~0.6 dB to the gain stage
  and limiter once the ordering bug is fixed, but earlier configs lost 2.6 dB.
- **IIR phase.** A 60 Hz high-pass costs **8.8 dB** of SI-SDR (20.01 → 11.18) while
  its magnitude response is untouched above 80 Hz and its audible effect is
  negligible. Proven to be the filter, not my code: `HPF → model` and
  `model → HPF` both give **exactly 11.18 dB**, and the same filter applied by
  ffmpeg gives the same number.

`PLAN.md` §5 already specifies DNSMOS P.835 as the primary gate and this is the
evidence for why: **SI-SDR is unusable for a chain containing any IIR filter or
AGC.** It remains useful for exactly one job — comparing model output against
model output, which is how the upstream match was proven.

## Also learned

- The supplied call recordings cannot be a gate. Their "clean" version does not
  exist, so denoising them necessarily decorrelates from them: DFN3 removing real
  background scored *worse* than doing nothing, which is a defect of the test, not
  the filter. Their role is a smoke test — and visually they pass: spectrograms
  show background between words removed while formants and transients survive.
- Building libDF from source needed upstream's `Cargo.lock`. Plain resolution
  pulled tract 0.21.20, where `Graph::symbol_table` was renamed and the ndarray
  version file changed, breaking DFN's own code with 17 compile errors.

## Task 2 first attempt: the VAD-gated mixer FAILED its own test

The plan's stated differentiator was a per-frame mixer that blends raw audio back
where speech is present, to protect onsets and sibilants from over-suppression.
`process()` conveniently returns the per-frame **lsnr** (local SNR, dB), so the
gate is the model's own speech-presence estimate, smoothed over 30 ms.

Measured, with the clean reference, at three SNRs (`--floor-db -120` so the floor
does not confound it):

| SNR | input mix | full suppression | mix 0.15 | mix 0.30 |
|---|---|---|---|---|
| 20 dB | 20.00 | **20.94** | 13.77 | 6.91 |
| 10 dB | 10.00 | **14.34** | 10.87 | 5.73 |
| 0 dB | 6.05 | **20.01** | 13.50 | 6.72 |

SI-SDR in the **4–8 kHz** band (where I specifically predicted the mixer would
protect sibilants) shows the same ordering: 21.04 / 13.93 / 7.01 at 20 dB.

And the built-in control loses in the same direction — `atten_lim` is a fixed
spectral version of exactly this idea: 20 dB → 19.01, 12 dB → 15.82, 6 dB → 11.37.

**Conclusion: the premise is wrong.** DFN3 does not over-suppress in a way that
mixing the raw signal back repairs; it already has its own stage gating
(`apply_stages` zero-masks only below −15 dB lsnr and bypasses above 35 dB). My
mixer is a cruder duplicate of that gate, and it re-injects noise monotonically.

The honest caveat: SI-SDR cannot reward "a slightly scratchier but more natural
consonant", so this does not *prove* the mixer sounds bad — it proves the mixer is
unsupported by the only objective measure available, at three SNRs, in two bands,
and that it behaves like a worse `atten_lim`. **Default is therefore
`--mix-strength 0`.** No benefit gets claimed until DNSMOS exists to adjudicate.

The floor is a different matter: raw bleed at −45 dB costs 0.03 dB of SI-SDR
(20.01 → 19.98) and prevents dead-codec silence, so it stays on. At −30 dB it
costs 0.64 dB, which is the point where it starts being a compromise.


## DNSMOS P.835 — measured, and it settles two questions

`tools/dnsmos.py` reimplements the P.835 path of upstream `dnsmos_local.py`
(16 kHz, 9.01 s segments, 1 s hop, raw waveform into `input_1`, published cubic
mapping, average over segments). P.808 is deliberately omitted: it needs librosa →
numba → no wheels for Python 3.14. P.835 needs only numpy + onnxruntime, both of
which installed fine as cp314 wheels.

**Sanity gate passed**: same utterance, clean vs 0 dB SNR noisy →
BAK 4.16 vs 2.67, SIG 3.54 vs 3.59. BAK is the axis that moves with noise and SIG
is not, which is exactly right; a broken preprocessing would not do that.

**Noise floor, measured, not assumed.** Per-segment std over a 36 s clip:
SIG 0.151, BAK 0.064, **OVRL 0.178**. So on a 10.6 s clip (one segment) any
difference under ~0.18 OVRL is unresolvable, and any claim inside that band is
noise. This killed one of my own readings — "the full chain is slightly negative
at 20 dB SNR" is a 0.07 delta, i.e. nothing.

Fidelity note: I reproduce upstream's `int((idx+INPUT_LENGTH)*fs)`, which suffers
float truncation at higher hop indices and silently yields 10 usable segments from
a 27-hop 36 s file. Same segment set for every variant, so comparisons hold.

### A) Ground truth, 0 dB SNR (10.6 s)

| variant | SIG | BAK | OVRL |
|---|---|---|---|
| input | 3.59 | 2.67 | 2.58 |
| model only | 3.34 | 4.11 | 3.11 |
| hpf+model | 3.29 | 4.09 | 3.07 |
| **full chain** | 3.36 | 4.10 | **3.12** |
| mix 0.15 | 2.96 | 3.83 | 2.66 |
| mix 0.30 | 2.43 | 3.60 | 2.13 |
| atten_lim 12 dB | 3.29 | 3.61 | 2.87 |

### B) Real microphone, music in the background (13 s)

| variant | SIG | BAK | OVRL |
|---|---|---|---|
| input | 3.46 | 2.17 | 2.21 |
| model only | 3.42 | 3.99 | 3.10 |
| hpf+model | 3.44 | 4.00 | 3.12 |
| **full chain** | 3.49 | 3.87 | **3.08** |
| mix 0.15 | 3.46 | 3.69 | 2.96 |
| mix 0.30 | 3.31 | 3.68 | 2.82 |
| atten_lim 12 dB | 3.61 | 3.01 | 2.74 |

### C) Real microphone, a competing talker (36 s, 10 segments)

| variant | SIG | BAK | OVRL |
|---|---|---|---|
| input | 3.25 | 2.49 | 2.34 |
| model only | 3.41 | 4.12 | 3.16 |
| hpf+model | 3.40 | 4.12 | 3.15 |
| **full chain** | 3.40 | 4.01 | **3.10** |
| mix 0.15 | 3.34 | 3.99 | 3.03 |
| mix 0.30 | 3.08 | 3.84 | 2.74 |
| atten_lim 12 dB | 3.46 | 3.25 | 2.78 |

### D) Synthetic mix, 20 dB SNR — the easy end (10.6 s)

| variant | SIG | BAK | OVRL |
|---|---|---|---|
| input | 3.49 | 4.16 | 3.23 |
| model only | 3.51 | 4.18 | 3.25 |
| full chain | 3.41 | 4.12 | 3.16 |
| mix 0.15 | 3.01 | 3.83 | 2.66 |
| mix 0.30 | 2.56 | 3.69 | 2.22 |

## What DNSMOS settles

**1. The full chain is fine; SI-SDR was lying.** Full chain vs model-only OVRL:
3.12 vs 3.11, 3.08 vs 3.10, 3.10 vs 3.16, 3.16 vs 3.25 — every delta inside the
0.18 noise floor. So the high-pass, the AGC and the limiter are perceptually free,
while SI-SDR charged them 9.4 dB. That vindicates both the chain and the decision
to stop trusting SI-SDR as a gate. **The −9.4 dB was a phase and gain artifact.**

**2. The mixer is now refuted by two independent metrics.** SI-SDR said it loses at
three SNRs; DNSMOS says SIG collapses 3.34 → 2.96 → 2.43 and OVRL drops 0.45–0.98,
which is 2.5–5.5σ. It is not "unsupported", it is **harmful**. Default 0 is
correct and the block should be deleted rather than kept behind a flag.

**3. The model's value is conditional on there being noise to remove.** OVRL gain
over input: +0.53 at 0 dB SNR, +0.89 on the music clip, +0.82 on the talker clip,
**+0.02 at 20 dB SNR**. Which is exactly what a noise suppressor should do, and a
warning against claiming quality improvements on already-clean audio.

**4. It does work on the two cases the plan scoped out — partially.** BAK rises
1.63–1.82 on both real recordings, including the competing-talker clip. DNSMOS
cannot distinguish "the other talker was attenuated" from "the other talker is
gone", and identity is still unmeasured (no speaker-embedding check yet). So this
raises the estimate; it does not close the question.

**5. By the plan's own rule, Task 1 failed its gate.** The criterion was "Tier 1
must beat stock DFN3 on OVRL". It equals it. Tier 1 today is stock DFN3 plus a
high-pass, a floor and a gain stage — all perceptually free, none of them an
improvement. That is a product-framing decision, not a bug: "DFN3, correctly
integrated, CPU-only, 40 ms, on a platform where Krisp does not exist" is still
worth shipping, but nothing here yet earns the word "better".

## Not done

- **Task 2: a differentiator that actually beats the baseline.** The mixer exists
  and is measured-unjustified (above). The spectral floor is a time-domain bleed,
  not a spectral floor. Tier 1 therefore still equals stock DFN3 plus a high-pass,
  a floor and a gain stage — it does not beat the baseline, and nothing so far
  does.
- **P.808 MOS.** Needs librosa/numba; not available on Python 3.14. P.835 is what
  the plan asks for and it works.
- **Speaker-identity check** for the Tier 2 path (embedding cosine). DNSMOS BAK
  cannot tell "attenuated the other talker" from "removed".
- True-peak (oversampled) limiting; resampling; multichannel; fail-open at the
  attach-layer level.
- Any attach layer at all — this is still a stdio filter.

---

# 2026-12-16 — the supplied clips, end to end, and the owner's verdict

Both clips were pushed through `ns-core` exactly as the attach layer drives it
(48 kHz mono float32 on stdio) and delivered as MP3s in `output/`. The owner
listened to the A/B files and judged both good, the competing-talker clip
especially. His workload note decides the tier question: **background talkers
are the common case, background music is rare.**

## Numbers (DNSMOS P.835, measured on the delivered MP3s)

| clip | SIG | BAK | OVRL |
| --- | --- | --- | --- |
| `CallwMusicInBackground` raw | 3.48 | 2.21 | 2.24 |
| `CallwMusicInBackground` denoised | 3.49 | 3.86 | 3.08 |
| `CallwPersonInBackground` raw | 3.24 | 2.50 | 2.34 |
| `CallwPersonInBackground` denoised | 3.40 | 4.01 | 3.10 |

Δ BAK **+1.65** (music) and **+1.51** (talker); Δ OVRL **+0.84** and **+0.76**.
Per-segment OVRL std on this setup is 0.178, so both are far outside the noise
floor. SIG is flat to slightly better (music +0.01, inside noise; talker +0.16),
i.e. speech was not damaged to buy the suppression — which is the only direction
that matters for a microphone that people will talk through.

Scoring the MP3s rather than the pre-encode WAVs reproduces the same figures to
within 0.03, so the 192 kbps encode is not carrying the result.

## Method, so it can be reproduced

```sh
ffmpeg -i samples/<clip>.mp3 -ac 1 -ar 48000 -f f32le - \
  | ns-core --quiet \
  | ffmpeg -f f32le -ar 48000 -ac 1 -i - -c:a libmp3lame -b:a 192k output/<clip>__denoised.mp3
```

`__raw.mp3` is the same decode and encode with `ns-core` removed, so an A/B is
not confounded by encoding. `__AB.mp3` splices raw, 1 s of silence, denoised.

## Caveats worth keeping

1. **Level drops** by 3.7 dB (music clip) and 2.0 dB (talker clip). That is
   DFN3 behaving normally, but it means a loudness-blind listen flatters the
   result. The BAK gain is what is actually doing the work.
2. **The music is still audible** on the music clip, just pushed back. DFN3 is a
   speech enhancer, not a separator. With music now called rare, that is an
   accepted limitation rather than a defect — and it is the entire remaining
   justification for Tier 2, which is why Tier 2 is deferred (PLAN.md).
3. **No clean reference**, so no SI-SDR here. These clips have no ground-truth
   denoised version; DNSMOS and the owner's ears are the evidence.
4. **This is the same DSP the live chain runs.** The NoiseTorch backend feeds
   `ns-core` the same float32 stream; see `patches/noisetorch/NOTES.md`.
