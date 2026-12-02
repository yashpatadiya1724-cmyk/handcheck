#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-tests/fixtures}"
mkdir -p "$OUT_DIR"

echo "Generating synthetic test videos in $OUT_DIR ..."

# 1. Clean source clip: crisp textured pattern with steady horizontal scroll
ffmpeg -y -v error \
  -f lavfi -i "testsrc2=size=640x360:rate=15:duration=5" \
  -vf "scroll=horizontal=0.005:vertical=0" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/clean.mp4"

# 2. Blurred: heavy Gaussian blur
ffmpeg -y -v error -i "$OUT_DIR/clean.mp4" \
  -vf "gblur=sigma=8" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/blurred.mp4"

# 3. Darkened: underexposed while retaining underlying edges and motion
ffmpeg -y -v error -i "$OUT_DIR/clean.mp4" \
  -vf "eq=brightness=-0.45:contrast=0.45" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/darkened.mp4"

# 4. Overexposed: washed out bright while retaining underlying edges and motion
ffmpeg -y -v error -i "$OUT_DIR/clean.mp4" \
  -vf "eq=brightness=0.50:contrast=0.45" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/overexposed.mp4"

# 5. Shaky: continuous oscillating crop jumps across the full 5s clip
ffmpeg -y -v error -i "$OUT_DIR/clean.mp4" \
  -vf "crop=520:280:60+55*sin(n*1.05):40+35*cos(n*1.15)" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/shaky.mp4"

# 6. Frozen / Idle: 1s normal motion followed by 4s frozen last frame
ffmpeg -y -v error -t 1 -i "$OUT_DIR/clean.mp4" \
  -vf "tpad=stop_mode=clone:stop_duration=4" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 \
  "$OUT_DIR/frozen.mp4"

# 7. Duplicate: re-encoded copy of clean.mp4 (different bytes, same visual content)
ffmpeg -y -v error -i "$OUT_DIR/clean.mp4" \
  -c:v libx264 -pix_fmt yuv420p -crf 26 \
  "$OUT_DIR/duplicate.mp4"

cat > "$OUT_DIR/expected.json" << 'EOF'
{
  "clean.mp4": {
    "verdict": "PASS",
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "blurred.mp4": {
    "expect_blur": true,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "darkened.mp4": {
    "expect_blur": false,
    "expect_darkness": true,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "overexposed.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": true,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "shaky.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": true,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "frozen.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": true,
    "expect_duplicate_of": []
  },
  "duplicate.mp4": {
    "verdict": "REVIEW",
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": ["clean.mp4"]
  }
}
EOF

echo "Done. Wrote 7 synthetic videos and $OUT_DIR/expected.json."
