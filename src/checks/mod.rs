pub mod color;
pub mod v2_stubs;

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::config::Config;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start_secs: f64,
    pub end_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    Pass,
    Review,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRanges {
    pub blur: Vec<TimeRange>,
    pub darkness: Vec<TimeRange>,
    pub overexposure: Vec<TimeRange>,
    pub shake: Vec<TimeRange>,
    pub idle: Vec<TimeRange>,
    /// Corrupted frames (green/flat colour) or an undecodable tail, from the colour pass.
    #[serde(default)]
    pub corruption: Vec<TimeRange>,
}

#[derive(Debug, Clone)]
pub struct ExplainFrame {
    pub time_secs: f64,
    pub mean_brightness: f64,
    pub normalized_laplacian_var: f64,
    pub overall_mad: f64,
    pub camera_mad: f64,
    pub blur: bool,
    pub darkness: bool,
    pub overexposure: bool,
    pub shake: bool,
    pub idle: bool,
}

impl ExplainFrame {
    pub fn flags_string(&self) -> String {
        let mut parts = Vec::new();
        if self.blur {
            parts.push("blur");
        }
        if self.darkness {
            parts.push("darkness");
        }
        if self.overexposure {
            parts.push("overexposure");
        }
        if self.shake {
            parts.push("shake");
        }
        if self.idle {
            parts.push("idle");
        }
        if parts.is_empty() {
            String::from("none")
        } else {
            parts.join("|")
        }
    }
}

/// Frame-timing summary from container timestamps. Informational: it does not change the verdict,
/// because variable cadence is common in phone footage and is not necessarily a defect.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimingInfo {
    pub frames: usize,
    /// (frames - 1) / (last pts - first pts)
    pub avg_fps: f64,
    pub median_interval_secs: f64,
    pub max_interval_secs: f64,
    /// Intervals more than 1.5x or less than 0.5x the median.
    pub irregular_intervals: usize,
    /// True when more than 2% of intervals are irregular: the nominal fps is not proof of even spacing.
    pub variable_cadence: bool,
    /// Presentation time of the first and last packet. Used to compare streams of one episode.
    #[serde(default)]
    pub first_pts_secs: f64,
    #[serde(default)]
    pub last_pts_secs: f64,
    /// Intervals longer than 1.5x the median, as the time between the two frames around the gap
    /// (first `MAX_STORED_GAPS` only). Used by `gate` to estimate dropped frames.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<TimeRange>,
}

/// Cap on the gaps kept per video, so variable-rate footage cannot bloat the reports.
const MAX_STORED_GAPS: usize = 500;

/// Summarise frame spacing from sorted presentation timestamps. `None` if fewer than 3 frames.
pub fn timing_from_pts(pts: &[f64]) -> Option<TimingInfo> {
    if pts.len() < 3 {
        return None;
    }
    let mut dts: Vec<f64> = pts.windows(2).map(|w| w[1] - w[0]).collect();
    let span = pts[pts.len() - 1] - pts[0];
    if span <= 0.0 {
        return None;
    }
    let max = dts.iter().cloned().fold(0.0_f64, f64::max);
    let mut sorted = dts.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted[sorted.len() / 2];
    if median <= 0.0 {
        return None;
    }
    let gaps: Vec<TimeRange> = pts
        .windows(2)
        .filter(|w| w[1] - w[0] > 1.5 * median)
        .take(MAX_STORED_GAPS)
        .map(|w| TimeRange {
            start_secs: w[0],
            end_secs: w[1],
        })
        .collect();
    dts.retain(|d| *d > 1.5 * median || *d < 0.5 * median);
    let irregular = dts.len();
    Some(TimingInfo {
        frames: pts.len(),
        avg_fps: (pts.len() - 1) as f64 / span,
        median_interval_secs: median,
        max_interval_secs: max,
        irregular_intervals: irregular,
        variable_cadence: irregular as f64 / (pts.len() - 1) as f64 > 0.02,
        first_pts_secs: pts[0],
        last_pts_secs: pts[pts.len() - 1],
        gaps,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoAnalysis {
    pub file: String,
    pub duration_secs: f64,
    pub usable_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<TimingInfo>,
    pub checks: CheckRanges,
    pub duplicate_of: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_mismatch: Option<String>,
    pub verdict: Verdict,
    pub reason: String,
    /// Review priority 0-100 (higher = look at it first). A triage ranking, not a pass/fail score.
    #[serde(default)]
    pub priority: u32,
    #[serde(skip)]
    pub frame_signatures: Vec<(u64, f64)>,
    #[serde(skip)]
    pub explain_frames: Vec<ExplainFrame>,
    /// Source file on disk (not serialized); used to extract evidence frames.
    #[serde(skip)]
    pub source_path: Option<std::path::PathBuf>,
}

/// Downsample a grayscale frame to `dst_w` width (preserving aspect ratio, even height) via box averaging.
pub fn downsample_gray(
    frame: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
) -> (Vec<u8>, usize, usize) {
    if src_w <= dst_w || dst_w == 0 || src_h < 2 {
        return (frame.to_vec(), src_w, src_h);
    }
    let raw_h = ((src_h as f64 * dst_w as f64) / src_w as f64).round() as usize;
    let dst_h = (raw_h & !1).max(2);
    let mut out = vec![0_u8; dst_w * dst_h];

    for dy in 0..dst_h {
        let y0 = dy * src_h / dst_h;
        let y1 = ((dy + 1) * src_h / dst_h).max(y0 + 1);
        for dx in 0..dst_w {
            let x0 = dx * src_w / dst_w;
            let x1 = ((dx + 1) * src_w / dst_w).max(x0 + 1);
            let mut sum = 0_u64;
            let mut cnt = 0_u64;
            for y in y0..y1 {
                let row = y * src_w;
                for x in x0..x1 {
                    sum += frame[row + x] as u64;
                    cnt += 1;
                }
            }
            out[dy * dst_w + dx] = (sum / cnt.max(1)) as u8;
        }
    }
    (out, dst_w, dst_h)
}

/// Crop uniform black borders (e.g., vertical pillarboxes or letterboxes) from a grayscale frame.
/// Only crops an edge when its pixels are uniformly dark (max <= 20) and the frame itself has
/// bright content (global max > 35), so genuinely dark scenes are not cropped away.
pub fn crop_black_borders(frame: &[u8], width: usize, height: usize) -> (Vec<u8>, usize, usize) {
    if width < 16 || height < 16 || frame.len() < width * height {
        return (frame.to_vec(), width, height);
    }

    let global_max = frame.iter().copied().max().unwrap_or(0);
    if global_max <= 35 {
        return (frame.to_vec(), width, height);
    }

    const BORDER_MAX_LUMA: u8 = 20;

    let mut top = 0;
    while top < height {
        let row = &frame[top * width..(top + 1) * width];
        if row.iter().copied().max().unwrap_or(0) > BORDER_MAX_LUMA {
            break;
        }
        top += 1;
    }

    let mut bottom = height;
    while bottom > top {
        let row = &frame[(bottom - 1) * width..bottom * width];
        if row.iter().copied().max().unwrap_or(0) > BORDER_MAX_LUMA {
            break;
        }
        bottom -= 1;
    }

    let mut left = 0;
    while left < width {
        let col_max = (top..bottom)
            .map(|y| frame[y * width + left])
            .max()
            .unwrap_or(0);
        if col_max > BORDER_MAX_LUMA {
            break;
        }
        left += 1;
    }

    let mut right = width;
    while right > left {
        let col_max = (top..bottom)
            .map(|y| frame[y * width + (right - 1)])
            .max()
            .unwrap_or(0);
        if col_max > BORDER_MAX_LUMA {
            break;
        }
        right -= 1;
    }

    let cw = right.saturating_sub(left);
    let ch = bottom.saturating_sub(top);
    if cw < width / 4 || ch < height / 4 || cw < 16 || ch < 16 {
        return (frame.to_vec(), width, height);
    }

    if top == 0 && bottom == height && left == 0 && right == width {
        return (frame.to_vec(), width, height);
    }

    let mut cropped = Vec::with_capacity(cw * ch);
    for y in top..bottom {
        let row_start = y * width + left;
        cropped.extend_from_slice(&frame[row_start..row_start + cw]);
    }
    (cropped, cw, ch)
}

/// Apply a 3x3 box blur to a grayscale frame.
pub fn box_blur_3x3(frame: &[u8], width: usize, height: usize) -> Vec<u8> {
    if width < 3 || height < 3 || frame.len() < width * height {
        return frame.to_vec();
    }
    let mut out = frame.to_vec();
    for y in 1..(height - 1) {
        let r0 = (y - 1) * width;
        let r1 = y * width;
        let r2 = (y + 1) * width;
        for x in 1..(width - 1) {
            let sum = frame[r0 + x - 1] as u32
                + frame[r0 + x] as u32
                + frame[r0 + x + 1] as u32
                + frame[r1 + x - 1] as u32
                + frame[r1 + x] as u32
                + frame[r1 + x + 1] as u32
                + frame[r2 + x - 1] as u32
                + frame[r2 + x] as u32
                + frame[r2 + x + 1] as u32;
            out[r1 + x] = (sum / 9) as u8;
        }
    }
    out
}

/// Strong-edge-only sharpness: evaluates normalized |Laplacian| / gradient_mag only at pixels
/// where local gradient |dx| + |dy| >= 40, ignoring smooth backgrounds completely.
pub fn strong_edge_sharpness(frame: &[u8], width: usize, height: usize) -> f64 {
    if width < 3 || height < 3 || frame.len() < width * height {
        return 0.0;
    }
    let mut sum_ratio = 0.0_f64;
    let mut edge_count = 0_usize;

    for y in 1..(height - 1) {
        let row = y * width;
        for x in 1..(width - 1) {
            let idx = row + x;
            let dx = (frame[idx + 1] as f64 - frame[idx - 1] as f64).abs();
            let dy = (frame[idx + width] as f64 - frame[idx - width] as f64).abs();
            let grad = dx + dy;
            if grad >= 40.0 {
                let lap = (frame[idx - 1] as f64
                    + frame[idx + 1] as f64
                    + frame[idx - width] as f64
                    + frame[idx + width] as f64
                    - 4.0 * frame[idx] as f64)
                    .abs();
                sum_ratio += lap / grad;
                edge_count += 1;
            }
        }
    }

    if edge_count < 16 {
        return 0.0;
    }
    (sum_ratio / edge_count as f64) * 100.0
}

/// Resolution-independent sharpness score: ratio of 90th-percentile tile Laplacian variance
/// before vs. after a 3x3 box re-blur, scaled by 10.0 so thresholds stay intuitive.
/// Sharp edges drop sharply upon re-blurring (high ratio), even on smooth backgrounds;
/// already-blurry frames change little upon re-blurring (low ratio).
pub fn reblur_sharpness_score(frame: &[u8], width: usize, height: usize) -> f64 {
    let orig = tiled_laplacian_percentile_at(frame, width, height, 90);
    if orig < 1.0 {
        return 0.0;
    }
    let blurred = box_blur_3x3(frame, width, height);
    let reblurred = tiled_laplacian_percentile_at(&blurred, width, height, 90);
    (orig / (reblurred + 0.5)) * 10.0
}

/// Compute `pct`-th percentile Laplacian variance across a 4x4 grid of tiles.
/// Prevents smooth backgrounds or shallow depth-of-field from flagging sharp subjects as blurry.
pub fn tiled_laplacian_percentile(frame: &[u8], width: usize, height: usize) -> f64 {
    tiled_laplacian_percentile_at(frame, width, height, 75)
}

fn tiled_laplacian_percentile_at(frame: &[u8], width: usize, height: usize, pct: usize) -> f64 {
    if width < 12 || height < 12 || frame.len() < width * height {
        return laplacian_variance(frame, width, height);
    }

    const GRID: usize = 4;
    let mut tile_vars = Vec::with_capacity(GRID * GRID);

    for ty in 0..GRID {
        let y0 = ty * height / GRID;
        let y1 = (ty + 1) * height / GRID;
        let th = y1 - y0;
        for tx in 0..GRID {
            let x0 = tx * width / GRID;
            let x1 = (tx + 1) * width / GRID;
            let tw = x1 - x0;
            if tw < 3 || th < 3 {
                continue;
            }
            let count = ((tw - 2) * (th - 2)) as f64;
            let mut sum = 0.0_f64;
            let mut sum_sq = 0.0_f64;
            for y in (y0 + 1)..(y1 - 1) {
                let row = y * width;
                for x in (x0 + 1)..(x1 - 1) {
                    let idx = row + x;
                    let center = frame[idx] as f64;
                    let lap = frame[idx - 1] as f64
                        + frame[idx + 1] as f64
                        + frame[idx - width] as f64
                        + frame[idx + width] as f64
                        - 4.0 * center;
                    sum += lap;
                    sum_sq += lap * lap;
                }
            }
            let mean = sum / count;
            tile_vars.push((sum_sq / count) - (mean * mean));
        }
    }

    if tile_vars.is_empty() {
        return laplacian_variance(frame, width, height);
    }

    tile_vars.sort_by(|a, b| a.total_cmp(b));
    let idx = (tile_vars.len() * pct) / 100;
    tile_vars[idx.min(tile_vars.len() - 1)]
}

/// Estimate global camera motion as the median MAD across a 4x4 grid of tiles.
/// Localized hand/object motion on a steady camera affects only a subset of tiles,
/// leaving the median tile MAD near zero, whereas camera shake moves all tiles together.
pub fn median_tile_mad(a: &[u8], b: &[u8], width: usize, height: usize) -> f64 {
    if width < 4 || height < 4 || a.len() != b.len() || a.len() < width * height {
        return mean_abs_diff(a, b);
    }

    const GRID: usize = 4;
    let mut tile_mads = Vec::with_capacity(GRID * GRID);

    for ty in 0..GRID {
        let y0 = ty * height / GRID;
        let y1 = (ty + 1) * height / GRID;
        for tx in 0..GRID {
            let x0 = tx * width / GRID;
            let x1 = (tx + 1) * width / GRID;
            let mut sum = 0_u64;
            let mut cnt = 0_u64;
            for y in y0..y1 {
                let row = y * width;
                for x in x0..x1 {
                    sum += a[row + x].abs_diff(b[row + x]) as u64;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                tile_mads.push(sum as f64 / cnt as f64);
            }
        }
    }

    if tile_mads.is_empty() {
        return 0.0;
    }

    tile_mads.sort_by(|x, y| x.total_cmp(y));
    tile_mads[tile_mads.len() / 2]
}

/// 3x3 4-neighbor discrete Laplacian variance over interior pixels.
pub fn laplacian_variance(frame: &[u8], width: usize, height: usize) -> f64 {
    if width < 3 || height < 3 || frame.len() < width * height {
        return 0.0;
    }

    let count = ((width - 2) * (height - 2)) as f64;
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;

    for y in 1..(height - 1) {
        let row = y * width;
        for x in 1..(width - 1) {
            let idx = row + x;
            let center = frame[idx] as f64;
            let lap = frame[idx - 1] as f64
                + frame[idx + 1] as f64
                + frame[idx - width] as f64
                + frame[idx + width] as f64
                - 4.0 * center;
            sum += lap;
            sum_sq += lap * lap;
        }
    }

    let mean = sum / count;
    (sum_sq / count) - (mean * mean)
}

/// Normalize frame brightness and contrast (mean -> 128, std_dev -> 48) into `out`
/// so blur and idle checks are invariant to global under/overexposure.
pub fn normalize_contrast(frame: &[u8], out: &mut Vec<u8>) {
    out.resize(frame.len(), 0);
    if frame.is_empty() {
        return;
    }

    let n = frame.len() as f64;
    let sum: u64 = frame.iter().map(|&p| p as u64).sum();
    let mean = sum as f64 / n;

    let var: f64 = frame
        .iter()
        .map(|&p| {
            let d = p as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_dev = var.sqrt();

    if std_dev < 1.0 {
        out.fill(128);
        return;
    }

    let scale = 48.0 / std_dev;
    for (dst, &src) in out.iter_mut().zip(frame.iter()) {
        let v = ((src as f64 - mean) * scale + 128.0).clamp(0.0, 255.0);
        *dst = v.round() as u8;
    }
}

/// Compute (mean_brightness, dark_clipped_ratio, bright_clipped_ratio) for a grayscale frame.
pub fn exposure_stats(frame: &[u8], dark_thresh: u8, bright_thresh: u8) -> (f64, f64, f64) {
    if frame.is_empty() {
        return (0.0, 0.0, 0.0);
    }

    let mut sum = 0_u64;
    let mut dark_count = 0_usize;
    let mut bright_count = 0_usize;

    for &px in frame {
        sum += px as u64;
        if px <= dark_thresh {
            dark_count += 1;
        }
        if px >= bright_thresh {
            bright_count += 1;
        }
    }

    let n = frame.len() as f64;
    (
        sum as f64 / n,
        dark_count as f64 / n,
        bright_count as f64 / n,
    )
}

/// Mean absolute difference (0..255) between two equal-sized grayscale frames.
pub fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let sum: u64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y) as u64)
        .sum();
    sum as f64 / a.len() as f64
}

/// Compute 64-bit perceptual difference hash (dHash) by downsampling to 9x8.
pub fn dhash(frame: &[u8], width: usize, height: usize) -> u64 {
    if width < 9 || height < 8 || frame.len() < width * height {
        return 0;
    }

    let mut grid = [[0.0_f64; 9]; 8];
    for (row, grid_row) in grid.iter_mut().enumerate() {
        let y0 = row * height / 8;
        let y1 = ((row + 1) * height / 8).max(y0 + 1);
        for (col, cell) in grid_row.iter_mut().enumerate() {
            let x0 = col * width / 9;
            let x1 = ((col + 1) * width / 9).max(x0 + 1);
            let mut sum = 0_u64;
            let mut cnt = 0_u64;
            for y in y0..y1 {
                let offset = y * width;
                for x in x0..x1 {
                    sum += frame[offset + x] as u64;
                    cnt += 1;
                }
            }
            *cell = sum as f64 / cnt as f64;
        }
    }

    let mut hash = 0_u64;
    for (row, grid_row) in grid.iter().enumerate() {
        for col in 0..8 {
            if grid_row[col] > grid_row[col + 1] {
                let bit = row * 8 + col;
                hash |= 1_u64 << bit;
            }
        }
    }
    hash
}

/// Merge contiguous `true` frame flags into time ranges meeting `min_duration_secs`.
pub fn merge_flagged_ranges(
    flags: &[bool],
    fps: f64,
    duration_secs: f64,
    min_duration_secs: f64,
) -> Vec<TimeRange> {
    let mut acc = RangeAccumulator::new(min_duration_secs);
    for (idx, &flag) in flags.iter().enumerate() {
        acc.push(idx, flag);
    }
    acc.finish(fps, duration_secs)
}

/// Streaming range merger that holds only completed ranges (no per-frame flag Vec).
#[derive(Debug, Clone)]
pub(crate) struct RangeAccumulator {
    min_duration_secs: f64,
    open_start: Option<usize>,
    last_idx: usize,
    raw_ranges: Vec<(usize, usize)>,
}

impl RangeAccumulator {
    pub(crate) fn new(min_duration_secs: f64) -> Self {
        Self {
            min_duration_secs,
            open_start: None,
            last_idx: 0,
            raw_ranges: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, idx: usize, flag: bool) {
        self.last_idx = idx;
        match (self.open_start, flag) {
            (None, true) => self.open_start = Some(idx),
            (Some(s), false) => {
                self.raw_ranges.push((s, idx - 1));
                self.open_start = None;
            }
            _ => {}
        }
    }

    pub(crate) fn finish(mut self, fps: f64, duration_secs: f64) -> Vec<TimeRange> {
        if let Some(s) = self.open_start.take() {
            self.raw_ranges.push((s, self.last_idx));
        }
        self.raw_ranges
            .into_iter()
            .filter_map(|(start_idx, end_idx)| {
                let start_secs = round2(start_idx as f64 / fps);
                let end_secs = round2(((end_idx + 1) as f64 / fps).min(duration_secs));
                if (end_secs - start_secs) + 1e-9 >= self.min_duration_secs {
                    Some(TimeRange {
                        start_secs,
                        end_secs,
                    })
                } else {
                    None
                }
            })
            .collect()
    }
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn moving_std_dev_of_window(window: &VecDeque<(usize, f64)>, idle_max_mad: f64) -> f64 {
    let moving: Vec<f64> = window
        .iter()
        .map(|&(_, m)| m)
        .filter(|&m| m >= idle_max_mad)
        .collect();
    if moving.len() < 3 {
        return 0.0;
    }
    let n = moving.len() as f64;
    let mean = moving.iter().sum::<f64>() / n;
    let var = moving.iter().map(|&m| (m - mean) * (m - mean)).sum::<f64>() / n;
    var.sqrt()
}

fn merge_all_bad_ranges(checks: &CheckRanges) -> Vec<TimeRange> {
    let mut all: Vec<TimeRange> = Vec::new();
    all.extend(checks.blur.iter().cloned());
    all.extend(checks.darkness.iter().cloned());
    all.extend(checks.overexposure.iter().cloned());
    all.extend(checks.shake.iter().cloned());
    all.extend(checks.idle.iter().cloned());
    all.extend(checks.corruption.iter().cloned());

    if all.is_empty() {
        return all;
    }

    all.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    let mut merged = vec![all[0].clone()];
    for r in all.into_iter().skip(1) {
        let last = merged.last_mut().expect("non-empty");
        if r.start_secs <= last.end_secs {
            if r.end_secs > last.end_secs {
                last.end_secs = r.end_secs;
            }
        } else {
            merged.push(r);
        }
    }
    merged
}

/// Streaming, O(1)-frame-memory video analyzer.
/// Keeps only two normalized frame buffers and a 5-frame rolling MAD window.
pub struct StreamingAnalyzer<'a> {
    cfg: &'a Config,
    frame_idx: usize,
    prev_norm: Vec<u8>,
    curr_norm: Vec<u8>,
    /// Rolling 1-second window of `(frame_idx, mad)` for sustained-variance shake detection.
    mad_window: VecDeque<(usize, f64)>,
    shake_window_len: usize,
    last_window_std: f64,
    blur_acc: RangeAccumulator,
    dark_acc: RangeAccumulator,
    over_acc: RangeAccumulator,
    shake_acc: RangeAccumulator,
    idle_acc: RangeAccumulator,
    frame_signatures: Vec<(u64, f64)>,
    explain: bool,
    experimental_blur: bool,
    experimental_shake: bool,
    explain_frames: Vec<ExplainFrame>,
    extra_corruption: Vec<TimeRange>,
}

impl<'a> StreamingAnalyzer<'a> {
    /// Attach corruption ranges found by the separate colour pass.
    pub fn set_corruption(&mut self, ranges: Vec<TimeRange>) {
        self.extra_corruption = ranges;
    }

    pub fn new(cfg: &'a Config) -> Self {
        Self::with_options(cfg, false, false, false)
    }

    pub fn with_explain(cfg: &'a Config, explain: bool) -> Self {
        Self::with_options(cfg, explain, false, false)
    }

    pub fn with_options(
        cfg: &'a Config,
        explain: bool,
        experimental_blur: bool,
        experimental_shake: bool,
    ) -> Self {
        let shake_window_len = (cfg.sampling.fps.round() as usize).max(3);
        Self {
            cfg,
            frame_idx: 0,
            prev_norm: Vec::new(),
            curr_norm: Vec::new(),
            mad_window: VecDeque::with_capacity(shake_window_len),
            shake_window_len,
            last_window_std: 0.0,
            blur_acc: RangeAccumulator::new(cfg.blur.min_duration_secs),
            dark_acc: RangeAccumulator::new(cfg.exposure.min_duration_secs),
            over_acc: RangeAccumulator::new(cfg.exposure.min_duration_secs),
            shake_acc: RangeAccumulator::new(cfg.shake.min_duration_secs),
            idle_acc: RangeAccumulator::new(cfg.idle.min_duration_secs),
            frame_signatures: Vec::new(),
            explain,
            experimental_blur,
            experimental_shake,
            explain_frames: Vec::new(),
            extra_corruption: Vec::new(),
        }
    }

    pub fn push_frame(&mut self, raw_frame: &[u8], width: usize, height: usize) {
        let idx = self.frame_idx;

        // 1. Experimental blur runs at full decoded resolution (up to blur_width) when enabled.
        let mut tile_lap_var = 0.0;
        let mut is_blur = false;
        if self.experimental_blur || self.explain {
            let (hi_cropped, hcw, hch) = crop_black_borders(raw_frame, width, height);
            let mut hi_cropped_norm = Vec::new();
            normalize_contrast(&hi_cropped, &mut hi_cropped_norm);
            tile_lap_var = reblur_sharpness_score(&hi_cropped_norm, hcw, hch);
            if self.experimental_blur {
                is_blur = tile_lap_var < self.cfg.blur.min_laplacian_var;
                self.blur_acc.push(idx, is_blur);
            }
        }

        // 2. Downsample to `cfg.sampling.width` (320 px) for exposure, idle, dHash, and optional shake.
        let (small_frame, sw, sh) =
            downsample_gray(raw_frame, width, height, self.cfg.sampling.width as usize);
        let (small_cropped, _, _) = crop_black_borders(&small_frame, sw, sh);

        let (mean_b, dark_r, bright_r) = exposure_stats(
            &small_cropped,
            self.cfg.exposure.dark_pixel_threshold,
            self.cfg.exposure.bright_pixel_threshold,
        );
        let is_dark = mean_b < self.cfg.exposure.min_mean_brightness
            || dark_r > self.cfg.exposure.max_dark_clipped_ratio;
        let is_over = mean_b > self.cfg.exposure.max_mean_brightness
            || bright_r > self.cfg.exposure.max_bright_clipped_ratio;
        self.dark_acc.push(idx, is_dark);
        self.over_acc.push(idx, is_over);

        normalize_contrast(&small_frame, &mut self.curr_norm);

        let raw_lap_var = laplacian_variance(&small_frame, sw, sh);
        self.frame_signatures
            .push((dhash(&small_frame, sw, sh), raw_lap_var));

        let mut cam_mad = 0.0;
        let mut overall_mad = 0.0;
        let mut is_idle = false;
        if idx > 0 {
            overall_mad = mean_abs_diff(&self.prev_norm, &self.curr_norm);
            is_idle = overall_mad < self.cfg.idle.max_mad;
            self.idle_acc.push(idx, is_idle);

            if self.experimental_shake {
                cam_mad = median_tile_mad(&self.prev_norm, &self.curr_norm, sw, sh);
                self.push_mad_for_shake(idx, cam_mad);
            }
        }

        if self.explain {
            self.explain_frames.push(ExplainFrame {
                time_secs: round2(idx as f64 / self.cfg.sampling.fps),
                mean_brightness: mean_b,
                normalized_laplacian_var: tile_lap_var,
                overall_mad,
                camera_mad: cam_mad,
                blur: is_blur,
                darkness: is_dark,
                overexposure: is_over,
                shake: false,
                idle: is_idle,
            });
        }

        std::mem::swap(&mut self.prev_norm, &mut self.curr_norm);
        self.frame_idx += 1;
    }

    fn push_mad_for_shake(&mut self, idx: usize, mad: f64) {
        self.mad_window.push_back((idx, mad));
        if self.mad_window.len() == self.shake_window_len {
            let std = moving_std_dev_of_window(&self.mad_window, self.cfg.idle.max_mad);
            self.last_window_std = std;
            let (target_idx, target_mad) = self.mad_window.pop_front().expect("non-empty");
            let is_shake = target_mad >= self.cfg.shake.min_mad
                && (std >= self.cfg.shake.min_mad_std
                    || target_mad >= self.cfg.shake.max_steady_mad);
            self.shake_acc.push(target_idx, is_shake);
            if self.explain {
                if let Some(row) = self.explain_frames.get_mut(target_idx) {
                    row.shake = is_shake;
                }
            }
        }
    }

    pub fn finish(mut self, file_label: String, fps: f64, duration_secs: f64) -> VideoAnalysis {
        // Flush remaining rolling MAD window entries cleanly.
        while !self.mad_window.is_empty() {
            let std = if self.mad_window.len() >= 3 {
                let s = moving_std_dev_of_window(&self.mad_window, self.cfg.idle.max_mad);
                self.last_window_std = s;
                s
            } else {
                self.last_window_std
            };
            let (target_idx, target_mad) = self.mad_window.pop_front().expect("non-empty");
            let is_shake = target_mad >= self.cfg.shake.min_mad
                && (std >= self.cfg.shake.min_mad_std
                    || target_mad >= self.cfg.shake.max_steady_mad);
            self.shake_acc.push(target_idx, is_shake);
            if self.explain {
                if let Some(row) = self.explain_frames.get_mut(target_idx) {
                    row.shake = is_shake;
                }
            }
        }

        let checks = CheckRanges {
            blur: self.blur_acc.finish(fps, duration_secs),
            darkness: self.dark_acc.finish(fps, duration_secs),
            overexposure: self.over_acc.finish(fps, duration_secs),
            shake: self.shake_acc.finish(fps, duration_secs),
            idle: self.idle_acc.finish(fps, duration_secs),
            corruption: self.extra_corruption,
        };

        let bad_merged = merge_all_bad_ranges(&checks);
        let bad_secs: f64 = bad_merged.iter().map(|r| r.end_secs - r.start_secs).sum();
        let duration_secs = round2(duration_secs);
        let usable_seconds = round2((duration_secs - bad_secs).max(0.0));
        let (verdict, reason) =
            compute_verdict(duration_secs, usable_seconds, &checks, &[], self.cfg);

        VideoAnalysis {
            file: file_label,
            duration_secs,
            usable_seconds,
            source_width: None,
            source_height: None,
            source_fps: None,
            timing: None,
            checks,
            duplicate_of: Vec::new(),
            stream_mismatch: None,
            verdict,
            reason,
            priority: 0,
            frame_signatures: self.frame_signatures,
            explain_frames: self.explain_frames,
            source_path: None,
        }
    }
}

/// Infer a LeRobot camera key from a relative path (e.g. `videos/chunk-000/observation.images.top/episode_000000.mp4`),
/// falling back to `"default"` for flat folders.
fn stream_group_key(file: &str) -> String {
    for part in file.split(['/', '\\']) {
        if part.starts_with("observation.") {
            return part.to_string();
        }
    }
    String::from("default")
}

/// Check per-camera / batch resolution and FPS consistency across videos (used for LeRobot datasets).
/// Any video whose `(width, height)` or `fps` diverges from the modal stream in its group is marked `Review`.
pub fn check_stream_consistency(analyses: &mut [VideoAnalysis]) {
    use std::collections::HashMap;

    if analyses.len() < 2 {
        return;
    }

    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, a) in analyses.iter().enumerate() {
        groups
            .entry(stream_group_key(&a.file))
            .or_default()
            .push(idx);
    }

    for indices in groups.values() {
        if indices.len() < 2 {
            continue;
        }

        let mut res_counts: HashMap<(u32, u32), usize> = HashMap::new();
        let mut fps_counts: HashMap<u64, usize> = HashMap::new();

        for &idx in indices {
            let a = &analyses[idx];
            if let (Some(w), Some(h)) = (a.source_width, a.source_height) {
                *res_counts.entry((w, h)).or_insert(0) += 1;
            }
            if let Some(fps) = a.source_fps {
                let bucket = (fps * 10.0).round() as u64;
                *fps_counts.entry(bucket).or_insert(0) += 1;
            }
        }

        // Modal value wins; ties go to the earliest file (analyses are sorted by path),
        // so the result never depends on HashMap iteration order.
        let expected_res = indices
            .iter()
            .filter_map(
                |&i| match (analyses[i].source_width, analyses[i].source_height) {
                    (Some(w), Some(h)) => Some((w, h)),
                    _ => None,
                },
            )
            .fold(Vec::<((u32, u32), usize)>::new(), |mut acc, r| {
                if !acc.iter().any(|(k, _)| *k == r) {
                    acc.push((r, res_counts[&r]));
                }
                acc
            })
            .into_iter()
            .fold(None::<((u32, u32), usize)>, |best, cur| match best {
                Some(b) if b.1 >= cur.1 => Some(b),
                _ => Some(cur),
            })
            .map(|(r, _)| r);
        let expected_fps_bucket = indices
            .iter()
            .filter_map(|&i| analyses[i].source_fps.map(|f| (f * 10.0).round() as u64))
            .fold(Vec::<(u64, usize)>::new(), |mut acc, b| {
                if !acc.iter().any(|(k, _)| *k == b) {
                    acc.push((b, fps_counts[&b]));
                }
                acc
            })
            .into_iter()
            .fold(None::<(u64, usize)>, |best, cur| match best {
                Some(b) if b.1 >= cur.1 => Some(b),
                _ => Some(cur),
            })
            .map(|(b, _)| b);

        for &idx in indices {
            let a = &mut analyses[idx];
            let mut diffs = Vec::new();
            if let (Some((ew, eh)), Some(w), Some(h)) =
                (expected_res, a.source_width, a.source_height)
            {
                if (w, h) != (ew, eh) {
                    diffs.push(format!("resolution {w}x{h} != expected {ew}x{eh}"));
                }
            }
            if let (Some(eb), Some(fps)) = (expected_fps_bucket, a.source_fps) {
                let expected_fps = eb as f64 / 10.0;
                if (fps - expected_fps).abs() > 0.5 {
                    diffs.push(format!("fps {fps:.2} != expected {expected_fps:.1}"));
                }
            }

            if !diffs.is_empty() {
                let msg = diffs.join(", ");
                a.stream_mismatch = Some(msg.clone());
                if a.verdict == Verdict::Pass {
                    a.verdict = Verdict::Review;
                    a.reason = format!("Stream mismatch ({msg}).");
                } else {
                    a.reason = format!("{} Stream mismatch ({msg}).", a.reason);
                }
            }
        }
    }
}

/// Compare dHash + sharpness signatures across all analyzed videos.
/// Assumes `analyses` is sorted by path; treats the earliest file as original and flags only later copies.
pub fn detect_duplicates(analyses: &mut [VideoAnalysis], cfg: &Config) {
    analyses.sort_by(|a, b| a.file.cmp(&b.file));
    let count = analyses.len();
    if count < 2 {
        return;
    }

    let mut dup_targets: Vec<Vec<String>> = vec![Vec::new(); count];
    for i in 0..count {
        for j in (i + 1)..count {
            if are_near_duplicates(
                &analyses[i].frame_signatures,
                &analyses[j].frame_signatures,
                cfg.duplicate.max_hamming_distance,
                cfg.duplicate.min_sharpness_ratio,
            ) {
                dup_targets[j].push(analyses[i].file.clone());
            }
        }
    }

    for (idx, targets) in dup_targets.into_iter().enumerate() {
        if !targets.is_empty() {
            let a = &mut analyses[idx];
            a.duplicate_of = targets;
            let (verdict, reason) = compute_verdict(
                a.duration_secs,
                a.usable_seconds,
                &a.checks,
                &a.duplicate_of,
                cfg,
            );
            a.verdict = verdict;
            a.reason = reason;
        }
    }
}

fn are_near_duplicates(
    sigs_a: &[(u64, f64)],
    sigs_b: &[(u64, f64)],
    max_hamming: f64,
    min_sharpness_ratio: f64,
) -> bool {
    if sigs_a.is_empty() || sigs_b.is_empty() {
        return false;
    }
    let min_len = sigs_a.len().min(sigs_b.len()) as f64;
    let max_len = sigs_a.len().max(sigs_b.len()) as f64;
    if min_len / max_len < 0.85 {
        return false;
    }

    let samples = 16.min(sigs_a.len()).min(sigs_b.len());
    let mut total_dist = 0_u32;
    let mut sum_lap_a = 0.0_f64;
    let mut sum_lap_b = 0.0_f64;

    for k in 0..samples {
        let idx_a = k * sigs_a.len() / samples;
        let idx_b = k * sigs_b.len() / samples;
        total_dist += (sigs_a[idx_a].0 ^ sigs_b[idx_b].0).count_ones();
        sum_lap_a += sigs_a[idx_a].1;
        sum_lap_b += sigs_b[idx_b].1;
    }

    let mean_dist = total_dist as f64 / samples as f64;
    if mean_dist > max_hamming {
        return false;
    }

    let max_lap = sum_lap_a.max(sum_lap_b);
    if max_lap > 0.0 {
        let ratio = sum_lap_a.min(sum_lap_b) / max_lap;
        if ratio < min_sharpness_ratio {
            return false;
        }
    }

    true
}

/// Triage priority 0-100 for ordering a review queue: worse verdict first, then more unusable footage,
/// then more distinct kinds of problems. Meant for ranking, not for deciding pass/fail.
pub fn triage_priority(a: &VideoAnalysis) -> u32 {
    let base = match a.verdict {
        Verdict::Fail => 60.0,
        Verdict::Review => 30.0,
        Verdict::Pass => 0.0,
    };
    if a.verdict == Verdict::Pass {
        return 0;
    }
    let unusable = if a.duration_secs > 0.0 {
        (1.0 - a.usable_seconds / a.duration_secs).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let c = &a.checks;
    let kinds = [
        !c.blur.is_empty(),
        !c.darkness.is_empty(),
        !c.overexposure.is_empty(),
        !c.shake.is_empty(),
        !c.idle.is_empty(),
        !c.corruption.is_empty(),
        !a.duplicate_of.is_empty(),
        a.stream_mismatch.is_some(),
    ]
    .iter()
    .filter(|&&k| k)
    .count() as f64;
    (base + 30.0 * unusable + (2.0 * kinds).min(10.0))
        .round()
        .min(100.0) as u32
}

fn compute_verdict(
    duration_secs: f64,
    usable_seconds: f64,
    checks: &CheckRanges,
    duplicate_of: &[String],
    cfg: &Config,
) -> (Verdict, String) {
    let ratio = if duration_secs > 0.0 {
        usable_seconds / duration_secs
    } else {
        0.0
    };

    let mut issues = Vec::new();
    if !checks.blur.is_empty() {
        issues.push(format!("blur ({} range(s))", checks.blur.len()));
    }
    if !checks.darkness.is_empty() {
        issues.push(format!("darkness ({} range(s))", checks.darkness.len()));
    }
    if !checks.overexposure.is_empty() {
        issues.push(format!(
            "overexposure ({} range(s))",
            checks.overexposure.len()
        ));
    }
    if !checks.shake.is_empty() {
        issues.push(format!("camera shake ({} range(s))", checks.shake.len()));
    }
    if !checks.idle.is_empty() {
        issues.push(format!("idle/frozen ({} range(s))", checks.idle.len()));
    }
    if !checks.corruption.is_empty() {
        issues.push(format!(
            "corrupted/undecodable frames ({} range(s))",
            checks.corruption.len()
        ));
    }
    if !duplicate_of.is_empty() {
        issues.push(format!("near-duplicate of {}", duplicate_of.join(", ")));
    }

    let blur_only = !checks.blur.is_empty()
        && checks.darkness.is_empty()
        && checks.overexposure.is_empty()
        && checks.shake.is_empty()
        && checks.idle.is_empty()
        && checks.corruption.is_empty()
        && duplicate_of.is_empty();

    let verdict = if blur_only {
        let blur_secs: f64 = checks
            .blur
            .iter()
            .map(|r| (r.end_secs - r.start_secs).max(0.0))
            .sum();
        let blur_ratio = if duration_secs > 0.0 {
            blur_secs / duration_secs
        } else {
            0.0
        };
        if blur_ratio > 0.80 {
            Verdict::Fail
        } else {
            Verdict::Review
        }
    } else if ratio < cfg.verdict.review_min_usable_ratio {
        Verdict::Fail
    } else if ratio < cfg.verdict.pass_min_usable_ratio || !issues.is_empty() {
        Verdict::Review
    } else {
        Verdict::Pass
    };

    let reason = if issues.is_empty() {
        format!(
            "All checks passed ({:.1}s / {:.1}s usable).",
            usable_seconds, duration_secs
        )
    } else {
        format!(
            "{:.1}s / {:.1}s usable; flagged: {}.",
            usable_seconds,
            duration_secs,
            issues.join(", ")
        )
    };

    (verdict, reason)
}

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn even_spacing_is_not_variable() {
        let pts: Vec<f64> = (0..30).map(|i| i as f64 / 30.0).collect();
        let t = timing_from_pts(&pts).unwrap();
        assert!(!t.variable_cadence);
        assert!((t.avg_fps - 30.0).abs() < 0.5);
    }

    #[test]
    fn dropped_frames_are_variable_with_lower_average() {
        // 30 fps clock, every fifth frame dropped (offset 2): 24 frames over ~1 s.
        let pts: Vec<f64> = (0..30)
            .filter(|n| n % 5 != 2)
            .map(|n| n as f64 / 30.0)
            .collect();
        let t = timing_from_pts(&pts).unwrap();
        assert!(t.variable_cadence);
        assert!(t.irregular_intervals >= 5);
        assert!(t.avg_fps < 28.0);
        assert!(t.max_interval_secs > 1.9 / 30.0);
    }

    #[test]
    fn too_few_frames_gives_none() {
        assert!(timing_from_pts(&[0.0, 0.1]).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_laplacian_variance_hand_calculated() {
        let single = vec![0, 0, 0, 0, 10, 0, 0, 0, 0];
        assert!((laplacian_variance(&single, 3, 3) - 0.0).abs() < 1e-9);

        let two_interior = vec![0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0];
        let var = laplacian_variance(&two_interior, 4, 3);
        assert!((var - 625.0).abs() < 1e-9, "got {var}");
    }

    #[test]
    fn unit_dhash_hand_calculated() {
        let mut descending = vec![0_u8; 9 * 8];
        for r in 0..8 {
            for c in 0..9 {
                descending[r * 9 + c] = 200 - (c as u8) * 20;
            }
        }
        assert_eq!(dhash(&descending, 9, 8), u64::MAX);

        let flat = vec![42_u8; 9 * 8];
        assert_eq!(dhash(&flat, 9, 8), 0);
    }

    #[test]
    fn unit_merge_flagged_ranges_hand_calculated() {
        let flags = vec![false, true, true, false, true, true, true, false];
        let ranges = merge_flagged_ranges(&flags, 5.0, 1.6, 0.4);
        assert_eq!(
            ranges,
            vec![
                TimeRange {
                    start_secs: 0.2,
                    end_secs: 0.6
                },
                TimeRange {
                    start_secs: 0.8,
                    end_secs: 1.4
                }
            ]
        );

        let filtered = merge_flagged_ranges(&flags, 5.0, 1.6, 0.5);
        assert_eq!(
            filtered,
            vec![TimeRange {
                start_secs: 0.8,
                end_secs: 1.4
            }]
        );
    }

    #[test]
    fn unit_stream_consistency_lerobot_camera_groups() {
        let make = |file: &str, w: u32, h: u32, fps: f64| VideoAnalysis {
            file: file.to_string(),
            duration_secs: 5.0,
            usable_seconds: 5.0,
            source_width: Some(w),
            source_height: Some(h),
            source_fps: Some(fps),
            timing: None,
            checks: CheckRanges {
                blur: vec![],
                darkness: vec![],
                overexposure: vec![],
                shake: vec![],
                idle: vec![],
                corruption: vec![],
            },
            duplicate_of: vec![],
            stream_mismatch: None,
            verdict: Verdict::Pass,
            reason: String::from("All checks passed."),
            priority: 0,
            frame_signatures: vec![],
            explain_frames: vec![],
            source_path: None,
        };

        let mut analyses = vec![
            make(
                "videos/chunk-000/observation.images.top/ep0.mp4",
                640,
                480,
                30.0,
            ),
            make(
                "videos/chunk-000/observation.images.top/ep1.mp4",
                640,
                480,
                30.0,
            ),
            make(
                "videos/chunk-000/observation.images.top/ep2.mp4",
                320,
                240,
                15.0,
            ),
            make(
                "videos/chunk-000/observation.images.wrist/ep0.mp4",
                1280,
                720,
                30.0,
            ),
            make(
                "videos/chunk-000/observation.images.wrist/ep1.mp4",
                1280,
                720,
                30.0,
            ),
        ];

        check_stream_consistency(&mut analyses);

        assert_eq!(analyses[0].verdict, Verdict::Pass);
        assert_eq!(analyses[1].verdict, Verdict::Pass);
        assert_eq!(analyses[2].verdict, Verdict::Review);
        assert!(analyses[2].stream_mismatch.is_some());
        // Different camera group (`wrist`) has its own modal resolution and should pass.
        assert_eq!(analyses[3].verdict, Verdict::Pass);
        assert_eq!(analyses[4].verdict, Verdict::Pass);
    }

    fn lerobot_fixture(file: &str, w: u32, h: u32, fps: f64) -> VideoAnalysis {
        VideoAnalysis {
            file: file.to_string(),
            duration_secs: 5.0,
            usable_seconds: 5.0,
            source_width: Some(w),
            source_height: Some(h),
            source_fps: Some(fps),
            timing: None,
            checks: CheckRanges {
                blur: vec![],
                darkness: vec![],
                overexposure: vec![],
                shake: vec![],
                idle: vec![],
                corruption: vec![],
            },
            duplicate_of: vec![],
            stream_mismatch: None,
            verdict: Verdict::Pass,
            reason: String::from("All checks passed."),
            priority: 0,
            frame_signatures: vec![],
            explain_frames: vec![],
            source_path: None,
        }
    }

    #[test]
    fn unit_stream_consistency_tie_is_deterministic() {
        // Two episodes disagree: the earliest file is the reference, the later one is flagged. Every time.
        for _ in 0..50 {
            let mut a = vec![
                lerobot_fixture("a.mp4", 640, 480, 30.0),
                lerobot_fixture("b.mp4", 320, 240, 15.0),
            ];
            check_stream_consistency(&mut a);
            assert_eq!(a[0].verdict, Verdict::Pass);
            assert_eq!(a[1].verdict, Verdict::Review);
        }
    }

    #[test]
    fn unit_stream_group_key_handles_windows_paths() {
        assert_eq!(
            stream_group_key("videos\\chunk-000\\observation.images.top\\ep0.mp4"),
            "observation.images.top"
        );
        assert_eq!(stream_group_key("clip.mp4"), "default");
    }

    #[test]
    fn unit_triage_priority_orders_worse_clips_first() {
        let mut pass = lerobot_fixture("a.mp4", 640, 480, 30.0);
        let mut review = lerobot_fixture("b.mp4", 640, 480, 30.0);
        review.verdict = Verdict::Review;
        review.usable_seconds = 4.0;
        let mut fail = lerobot_fixture("c.mp4", 640, 480, 30.0);
        fail.verdict = Verdict::Fail;
        fail.usable_seconds = 0.0;
        fail.checks.darkness = vec![TimeRange {
            start_secs: 0.0,
            end_secs: 5.0,
        }];
        pass.priority = triage_priority(&pass);
        review.priority = triage_priority(&review);
        fail.priority = triage_priority(&fail);
        assert_eq!(pass.priority, 0);
        assert!(review.priority > pass.priority);
        assert!(fail.priority > review.priority);
        assert!(fail.priority <= 100);
    }
}
