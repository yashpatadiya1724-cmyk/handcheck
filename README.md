# HandCheck (v0.1)

Offline quality checker written in Rust for first-person (egocentric) robot-training videos.

License: MIT

## Prerequisites

- **Rust 2021** (stable toolchain)
- **`ffmpeg` and `ffprobe`** installed and available on `PATH` (invoked as external subprocesses to stream grayscale frames into memory; not bundled — see [THIRD_PARTY.md](THIRD_PARTY.md)).

No network calls, no telemetry, no frames written to disk.

## Install & Usage

Download a pre-built binary from [GitHub Releases](https://github.com/yashpatadiya1724-cmyk/handcheck/releases), or install from source:

```bash
cargo install --git https://github.com/yashpatadiya1724-cmyk/handcheck
```

Or build locally:

```bash
cargo build --release
./target/release/handcheck check <video_or_folder> --out report/ --config config.toml
```

### Default Checks (v0.1)
1. **Darkness / Overexposure:** Mean brightness and clipped pixel ratios.
2. **Black-border handling:** Detects and crops uniform dark pillarboxes/letterboxes before exposure checks.
3. **Idle / Frozen Time:** Contiguous low-motion stretches (`mean_abs_diff < idle.max_mad`).
4. **Duplicate Videos:** 64-bit perceptual dHash + sharpness-ratio comparison across a folder (treats earliest sorted path as original; flags later copies as `REVIEW`).
5. **LeRobot / Multi-Episode Stream Consistency (`--lerobot`):** Checks per-camera `(width, height)` and `fps` consistency across episodes (auto-enabled when `meta/info.json` is present in the input folder).

### Experimental Checks (OFF by default)
- `--experimental-blur`: Resolution-independent re-blur sharpness check (off by default; **12.5% recall / 50.0% precision** on the 32-clip truth set at `min_laplacian_var = 17.0`).
- `--experimental-shake`: Rolling 1-second median-tile MAD shake check (off by default; **16.7% precision / 100.0% recall** on an earlier 16-clip typing truth-set run).

### Other Options
- `--strict`: Exit with code `2` if any video receives a `REVIEW` or `FAIL` verdict (useful for CI and dataset upload gates).
- `--lerobot`: Enforce per-camera resolution and FPS consistency across a batch of episodes.
- `--explain`: Write per-frame `explain.csv` (`time,mean_brightness,normalized_laplacian_var,mad,flags`), off by default.
- `handcheck eval <folder> --labels labels.json --config config.toml`: Evaluate against ground-truth labels (skips duplicate check; prints per-check precision, recall, time-flagged %, and clip lists).

### Outputs
- `report/<video>/report.json` per video (`report/report.json` as well for single-video runs)
- `report/report.html` for the batch (sortable table + per-video issue timeline)

By default, exit code is `0` even if videos receive `REVIEW` or `FAIL` verdicts (pass `--strict` to exit with `2` instead); exit code `1` is reserved for runtime errors (missing `ffmpeg`/`ffprobe`, unreadable files, invalid config).

## Testing

```bash
bash scripts/make_test_videos.sh
cargo test
```

If `tests/fixtures` is missing on a clean clone, `cargo test` generates the synthetic fixtures automatically when `ffmpeg` is on `PATH` (or skips with a message if `ffmpeg` is absent).

## Tested on real-base footage

Tested on synthetic degradations of 4 real free-license clips, plus 9 free-license clips from Wikimedia Commons (with each base clip's own flags included in expected labels on the 32-clip truth set):

- **Darkness and overexposure:** Caught all planted cases in the synthetic tests (`TP=8, FP=0, FN=0` for darkness; `TP=4, FP=0, FN=0` for overexposure — planted with `ffmpeg` `eq` filters, which is an easy test).
- **Idle:** About **71% precision** (`71.4%` precision, `90.9%` recall; `TP=10, FP=4, FN=1`) on the 32-clip truth set; slow or low-contrast work can be flagged as idle.
- **Duplicate:** Tested only on simple copies in synthetic fixtures; not evaluated in the latest `eval` run.
- **Experimental blur (`--experimental-blur`, off by default):** **12.5% recall, 50.0% precision** (`TP=1, FP=1, FN=7`) on the 32-clip truth set.
- **Experimental shake (`--experimental-shake`, off by default):** **16.7% precision, 100.0% recall** (`TP=2, FP=10, FN=0`) on an earlier 16-clip typing truth-set run.

## Known Limits

- **Not validated on real egocentric worker footage.**
- No hand or face detection yet (stubbed for v2 in `src/checks/v2_stubs.rs`).
- Blur and camera-shake checks are experimental and off by default due to poor precision/recall on real-base clips.

## Looking for sample footage

Looking for sample footage: if you collect egocentric video, you can run HandCheck offline on your own files; nothing leaves your machine.
