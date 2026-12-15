# Cicada — a free noise suppressor and voice isolator that presents itself as a microphone

**Status (2026-12-16): scope settled — Tier 1 only.** Both supplied clips were run through
the real pipeline and the owner judged the result good on both ("especially the person in
the background clip"). The realistic workload is **people talking in the background**;
background **music is a rare occurrence**. That settles §10 Q5 in the negative for now, so
**Tier 2 is deferred, not cancelled**, and the product is the original single-tier design:
DFN3-class cleanup behind a virtual microphone. Tier 2 work (Task 0 spike, enrolment, TSE)
does not start until a concrete user need for music rejection appears.

**Status (2026-12-15, superseded):** design revised 2026-12-15 after analysing the two
supplied samples, adding target-speaker extraction and blocking on Task 0. See the
2026-12-16 note above: that expansion is now deferred.

**Deployment constraint (added 2026-12-15):** Tier 2 runs on **Vulkan compute** — ncnn or
ONNX Runtime's Vulkan EP — with **Intel UHD 620 as the hardware floor**. That is integrated
graphics sharing system RAM, so the model must be small enough that the CPU path is nearly
viable anyway. Treat "GPU required" as "no dedicated GPU *needed*", which widens reach and
tightens the model budget.
**One line:** DeepFilterNet3-grade mic cleanup for everyone, plus enrolment-conditioned
voice isolation for the two cases a suppressor cannot touch — background music and a
competing talker.

---

## 1. What this is, and what it is not

A **DSP core plus thin attachment layers**, one of which we do not write. **Two tiers**:

- **Tier 1 — Clean.** Always-on noise and transient suppression. CPU-only, cheap, ≤80 ms.
- **Tier 2 — Isolate.** Enrolment-conditioned target-speaker extraction. Removes music and
  competing talkers. Needs a GPU, allowed up to 300 ms.

Tier 1 is the product. Tier 2 is deferred as of 2026-12-16: the actual workload is
background talkers, which Tier 1 already handles well on the supplied clips, and music in
the background was called rare by the person who will use it. Tier 2 stays the answer to a
question nobody has asked yet (see §10 Q5).

### What changed and why

The two supplied samples are *the music case* and *the competing-talker case*. Measured
(see `samples/ANALYSIS.md`): the music's harmonic stack sits at 100–700 Hz, overlapping a
male voice's fundamental, so DeepFilterNet3's voiced-speech detector flips and ducks music
rhythmically. The second clip contains only speech, so a noise suppressor has nothing to
key on. Both were confirmed recorded from the **local microphone only**, so they are valid
mic-side material.

Conclusion: "remove the music, keep me" is not suppression. It is **target-speaker
extraction**, and it needs to know who "me" is. Hence enrolment and hence Tier 2.

### Non-goals

- **Not a room/mic fixer.** Clipping, a bad capsule, a reverberant box room — out of scope.
- **Not an echo canceller.** Speakers-open echo is the call app's job, and we can make it
  worse (R1).
- **Not monitorable.** Added latency rules out hearing yourself in either tier.
- **Not per-app.** It is a system-level mic, or it is nothing.
- **Tier 2 is not available without Vulkan-capable graphics.** No CPU fallback for
  isolation; it falls back to Tier 1. Integrated GPUs are targeted, discrete GPUs are not
  required.
- **Zero telemetry.** Ever. See R4.

---

## 2. Decisions

| # | Decision | Why |
|---|---|---|
| D1 | **Platforms: Linux + Windows.** macOS out of scope. | macOS needs a notarised HAL plugin in `/Library/Audio/Plug-Ins/HAL`; separate project. |
| D2 | **Linux: patch NoiseTorch-ng** with a pluggable backend instead of shipping a rival app. | It already does virtual mic + PipeWire/PulseAudio + ~10 ms. Patching is days; a clone is months for a cosmetic licence win. |
| D3 | **Windows: ride a permissively-licensed signed driver, not our own.** | Own driver = EV cert + Microsoft attestation per build, forever, for a free MIT project. |
| D4 | **Windows attach point: Scream** (MS-PL network sound card), PCM over UDP. | Accepts PCM on a socket: no playback-side format negotiation, no shared-mode mixing, no WASAPI sample-rate fight. Multi-client by design. Verify V2. |
| D5 | **Licence: MIT for `ns-core`; GPL-3.0 accepted for the NoiseTorch patch.** | Separation by **process boundary** (stdin/stdout PCM protocol), never by linking. Verify V1. |
| D6 | **Grading: DNSMOS P.835 + blind A/B, plus SI-SDRi and speaker-embedding cosine for Tier 2.** | PESQ is wrong for enhancement (it penalises suppression). For Tier 2, DNSMOS alone passes a two-voice mixture — identity must be measured separately. |
| D7 | **Fail open to the raw mic.** | Dead air mid-interview is worse than noisy audio. Enforced at the attach layer. |
| D8 | **Two latency tiers: Clean ≤80 ms added, Isolate ≤300 ms added.** | Separation needs tens-to-hundreds of ms of context; enhancement does not. Quarantine the cost behind an explicit toggle. |
| D9 | **Tier 2 targets Vulkan-capable GPUs, integrated included; UHD 620 is the floor.** Tier 1 stays CPU-only. | Open separation models are far heavier than DFN3, but requiring a discrete GPU shrinks the audience to gaming rigs. Design for the smallest target instead. |
| D12 | **Inference path: Vulkan compute (ncnn or ONNX Runtime Vulkan EP), fp16, int8 only if calibration works.** | Cross-vendor — NVIDIA, AMD, Intel — without CUDA or ROCm. Accept that ORT's Vulkan EP is preview-grade and ncnn conversion is per-model work. |
| D13 | **No model is trained by this project.** Both tiers run pretrained checkpoints. | Tier 1 uses DeepFilterNet3; Tier 2 uses a pretrained TSE checkpoint. Training is the R7b contingency and a separate plan (see §10 Q1). |
| D10 | **Enrolment: ~15 s total, as 3 takes of ~5 s, SNR-gated, averaged, verified.** | Embeddings saturate around 5–10 s; a long single take absorbs room tone and teaches the profile the room, not the voice. |
| D11 | **Tier 2 model family: target-speaker extraction, not blind separation.** | Blind separation has the permutation problem; enrolment resolves which stream is the target. |

### Rejected, with reasons

- **Own virtual audio device on Windows.** Months of kernel work plus annual certificates,
  in the path of every call. Kill it.
- **Bundling VB-Cable.** VB-Audio's licence forbids redistributing or bundling the full
  cable; only the unmodified trial may ride along.
- **APO / VST inside EqualizerAPO.** GPL neighbours, fiddly setup, inherits its limits.
- **Forking NoiseTorch into a new project.** GPL-3.0 is contagious; takes D5 with it.
- **Monitoring / sidetone.** 40–80 ms of your own voice is a cheap reverb.
- **PESQ, STOI as a gate.** Wrong objective for enhancement.
- **A single noise suppressor for music and talkers.** Structurally impossible: both
  interferers *are* speech or near-speech, and the model has no notion of the target.
- **"Longer enrolment = better suppression."** False. Enrolment length only affects
  identity matching, and it saturates. Longer takes actively hurt by absorbing room tone.
- **Telemetry / crash reporting that includes audio.** One chance at trust.

---

## 3. Architecture

```
                     Linux                                  Windows
   ┌───────────────────────────────┐      ┌───────────────────────────────────┐
   │ NoiseTorch-ng (GPL-3.0)       │      │ Meet / Discord / Zoom / OBS       │
   │   patched: pluggable backend  │      │   open "Scream" capture device    │
   │   virtual source in PipeWire  │      │   Scream driver (MS-PL, signed)   │
   └───────────▲───────────────────┘      └──────────────▲────────────────────┘
               │ PCM over pipe                          │ 48 kHz PCM, UDP
   ┌───────────┴────────────────────────────────────────┴────────────────────┐
   │ ns-core  (MIT)  — portable, no OS audio API, no GUI                    │
   │                                                                        │
   │  Tier 1 (CPU):   capture → HPF → peak-aware gain → DFN3 → VAD mixer    │
   │                                 → spectral floor → out  ≤80 ms        │
   │  Tier 2 (GPU):   capture → HPF → gain → TSE(embedding) → limiter       │
   │                                 → out  ≤300 ms                         │
   │                                                                        │
   │  Enrolment: 3×5 s takes → SNR gate → embeddings → average → verify     │
   └────────────────────────────────────────────────────────────────────────┘
```

`ns-core` knows nothing about PipeWire, WASAPI, or Scream. It reads frames and writes
frames. That is what keeps it MIT alongside a GPL patch, and portable when the attach layer
changes.

### Tier 1 pipeline (unchanged, still the default)

1. **DC / rumble high-pass (~60 Hz).**
2. **DFN3** — 48 kHz, 10 ms hop. Order changed 2026-12-15: the gain stage moved *after*
   the model. Pre-gain stepped at every hop boundary into the model's STFT (−2.7 dB
   measured) and duplicates DFN3's own internal normalisation. See `ns-core/RESULTS.md`.
3. **Peak-aware gain normalise, slowly, applied per sample.** Must be peak-limited, not
   plain RMS scaling: the supplied person sample peaks at −1.1 dBFS with crest factor
   20.6, so naive normalisation clips it. True-peak ceiling ≈ −3 dBFS, lookahead limiter.
4. **VAD-gated mixer** — blend suppressed and raw per frame by voice probability: full
   suppression on noise-only frames, conservative on onsets and sibilants. Prevents the
   "grade A → warbling consonants" failure.
5. **Spectral floor** — never attenuate below a floor, so silence sounds like a quiet room
   rather than a dead codec.
6. **Output** — interleaved PCM to the attach layer.

### Tier 2 pipeline (new, gated behind Task 0)

1. Same high-pass and peak-aware gain (shared code, shared tests).
2. **TSE model conditioned on the enrolled embedding.** This replaces DFN3 rather than
   running after it — running a suppressor first destroys the cues a separator needs.
3. **Output limiter**, true peak ≤ −3 dBFS.
4. **Internal rate:** decide 16 kHz vs 48 kHz in Task 0. 16 kHz is far cheaper and is what
   most separation models expect; the audible cost is dulled sibilance.

### The permutation problem, and why enrolment is not optional

Blind separation models emit N streams in **arbitrary order**, and the order can swap
mid-call. Without an embedding you get diarisation churn: your own voice jumping between
outputs, mid-sentence. Enrolment resolves which stream to keep. This must be tested on a
5-minute two-talker clip, not a 30-second one.

### PCM protocol (the process boundary)

- **Raw interleaved `f32` LE on stdin/stdout**, fixed-size reads. `--frames-per-chunk N`
  declares write granularity.
- `--rate 48000 --channels 1`.
- `--stats-fd 3` emits one JSON line per second: RMS in/out, VAD activity, tier in use,
  model latency, dropouts.
- **Backpressure rule:** if downstream blocks, drop the *oldest* frames and count them.
  Never buffer unboundedly; a growing queue is a latency bug.

---

## 4. Latency budgets

### Tier 1 — Clean (ceiling 80 ms)

| Stage | Typical | Worst |
|---|---|---|
| Capture buffer | 10 | 20 |
| DFN3 lookahead | 20 | 20 |
| Resample to 48 kHz (44.1 kHz sources only) | 5 | 10 |
| Scream UDP + driver | 3 | 5 |
| Output buffer | 10 | 20 |
| **Total** | **~48** | **~75** |

### Tier 2 — Isolate (ceiling 300 ms)

| Stage | Typical | Worst |
|---|---|---|
| Capture buffer | 20 | 40 |
| Model context window | 100–200 | 220 |
| Model compute (GPU), measured in Task 0 | 10–30 | 40 |
| Output buffer | 20 | 40 |
| **Total** | **~150–270** | **~300** |

Tier 2 numbers are **placeholders until Task 0 measures them.** Reporting a measured value
in the UI and in `--stats-fd` is mandatory; exceeding either ceiling is a test failure.

---

## 5. Quality gate

### Metrics

**Tier 1:** DNSMOS **P.835** on three axes independently — **SIG**, **BAK**, **OVRL**. A
suppressor that buys BAK with SIG has failed. Never report a single number.

**Tier 2:** all of the following, because each one alone can be gamed:

| Metric | What it catches |
|---|---|
| **SI-SDRi** vs the known clean target | Did the interferer actually go down, and the voice survive? |
| **Speaker-embedding cosine** output vs enrolment | Is the surviving voice *you*? Must also beat the interferer's cosine. |
| **DNSMOS P.835** | Naturalness, and no codec artefacts |
| **Blind A/B** vs four references | The only thing that catches pumping |

**DNSMOS alone would pass a two-voice mixture.** That is the specific trap here: BAK rewards
removing *noise*, and in the person clip the "noise" is speech. Identity must be measured
directly.

**DNSMOS is now implemented** — `tools/dnsmos.py`, a faithful reimplementation of the
P.835 path of upstream `dnsmos_local.py` (16 kHz, 9.01 s segments, 1 s hop, published cubic
mapping). P.808 is skipped because it needs librosa/numba, which have no Python 3.14 wheels;
P.835 needs only numpy + onnxruntime. Validated on a known clean/noisy pair: BAK 4.16 → 2.67
while SIG stays flat (3.54 → 3.59), which is the correct signature.

**Measured noise floor: per-segment OVRL std = 0.178** (SIG 0.151, BAK 0.064). A 10 s clip
yields one 9.01 s segment, so **any difference under ~0.18 OVRL is unresolvable.** Set
thresholds from this, not from taste. This already voided one of my own readings.

**Measured 2026-12-15: SI-SDR cannot gate this project.** It is unusable for any chain
containing an IIR filter or an AGC. A 60 Hz high-pass — magnitude response untouched above
80 Hz, audibly negligible — costs **8.8 dB** of SI-SDR, and the cost is identical whether
the filter runs before or after the model. A slow gain stage is charged as distortion
because SI-SDR fits a single global scale. SI-SDR stays useful for one thing only:
comparing model output against model output, which is how `ns-core` was proven numerically
equivalent to upstream `deep-filter` (corr 1.0000, 65.5 dB).

### Clip sets

| Set | Contents | Status |
|---|---|---|
| `dns` | DNS-Challenge noise sampler, external, checksummed | to acquire |
| `own` | **Recorded separately**: one talker into one mic; each interferer alone (music, second talker, keyboard, fan, café babble) | to record |
| `mix` | `own` sources at known SNRs (20/10/5/0 dB). **The only set with ground truth.** | to build |
| `clean` | Clean speech that must not degrade — regression set | to record |
| `transient` | Onsets and sibilants, for the Tier 1 mixer | to record |
| `swap` | 5-minute two-talker conversation, for permutation/identity drift | to record |
| `smoke` | The two supplied mic recordings | **have** |

The supplied samples are **smoke tests, not a gate**: 49 s total, dual-mono (L−R at
−91 dBFS so no stereo cues exist), already through ~51 kbps AAC, and no ground truth.

### Protocol

- Run baselines first, record numbers, **then** set thresholds.
- Any change to the pipeline requires a full re-run; `clean` regressions block merge.
- DNSMOS saturates near the top; numbers gate merges, blind A/B decides quality.

### Kill criteria

- **Task 0:** no candidate model separates audibly without damaging the target voice →
  Tier 2 is cut, and this becomes the single-tier product in the original design.
- **Task 0:** real-time factor > 1.0 on the target hardware at 300 ms → Tier 2 is cut, or
  the hardware floor moves and the README says so.
- **Task 0:** a candidate cannot be exported to the Vulkan path, or Vulkan is slower than
  CPU on the same box → that model drops out. Do not ship a converted model whose behaviour
  diverges from the reference.
- **Task 0 / R7b:** nothing off the shelf fits the hardware *and* quality bars → the
  contingency is training a small model. That is a separate project with its own plan. Do
  not start it by accident.
- Tier 1 does not beat **stock DFN3** on `ovrl` across `own` + `dns` → stop.
- Echo test (R1) degrades with speakers open → the mixer needs an echo guard first.

---

## 6. Enrolment spec

Purpose is identity only. **It does not improve suppression**, and it saturates: 5–10 s of
good audio beats 15 s of mediocre audio.

- **3 takes × ~5 s**, prompted sentences, quiet room, one held out for verification.
- **Gates:** reject a take below ~20 dB SNR, reject clipped audio (peak > −3 dBFS), reject
  DC offset. Reject with a reason the user can act on, not a silent quality loss.
- **Consistency:** embedding cosine between takes must be stable; instability means a
  contaminated profile and should force a re-record.
- **Verify:** compare the held-out utterance against the averaged embedding; fail loudly.
- **Storage:** local only, never transmitted, deletable, and treated as **biometric data**
  (it is a voiceprint). Say so in the UI.
- **Re-enrol** when the mic or headset changes materially, or when verification similarity
  drops.

---

## 7. Risks

**R1 — AEC-before-NS (highest).** WebRTC runs echo cancellation *before* noise suppression,
on the raw mic. With our output upstream, Chrome's canceller correlates against a processed,
time-varying, non-linear signal and can cancel *worse*. Test with speakers open, app on vs
off. Never test only in headphones.

**R2 — Fail-open path.** If the DSP process crashes or hangs the user must still have a
working microphone. A property of the attach layer: the virtual device must exist and pass
raw audio when nothing feeds it.

**R3 — Default-device hazard.** Never hijack the default. Warn loudly if anyone sets the
virtual device as their **output** — they hear nothing and file a bug.

**R4 — Trust.** A mic tap plus a capture device gets one chance. No telemetry, no network
calls beyond model weights (pinned in-repo, checksummed). Reproducible builds matter more
than features.

**R5 — Scream is someone else's driver.** Signing status, redistribution terms and supported
rates are outside our control. Accept as a v1 dependency with a documented exit back to a
loopback cable behind the same PCM protocol.

**R6 — GPL maintenance.** The NoiseTorch patch lives in upstream's licence and release
cadence. Keep `ns-core` attach-agnostic so this is a setback, not a rewrite.

**R7 — Hardware and inference path. (Blocking.)** The development machine has an **AMD
Polaris RX 470/480/570/580/590 (gfx803)**: no CUDA, no current ROCm, no `torch` installed,
~5 GB RAM free of 15 GB. The target floor is worse: **Intel UHD 620**, integrated graphics
at roughly 1 TFLOPS fp32 sharing system RAM. So:

- The PyTorch reference implementations of every candidate **cannot run as-is** here.
- ONNX Runtime's Vulkan EP is preview-grade with partial op coverage and per-node CPU
  fallback, which can be **slower than plain CPU**.
- ncnn conversion is per-model work against a limited op set, and streaming separation
  models are full of custom gating and normalisation ops that historically fail to convert.
- fp16 is broadly viable; int8 needs calibration and is patchy.

This is the most likely place the project dies, and it is why conversion is an explicit
gate (0d) rather than an afterthought.

**R7b — The model may not exist.** A model small and causal enough for UHD 620 at real time
is unlikely to be available off the shelf at usable separation quality. The heavyweight
options (SepFormer, MossFormer2) are ruled out by the hardware floor. If nothing fits, the
contingency is **training or fine-tuning a small TSE model**, which is a different project
with a dataset requirement, a training-compute requirement, and weeks of ML work. Decide
this deliberately, not by drifting into it.

**R8 — Identity drift.** Permutation and embedding mismatch cause your own voice to vanish
or swap mid-call. Test with `swap`.

**R9 — Model licences. (Blocking.)** Several separation toolkits ship permissive *code* with
restricted *weights*. Every candidate must be licence-checked before it enters the plan;
one non-commercial checkpoint in the path poisons the MIT/free claim.

**R10 — Enrolment is biometric.** A stored voiceprint is sensitive data. Local, deletable,
documented, and never in a crash dump.

---

## 8. Ship order, with stop gates

**Task 0 — Feasibility spike. Nothing else starts until this passes.**
Four gates, answered separately:

- **0a — Quality, offline, no real-time constraint.** Any CPU is sufficient; slow is fine.
  Run the two supplied clips plus the `mix` set through the candidate families. Measure
  SI-SDRi, speaker cosine, DNSMOS; listen. *Gate:* audible separation that does not wreck
  the target voice.
- **0b — Speed, on the real target.** Real-time factor of the winner at 300 ms and 48 kHz
  or 16 kHz, on both the Polaris and **UHD 620 class hardware** via Vulkan, with CPU
  measured as the control. *Gate:* RTF ≤ 1.0 with headroom, or Tier 2 is cut.
- **0c — Identity stability.** `swap` set, 5 minutes. *Gate:* no mid-call swap.
- **0d — Export and conversion feasibility.** For each candidate: torch → ONNX → ncnn/Vulkan,
  op by op. *Gate:* the model converts without approximating the parts that matter, **and**
  the Vulkan path is measurably faster than CPU on the same box. If Vulkan loses to CPU,
  drop Vulkan for that model rather than pretending.

**Candidate families to evaluate** (licence and availability unverified — that is part of
0a): SpeechBrain's SepFormer family; ClearerVoice-Studio's MossFormer2 SE/TSE; the WeSep
toolkit; VoiceFilter-Lite-style small enrolment-conditioned models; Demucs (music stems,
non-causal) for the music case specifically. They do not all solve the same problem —
score each per case, not overall.

**Include a zero-model baseline.** HPSS/REPET-style spectral median filtering exploits the
fact that background music repeats and is spectrally stable while speech moves. It costs
almost nothing, needs no GPU and no model, and removes steady or repetitive music
reasonably well — while failing on non-repetitive music and completely on a competing
voice. Run it so you learn what the neural model actually buys over free DSP, rather than
assuming. If a neural candidate cannot beat the median filter by a clear margin, it is not
worth its weight.

**No training.** Every candidate is a pretrained checkpoint. Nothing here is trained,
fine-tuned or distilled (D13).

**Task 1 — `ns-core` Tier 1 on a file.** No OS audio, no GUI. *Gate:* DNSMOS beats stock
DFN3 on `own` + `dns`.

> **STATUS 2026-12-15: built, verified, and the gate FIRED.** `ns-core` matches upstream
> `deep-filter` exactly (corr 1.0000, 65.5 dB), runs at RTF 0.05 CPU-only, adds 40 ms, and
> preserves length exactly. But on DNSMOS it **equals** stock DFN3 rather than beating it:
> full chain vs model-only OVRL 3.12/3.11, 3.08/3.10, 3.10/3.16 — every delta inside the
> 0.18 noise floor. Its real gains are over the *input*: +0.53 at 0 dB SNR, +0.89 on the
> music clip, +0.82 on the competing-talker clip, +0.02 at 20 dB SNR.
> So: no differentiator yet. The product is "DFN3, correctly integrated, on a platform with
> no Krisp" — defensible, but it must not be described as better than DeepFilterNet.

**Task 2 — Tier 1 VAD mixer.** *Gate:* `clean` no regression, `transient` no warble.

**Task 3 — Linux attach.** NoiseTorch backend, process boundary, fail-open. *Gate:* real
browser Meet call, ≤80 ms measured.

> **STATUS 2026-12-16: attach works, control surface built.** The patched NoiseTorch
> backend loads, spawns `ns-core`, streams real audio and unloads cleanly
> (`patches/noisetorch/NOTES.md`). The switch is now a Tauri app in `app/`: shadcn UI,
> Rust backend in `engine.rs`, and every action also available headless (`--status`,
> `--devices`, `--on`, `--off`) so it can be verified without clicking. Measured added
> latency 30 ms. Still open: a real Meet/Discord call (needs a mic that produces signal on
> this machine), the dead threshold control, and `PR_SET_PDEATHSIG` for the child.

**Task 4 — Windows attach.** PCM to Scream, fail-open. *Gate:* Discord and Meet open the
device simultaneously; uninstall leaves the audio stack clean.

**Task 5 — Tier 2 integration**, only if Task 0 passed. Enrolment flow, tier switch,
fallback to Tier 1 when the GPU is absent or busy.

> **DEFERRED 2026-12-16.** Tier 2 is shelved until someone needs music rejection badly
> enough to justify it. Everything that blocks it moves with it: Task 0, the Vulkan model
> budget, enrolment, and the whole of §6. Tier 1 carries the product alone.

**Task 6 — Echo test (R1).** Speakers open, app on vs off, recorded.

---

## 9. Verify before trusting

| # | Claim | Verify by |
|---|---|---|
| V1 | A process boundary keeps the MIT core clean beside a GPL-3.0 patch | GPL-savvy review. Legal call. |
| V2 | Scream's released driver is attestation-signed and MS-PL permits shipping that binary | Read the release page and LICENSE |
| V3 | DeepFilterNet3 code **and** weights are MIT/Apache-2.0 | Read the repo and weight card |
| V4 | NoiseTorch-ng can accept an alternate backend | Read its source before Task 3 |
| V5 | Scream supports 48 kHz mono and multiple clients | Measure |
| V6 | **Whether any candidate TSE model can run on gfx803 at all**, via Vulkan EP, ncnn or DirectML | Task 0b — this is the project's main risk |
| V7 | **Per-model weights licences** for every Tier 2 candidate | Read each model card before scoring |

---

## 10. Open questions still owed

**Q1 — RESOLVED 2026-12-15: decide after the spike.** If no off-the-shelf model fits the
UHD 620 floor, the training question is settled *with evidence*, after 0a/0d — not
committed to up front. Consequences, recorded so they cannot drift:

- No ML work, no dataset acquisition and no training compute comes before Task 0 reports.
- Task 0 must therefore produce a **ranked verdict**, not a pass/fail: which candidates
  failed on quality, which on throughput, which on conversion, and by how much.
- If the verdict is "all fail," the next conversation is a separate plan with its own
  budget. Tier 1 ships regardless, because Task 1 does not depend on any of this.

**Q2 — Whose call does this have to survive?** Name the person and the situation. Without
this there is no acceptance test.

**Q3 — Which existing attempt has been installed and lived with, and precisely how did it
fail?** That failure sentence is the product requirement.

**Q4 — Is a 16 kHz Bluetooth headset path in scope**, or a documented non-goal?

**Q5 — Is Tier 2's audience actually there?** With D9 amended, integrated GPUs are supported
— which is more people than before, but they are also the machines least able to run a
separation model. If the answer is that most real machines can't, Tier 2 is a personal
feature wearing a product's clothes, and Tier 1 is what you actually ship.
