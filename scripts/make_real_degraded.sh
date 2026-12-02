#!/usr/bin/env bash
set -euo pipefail

# Usage: bash scripts/make_real_degraded.sh <base_clip_1> [base_clip_2 ...]
# Writes degraded ground-truth clips and labels.json into ./truth (or TRUTH_DIR).

if [ "$#" -lt 1 ]; then
  echo "Usage: $0 <base_clip_1> [base_clip_2 ...]" >&2
  exit 1
fi

TRUTH_DIR="${TRUTH_DIR:-./truth}"
mkdir -p "$TRUTH_DIR"

LABELS_JSON="$TRUTH_DIR/labels.json"
echo "{" > "$LABELS_JSON"
FIRST_ENTRY=1

add_label() {
  local fname="$1"
  local json_body="$2"
  if [ "$FIRST_ENTRY" -eq 0 ]; then
    echo "," >> "$LABELS_JSON"
  fi
  FIRST_ENTRY=0
  printf '  "%s": %s' "$fname" "$json_body" >> "$LABELS_JSON"
}

for SRC in "$@"; do
  BASE="$(basename "$SRC")"
  NAME="${BASE%.*}"

  echo "Processing base clip: $SRC -> $NAME"

  # Probe duration and source dimensions
  DUR=$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$SRC")
  W=$(ffprobe -v error -select_streams v:0 -show_entries stream=width -of default=noprint_wrappers=1:nokey=1 "$SRC")
  H=$(ffprobe -v error -select_streams v:0 -show_entries stream=height -of default=noprint_wrappers=1:nokey=1 "$SRC")
  MID=$(awk -v d="$DUR" 'BEGIN { printf "%.2f", d / 2.0 }')

  # 1. Steady negative control (re-encoded copy, no camera shake)
  F_STEADY="${NAME}_steady.mp4"
  ffmpeg -y -v error -i "$SRC" -an -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_STEADY"
  add_label "$F_STEADY" '{"blur": false, "darkness": false, "overexposure": false, "shake": false, "idle": false}'

  # 2. Shaky: crop with smooth drift + multi-frequency 2-6 Hz oscillation (~3.5% amplitude), evaluated per source frame
  F_SHAKY="${NAME}_shaky.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "crop=trunc(iw*0.90/2)*2:trunc(ih*0.90/2)*2:x='iw*0.05+iw*0.035*(0.5*sin(2*PI*2.3*t)+0.3*sin(2*PI*4.7*t+1.1)+0.2*cos(2*PI*0.6*t))':y='ih*0.05+ih*0.035*(0.5*cos(2*PI*2.9*t)+0.3*sin(2*PI*5.3*t+0.7)+0.2*sin(2*PI*0.4*t))',scale=${W}:${H}" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_SHAKY"
  add_label "$F_SHAKY" '{"shake": true}'

  # 3a. Dark (strong)
  F_DARK="${NAME}_dark.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "eq=brightness=-0.45:contrast=0.45" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_DARK"
  add_label "$F_DARK" '{"darkness": true}'

  # 3b. Dark (mild)
  F_DARK_MILD="${NAME}_dark_mild.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "eq=brightness=-0.28:contrast=0.65" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_DARK_MILD"
  add_label "$F_DARK_MILD" '{"darkness": true}'

  # 4a. Blurry (sigma 2)
  F_BLUR2="${NAME}_blurry_s2.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "gblur=sigma=2" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_BLUR2"
  add_label "$F_BLUR2" '{"blur": true}'

  # 4b. Blurry (sigma 6)
  F_BLUR6="${NAME}_blurry_s6.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "gblur=sigma=6" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_BLUR6"
  add_label "$F_BLUR6" '{"blur": true}'

  # 5. Overexposed
  F_OVER="${NAME}_overexposed.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -vf "eq=brightness=0.50:contrast=0.45" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_OVER"
  add_label "$F_OVER" '{"overexposure": true}'

  # 6. Frozen: hold one frame for 4 seconds in the middle
  F_FROZEN="${NAME}_frozen.mp4"
  ffmpeg -y -v error -i "$SRC" -an \
    -filter_complex "[0:v]split=2[v1][v2];[v1]trim=0:${MID},setpts=PTS-STARTPTS,tpad=stop_mode=clone:stop_duration=4[head];[v2]trim=start=${MID},setpts=PTS-STARTPTS[tail];[head][tail]concat=n=2:v=1:a=0" \
    -c:v libx264 -pix_fmt yuv420p -crf 18 "$TRUTH_DIR/$F_FROZEN"
  add_label "$F_FROZEN" '{"idle": true}'
done

echo "" >> "$LABELS_JSON"
echo "}" >> "$LABELS_JSON"
echo "Done. Wrote degraded clips and $LABELS_JSON."
