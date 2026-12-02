# Third-Party Notices

## External Subprocess Prerequisites (Not Bundled)

HandCheck invokes the system `ffmpeg` and `ffprobe` binaries as external subprocesses at runtime. They are **not** bundled or statically linked into HandCheck.

- **FFmpeg (`ffmpeg`, `ffprobe`)**: Licensed under LGPL v2.1+ or GPL v2+ depending on the build configuration installed on your system. See https://ffmpeg.org/legal.html.

## Rust Crate Dependencies

All Rust dependencies are pinned in `Cargo.toml` and `Cargo.lock`:

- `anyhow` (1.0.95) — MIT OR Apache-2.0
- `clap` (4.5.26) — MIT OR Apache-2.0
- `rayon` (1.10.0) — MIT OR Apache-2.0
- `serde` (1.0.217) — MIT OR Apache-2.0
- `serde_json` (1.0.135) — MIT OR Apache-2.0
- `toml` (0.8.23) — MIT OR Apache-2.0
