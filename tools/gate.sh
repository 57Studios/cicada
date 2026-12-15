#!/usr/bin/env bash
# Ground-truth gate for Tier 1.
#
# Builds speech+music mixes at known SNR from the two supplied samples (clean
# speech is the reference, so SI-SDR is computable — something the raw files
# alone cannot provide), then scores every variant against that reference.
#
#   tools/gate.sh <speech-audio> <interferer-audio> <outdir> [snr_db ...]
#
# Default SNRs: 10 dB and 0 dB. 0 dB is intentionally harsh: music as loud as speech.

set -euo pipefail
unset LD_LIBRARY_PATH LD_PRELOAD

SPEECH=${1:?usage: gate.sh <speech> <interferer> <outdir> [snr_db...]}
NOISE=${2:?usage: gate.sh <speech> <interferer> <outdir> [snr_db...]}
OUT=${3:?usage: gate.sh <speech> <interferer> <outdir> [snr_db...]}
shift 3
SNRS=("$@")
[ ${#SNRS[@]} -eq 0 ] && SNRS=(10 0)

HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN="$HERE/ns-core/target/release/ns-core"
MIX="$HERE/tools/mix_sisdr.py"
mkdir -p "$OUT"

ffmpeg -hide_banner -loglevel error -y -i "$SPEECH" -map 0:a:0 -ac 1 -ar 48000 -f f32le "$OUT/speech.raw"
ffmpeg -hide_banner -loglevel error -y -i "$NOISE"  -map 0:a:0 -ac 1 -ar 48000 -f f32le "$OUT/noise.raw"

# Match lengths to the shorter file so the reference stays exact.
LEN=$(( $(stat -c%s "$OUT/speech.raw") < $(stat -c%s "$OUT/noise.raw") ? $(stat -c%s "$OUT/speech.raw") : $(stat -c%s "$OUT/noise.raw") ))
head -c "$LEN" "$OUT/speech.raw" > "$OUT/speech.trim.raw"; mv "$OUT/speech.trim.raw" "$OUT/speech.raw"
head -c "$LEN" "$OUT/noise.raw"  > "$OUT/noise.trim.raw";  mv "$OUT/noise.trim.raw"  "$OUT/noise.raw"

printf '%-6s %-10s %10s\n' snr variant si_sdr_db
for snr in "${SNRS[@]}"; do
  python3 "$MIX" mix "$OUT/speech.raw" "$OUT/noise.raw" "$snr" "$OUT/mix_${snr}.raw" >/dev/null

  "$BIN" --quiet --dry                          < "$OUT/mix_${snr}.raw" > "$OUT/mix_${snr}.dry.raw"
  "$BIN" --quiet --no-hpf --no-gain --no-limiter < "$OUT/mix_${snr}.raw" > "$OUT/mix_${snr}.stock.raw"
  "$BIN" --quiet                                 < "$OUT/mix_${snr}.raw" > "$OUT/mix_${snr}.tier1.raw"

  for v in mix dry stock tier1; do
    f="$OUT/mix_${snr}.${v}.raw"
    [ "$v" = mix ] && f="$OUT/mix_${snr}.raw"
    printf '%-6s %-10s %10s\n' "$snr" "$v" "$(python3 "$MIX" score "$OUT/speech.raw" "$f")"
  done
done

echo
echo "raw mixes and estimates in $OUT"
echo "reference = the speech file, unmodified."
