#!/usr/bin/env python3
"""DNSMOS P.835 scorer — SIG / BAK / OVRL.

A reimplementation of the P.835 path of microsoft/DNS-Challenge's
`DNSMOS/dnsmos_local.py`, minus P.808. That omission is deliberate: P.808 needs
`librosa`, which drags in numba/llvmlite, which have no wheels for this Python
(3.14). P.835 takes raw audio, so it needs only numpy + onnxruntime.

Fidelity notes, because a mis-preprocessed DNSMOS gives plausible numbers that
mean nothing:

  * 16 kHz, 9.01 s segments (int(9.01*16000) = 144160 samples), 1 s hop — exactly
    as upstream.
  * Audio shorter than 9.01 s is padded by repeating the whole signal, upstream's
    behaviour (not zero-padding).
  * `input_1` carries the raw waveform, float32, shape (1, 144160).
  * Model outputs are raw and get the published non-personalised cubic mapping:
        ovr: [-0.06766283, 1.11546468, 0.04602535]
        sig: [-0.08397278, 1.22083953, 0.0052439]
        bak: [-0.13166888, 1.60915514, -0.39604546]
  * Segment scores are averaged.
  * Deviation: resampling to 16 kHz is done by ffmpeg (soxr) rather than
    librosa, and the official path also uses soxr, so this should be equivalent
    to within resampler differences.

Usage:
  tools/dnsmos.py <audio-file> [<audio-file> ...]
  tools/dnsmos.py --raw <raw-f32le-48k> [...]    # skip decoding

Prints one JSON object per file, plus a table.
"""
import json
import os
import subprocess
import sys

import numpy as np
import onnxruntime as ort

SR = 16000
INPUT_LENGTH = 9.01
MODEL_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "vendor", "dnsmos")

P_SIG = np.poly1d([-0.08397278, 1.22083953, 0.0052439])
P_BAK = np.poly1d([-0.13166888, 1.60915514, -0.39604546])
P_OVR = np.poly1d([-0.06766283, 1.11546468, 0.04602535])


def load_audio(path, raw=False):
    if raw:
        # Raw f32 LE at 48 kHz, as produced by ns-core / ffmpeg pipelines.
        a = np.fromfile(path, dtype="<f4")
        tmp = "/tmp/dnsmos/_rs.raw"
        os.makedirs("/tmp/dnsmos", exist_ok=True)
        with open(tmp, "wb") as f:
            f.write(a.astype("<f4").tobytes())
        out = subprocess.run(
            ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
             "-f", "f32le", "-ar", "48000", "-ac", "1", "-i", tmp,
             "-ar", str(SR), "-f", "f32le", "pipe:1"],
            capture_output=True, check=True, env={**os.environ, "LD_LIBRARY_PATH": ""},
        )
        return np.frombuffer(out.stdout, dtype="<f4").astype(np.float32)

    out = subprocess.run(
        ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-i", path,
         "-map", "0:a:0", "-ac", "1", "-ar", str(SR), "-f", "f32le", "pipe:1"],
        capture_output=True, check=True, env={**os.environ, "LD_LIBRARY_PATH": ""},
    )
    return np.frombuffer(out.stdout, dtype="<f4").astype(np.float32)


def score(audio, sess):
    len_samples = int(INPUT_LENGTH * SR)
    if len(audio) == 0:
        raise SystemExit("dnsmos: empty audio")
    while len(audio) < len_samples:
        audio = np.append(audio, audio)

    num_hops = int(np.floor(len(audio) / SR) - INPUT_LENGTH) + 1
    segs = []
    for idx in range(max(num_hops, 1)):
        seg = audio[idx * SR: int((idx + INPUT_LENGTH) * SR)]
        if len(seg) < len_samples:
            continue
        segs.append(seg)

    sigs, baks, ovrs = [], [], []
    for seg in segs:
        x = seg.astype(np.float32)[np.newaxis, :]
        raw = sess.run(None, {"input_1": x})[0][0]
        sig_raw, bak_raw, ovr_raw = float(raw[0]), float(raw[1]), float(raw[2])
        sigs.append(float(P_SIG(sig_raw)))
        baks.append(float(P_BAK(bak_raw)))
        ovrs.append(float(P_OVR(ovr_raw)))
    return {
        "sig": float(np.mean(sigs)),
        "bak": float(np.mean(baks)),
        "ovrl": float(np.mean(ovrs)),
        "segments": len(segs),
        "len_sec": round(len(audio) / SR, 2),
    }


def main():
    args = sys.argv[1:]
    if not args:
        raise SystemExit(__doc__)
    raw = "--raw" in args
    files = [a for a in args if a != "--raw"]

    model = os.path.join(MODEL_DIR, "sig_bak_ovr.onnx")
    if not os.path.exists(model):
        raise SystemExit(f"missing model: {model}")
    sess = ort.InferenceSession(model, providers=["CPUExecutionProvider"])

    results = []
    for f in files:
        r = score(load_audio(f, raw=raw), sess)
        r["file"] = os.path.basename(f)
        results.append(r)
        print(json.dumps(r))

    print()
    print(f"{'file':<34} {'SIG':>6} {'BAK':>6} {'OVRL':>6}  segs")
    for r in results:
        print(f"{r['file'][:34]:<34} {r['sig']:6.2f} {r['bak']:6.2f} {r['ovrl']:6.2f}  {r['segments']}")


if __name__ == "__main__":
    main()
