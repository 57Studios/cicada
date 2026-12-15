#!/usr/bin/env bash
# Score every ns-core variant with DNSMOS P.835 on one input.
#
#   tools/score_all.sh <input-audio> [label]
#
# Prints a table of SIG / BAK / OVRL. DNSMOS is reference-free, so this works on
# real recordings as well as on synthetic mixes — but "better" then means
# "higher MOS on that clip", which is a weaker claim than on ground-truth pairs.
#
# Caveat to keep in mind when reading the numbers: a 10.6 s clip yields exactly
# ONE 9.01 s segment, so each score carries segment variance. Treat differences
# under ~0.1 MOS as noise.
set -euo pipefail
unset LD_LIBRARY_PATH LD_PRELOAD

IN=${1:?usage: score_all.sh <input-audio> [label]}
LABEL=${2:-$(basename "$IN")}
HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN="$HERE/ns-core/target/release/ns-core"
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT

ffmpeg -hide_banner -loglevel error -y -i "$IN" -map 0:a:0 -ac 1 -ar 48000 -f f32le "$W/in.raw"

# variant name | ns-core args
variants=(
  "model only|--no-hpf --no-gain --no-limiter --floor-db -120"
  "hpf+model|--no-gain --no-limiter --floor-db -120"
  "full chain|"
  "mix 0.15|--no-hpf --no-gain --no-limiter --floor-db -120 --mix-strength 0.15"
  "mix 0.30|--no-hpf --no-gain --no-limiter --floor-db -120 --mix-strength 0.30"
  "atten_lim 12dB|--no-hpf --no-gain --no-limiter --floor-db -120 --atten-lim-db 12"
)

printf '%-16s %6s %6s %6s\n' variant SIG BAK OVRL
cp "$W/in.raw" "$W/00_input.raw"
printf '%-16s ' "input (raw)"
python3 "$HERE/tools/dnsmos.py" --raw "$W/00_input.raw" 2>/dev/null | tail -1 | awk '{printf "%6s %6s %6s\n", $2, $3, $4}'

i=1
for v in "${variants[@]}"; do
  name=${v%%|*}
  args=${v#*|}
  # shellcheck disable=SC2086
  "$BIN" --quiet $args < "$W/in.raw" > "$W/$i.raw" 2>/dev/null
  printf '%-16s ' "$name"
  python3 "$HERE/tools/dnsmos.py" --raw "$W/$i.raw" 2>/dev/null | tail -1 | awk '{printf "%6s %6s %6s\n", $2, $3, $4}'
  i=$((i+1))
done

echo
echo "input: $LABEL  ($(ffprobe -v error -show_entries format=duration -of csv=p=0 "$IN" 2>/dev/null)s)"
echo "note: 1 segment per ~10.6 s clip — differences under ~0.1 MOS are noise."
