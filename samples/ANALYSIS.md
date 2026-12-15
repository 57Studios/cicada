# Sample analysis — measurement record

Generated 2026-12-15 against the two files added to `samples/`.
All figures measured with ffmpeg; commands at the bottom so they are reproducible.

## Summary

| | `CallwMusicInBackground.mp3` | `CallwPersonInBackground.mp3` |
|---|---|---|
| Duration | 13.00 s | 36.22 s |
| Format | AAC, 48 kHz, **stereo container, dual-mono content** | same |
| Bitrate | ~51.9 kbps | ~50.8 kbps |
| Extra streams | 3 non-audio data streams | 3 non-audio data streams |
| Mean level | −27.3 dBFS | −27.4 dBFS |
| **Peak level** | −8.8 dBFS | **−1.1 dBFS** |
| **Crest factor** | 8.4 | **20.6** |
| DC offset | −0.000007 | −0.000035 |
| Gaps ≥0.35 s below −38 dB | **none** | 8 gaps, 0.40–0.66 s |
| L−R (side) level | **−91.0 dBFS** | **−91.0 dBFS** |
| Content | music | speech |

## Measured band profile (mean dBFS per band)

| Band | Music clip | Person clip |
|---|---|---|
| 40–120 Hz | −34.1 | −35.7 |
| 120–300 Hz | −30.4 | −31.2 |
| 300–1000 Hz | −31.2 | −30.3 |
| 1000–3000 Hz | −37.0 | −36.5 |
| 3000–6000 Hz | −44.8 | −43.5 |
| 6000–14000 Hz | −48.6 | −48.7 |

The two are near-identical within 2 dB at every band. Same recording chain, same
codec, same approximate level. Treat them as one capture setup, not two conditions.

## What the spectrograms show

**Music clip — genuinely music, and it sits in the male voice's pitch range.**
Stable horizontal harmonic stacks with a fundamental around 130 Hz, harmonic series
clearly resolved to ~700 Hz, note boundaries at roughly 0.8 / 1.2 / 1.6 / 2.1 / 2.5 s,
plus a broadband wash above 2.6 kHz. No gaps in 13 s: continuous.

**Person clip — genuinely speech, single talker into one path as far as the
spectrogram can tell.** Moving formants with characteristic transitions, vowel
harmonic bursts at 200–600 Hz, fricative wash. The eight gaps are full-band, i.e.
real absences of signal rather than a gate closing on noise.

## Consequences for the plan

**1. Dual mono, so no stereo cues exist.** L−R is −91 dBFS, which is digital silence.
Any separation trick based on spatial position (mid/side rejection, stereo width,
inter-channel correlation) is impossible on this material. Everything is mono.

**2. The two clips are exactly the two cases PLAN.md lists as non-goals.** This is the
central finding:

- The music's harmonic stack occupies **100–700 Hz, overlapping a male voice's
  fundamental**. DeepFilterNet3's voiced-speech detector will intermittently classify
  music as speech, giving the worst outcome: music ducking in and out as the detector
  flips. Removing music while keeping a voice is **speech separation**, a different
  model class — and it is not what Krisp does either.
- In the person clip, *both* talkers are speech. A noise suppressor has no concept of
  "the one I want". It will pass both or attenuate both. Selecting one talker is
  **target-speaker extraction**, which needs enrolment or diarisation.

**3. Peak −1.1 dBFS with crest factor 20.6 invalidates the naive RMS normaliser.**
Pipeline step 2 in PLAN.md ("gain normalise to target RMS") would clip this file on
the way in. It must be peak-aware, with a lookahead limiter and a true-peak output
ceiling around −3 dBFS.

**4. Neither file is a reference.** No clean counterpart, no clean/noisy pair of the
same utterance, no SNR labels, no statement of which talker is the target. DNSMOS
P.835 is reference-free, so these are usable as **smoke tests** — listen for pumping,
ducking, warbling on onsets — but they cannot be the quality gate. They also cannot
produce SI-SDR, and they cannot test "does clean speech survive" because there is no
clean speech in them.

**5. They are 49 seconds of material total.** Failure modes worth catching run
longer than that: pump between words, sustain on a held note, recovery after a door
slam.

**6. Unresolved: which side of the call is this?** If these are recordings of a
*meeting* rather than one microphone, they contain the far-end participant mixed into
the signal — audio this device never sees, because it only ever processes the local
mic. That has to be answered before either file is used as evidence of anything.

## What test material actually needs to look like

Neither supplied file can supply ground truth, so build it synthetically:

1. **Record sources separately**, one talker into one mic, and each interferer alone:
   music, second talker, keyboard, fan, café babble.
2. **Mix at known SNRs yourself** — 20, 10, 5, 0 dB. This is the only way to get
   ground truth: you keep the clean track, so you get real SNR, real SI-SDR, and a
   real "did the voice survive" check.
3. **Keep a clean-speech regression set** that must not degrade — the supplied files
   cannot serve this role.
4. **Then** use the two supplied clips as smoke tests, because they are realistic
   and they are the failure cases.

## Reproducing the measurements

Three extra data streams mean `-map 0:a` is required. ffprobe/ffmpeg in this shell
needed `LD_LIBRARY_PATH` unset to avoid the bundled Vibe libraries shadowing the
system ones.

```bash
cd samples
for f in *.mp3; do
  ffprobe -v error -show_entries stream=index,codec_type,codec_name,sample_rate,channels \
          -show_entries format=duration,bit_rate -of compact "$f"
  ffmpeg -hide_banner -nostats -i "$f" -map 0:a -af volumedetect -f null -
  ffmpeg -hide_banner -nostats -i "$f" -map 0:a -af "pan=mono|c0=0.5*c0-0.5*c1,volumedetect" -f null -   # side
  ffmpeg -hide_banner -nostats -i "$f" -map 0:a -af silencedetect=n=-38dB:d=0.35 -f null -
done
```
