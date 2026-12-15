#!/usr/bin/env bash
# Run one audio file through the Tier 1 variants and report levels.
#
#   tools/run_case.sh <input-audio> <outdir>
#
# Produces, in <outdir>:
#   in.raw      decoded input, raw f32 LE mono 48 kHz
#   dry.wav     HPF + gain + limiter only (no model) — plumbing check
#   stock.wav   DFN3 with all our stages bypassed — the baseline to beat
#   tier1.wav   the actual Tier 1 pipeline
#   *.jsonl     per-second stats per variant
#
# NOTE: ffmpeg/ffprobe in this shell are shadowed by bundled Vibe libraries, so
# LD_LIBRARY_PATH must be cleared. That is why the unset is here and not implied.

set -euo pipefail
unset LD_LIBRARY_PATH LD_PRELOAD

IN=${1:?usage: run_case.sh <input-audio> <outdir>}
OUT=${2:?usage: run_case.sh <input-audio> <outdir>}
mkdir -p "$OUT"

HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN="$HERE/ns-core/target/release/ns-core"
[ -x "$BIN" ] || { echo "build ns-core first: (cd ns-core && cargo build --release)" >&2; exit 1; }

RAW="$OUT/in.raw"
ffmpeg -hide_banner -loglevel error -y -i "$IN" -map 0:a:0 -ac 1 -ar 48000 -f f32le "$RAW"

raw_to_wav() { # raw wav_out
  ffmpeg -hide_banner -loglevel error -y -f f32le -ar 48000 -ac 1 -i "$1" "$2"
}

echo "== tier variants =="
"$BIN" --dry       --stats-fd 3 < "$RAW" > "$OUT/dry.raw"   3> "$OUT/dry.jsonl"
"$BIN" --no-hpf --no-gain --no-limiter --stats-fd 3 < "$RAW" > "$OUT/stock.raw" 3> "$OUT/stock.jsonl"
"$BIN"             --stats-fd 3 < "$RAW" > "$OUT/tier1.raw" 3> "$OUT/tier1.jsonl"

for v in dry stock tier1; do raw_to_wav "$OUT/$v.raw" "$OUT/$v.wav"; done

echo
printf '%-10s %10s %10s %10s %8s\n' variant mean_dB peak_dB rms_dB length_s
for v in in dry stock tier1; do
  f="$OUT/$v.raw"
  [ "$v" = in ] && f="$RAW"
  stats=$(ffmpeg -hide_banner -nostats -f f32le -ar 48000 -ac 1 -i "$f" \
            -af astats=metadata=0 -f null - 2>&1)
  mean=$(ffmpeg -hide_banner -nostats -f f32le -ar 48000 -ac 1 -i "$f" -af volumedetect -f null - 2>&1 | grep -o 'mean_volume: .*' | head -1 | awk '{print $2}')
  peak=$(echo "$stats" | grep -m1 'Peak level dB' | awk '{print $NF}')
  rms=$(echo "$stats"  | grep -m1 'RMS level dB'  | awk '{print $NF}')
  dur=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$f" 2>/dev/null || echo "?")
  printf '%-10s %10s %10s %10s %8s\n' "$v" "$mean" "$peak" "$rms" "$dur"
done

echo
echo "wav outputs in $OUT"
