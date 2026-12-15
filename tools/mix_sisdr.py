#!/usr/bin/env python3
"""Build a known-SNR mix and score SI-SDR against the clean reference.

Pure stdlib: this machine has no numpy and no pip, and the metric is small enough
that it does not matter.

  mix_sisdr.py mix   <speech.raw> <interferer.raw> <snr_db> <out.raw>
  mix_sisdr.py score <ref.raw> <estimate.raw>

`mix` writes speech + interferer scaled to the requested SNR, where SNR is
defined as 10*log10(P_speech / P_interferer). Ground truth is preserved because
the clean speech file is untouched.

`score` prints SI-SDR in dB. Scale-invariant, so downstream gain staging does not
flatter or penalise the result. Values below ~0 dB mean the estimate is closer to
the error than to the target.
"""
import array
import math
import sys


def read_f32(path):
    a = array.array("f")
    with open(path, "rb") as f:
        data = f.read()
    a.frombytes(data[: (len(data) // 4) * 4])
    if sys.byteorder == "big":
        a.byteswap()
    return a


def write_f32(path, a):
    if sys.byteorder == "big":
        a.byteswap()
    with open(path, "wb") as f:
        f.write(a.tobytes())


def power(a):
    if not a:
        return 0.0
    return sum(float(x) * float(x) for x in a) / len(a)


def cmd_mix(speech_path, noise_path, snr_db, out_path):
    speech = read_f32(speech_path)
    noise = read_f32(noise_path)
    n = min(len(speech), len(noise))
    speech = speech[:n]
    noise = noise[:n]

    ps, pn = power(speech), power(noise)
    if pn <= 0.0 or ps <= 0.0:
        raise SystemExit("mix: one of the inputs is silent")

    # Want 10*log10(ps / pn_scaled) == snr_db
    pn_target = ps / (10.0 ** (snr_db / 10.0))
    scale = math.sqrt(pn_target / pn)

    out = array.array("f", [0.0]) * 0
    out = array.array("f", (speech[i] + scale * noise[i] for i in range(n)))
    write_f32(out_path, out)

    peak = max(abs(x) for x in out) if n else 0.0
    print(
        f"mix: n={n} ({n/48000:.2f}s) snr={snr_db} dB "
        f"noise_scale={scale:.4f} mix_peak_dbfs={20*math.log10(peak) if peak>0 else -999:.2f}"
    )


def si_sdr(ref, est):
    """SI-SDR(est, ref) with the optimal scale factor fitted out."""
    n = min(len(ref), len(est))
    if n == 0:
        return float("-inf")
    num = 0.0
    den = 0.0
    for i in range(n):
        r = float(ref[i])
        num += r * float(est[i])
        den += r * r
    if den <= 0.0:
        return float("-inf")
    alpha = num / den
    tgt = 0.0
    err = 0.0
    for i in range(n):
        r = float(ref[i])
        t = alpha * r
        e = float(est[i]) - t
        tgt += t * t
        err += e * e
    if err <= 0.0:
        return float("inf")
    if tgt <= 0.0:
        return float("-inf")
    return 10.0 * math.log10(tgt / err)


def cmd_score(ref_path, est_path):
    ref = read_f32(ref_path)
    est = read_f32(est_path)
    print(f"{si_sdr(ref, est):.2f}")


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    cmd = sys.argv[1]
    if cmd == "mix" and len(sys.argv) == 6:
        cmd_mix(sys.argv[2], sys.argv[3], float(sys.argv[4]), sys.argv[5])
    elif cmd == "score" and len(sys.argv) == 4:
        cmd_score(sys.argv[2], sys.argv[3])
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
