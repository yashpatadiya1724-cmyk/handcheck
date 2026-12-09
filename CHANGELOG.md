# Changelog

## 0.2.0

- New `handcheck gate` command: one `ACCEPT` / `REJECT` decision per video with reason codes
  (`DARK`, `OVEREXPOSED`, `FROZEN`, `CORRUPT_FRAMES`, `FORMAT_MISMATCH`, `DROPPED_FRAMES`,
  `STREAM_DESYNC`), written to `gate.json` and `gate_summary.json`. Exit code 0 = accept,
  2 = reject, 1 = error.
- `[gate]`, `[gate.timing]` and `[gate.sync]` sections in `config.toml`.
- Frame timing now records the first and last packet time and the gaps between frames.
- `examples/station_gate.sh` gates every new video that appears in a folder.
- Issue template for sharing a reject list.
- Gate limits are not validated on real station data.

## 0.1.4

- See the git history.
