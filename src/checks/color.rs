//! Low-resolution colour pass: catches sensor/decoder corruption that a grayscale pass cannot see.
//!
//! Detects (at 2 fps, 64 px wide, so it is cheap):
//! - uniform green frames (typical decoder/sensor failure, often at the tail of a clip),
//! - other uniform single-colour frames that are neither black nor white (those are covered by the exposure checks),
//! - a clip whose video stream stops decoding well before the container duration (truncated or damaged tail).
//!
//! Not covered: block pixelation, partial colour corruption, smudged lenses.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{anyhow, Context, Result};

use super::{RangeAccumulator, TimeRange};
use crate::ffmpeg::probe_video_info;

const FPS: f64 = 2.0;
const WIDTH: u32 = 64;
const MIN_DURATION_SECS: f64 = 1.0;
/// A uniform frame has almost no spatial variation.
const UNIFORM_MAX_LUMA_STD: f64 = 2.5;
/// Green-cast frames can carry slightly more noise than a flat colour.
const GREEN_MAX_LUMA_STD: f64 = 10.0;
const GREEN_MIN_MEAN: f64 = 40.0;
const GREEN_RATIO: f64 = 1.6;
/// Ignore container/stream duration gaps below this many seconds (or 5 % of the clip).
const TRUNCATION_MIN_GAP_SECS: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStats {
    pub mean_r: f64,
    pub mean_g: f64,
    pub mean_b: f64,
    pub luma_mean: f64,
    pub luma_std: f64,
}

/// Per-frame colour statistics for a packed RGB24 buffer.
pub fn color_stats(rgb: &[u8]) -> ColorStats {
    let n = (rgb.len() / 3).max(1) as f64;
    let (mut sr, mut sg, mut sb) = (0.0, 0.0, 0.0);
    let (mut sl, mut sl2) = (0.0, 0.0);
    for px in rgb.chunks_exact(3) {
        let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
        sr += r;
        sg += g;
        sb += b;
        let l = 0.299 * r + 0.587 * g + 0.114 * b;
        sl += l;
        sl2 += l * l;
    }
    let luma_mean = sl / n;
    let var = (sl2 / n - luma_mean * luma_mean).max(0.0);
    ColorStats {
        mean_r: sr / n,
        mean_g: sg / n,
        mean_b: sb / n,
        luma_mean,
        luma_std: var.sqrt(),
    }
}

/// True when the frame looks like a decoder/sensor failure.
pub fn is_corrupt_frame(s: &ColorStats) -> bool {
    let green = s.luma_std < GREEN_MAX_LUMA_STD
        && s.mean_g > GREEN_MIN_MEAN
        && s.mean_g > GREEN_RATIO * s.mean_r.max(s.mean_b);
    let flat = s.luma_std < UNIFORM_MAX_LUMA_STD && (15.0..=240.0).contains(&s.luma_mean);
    green || flat
}

/// Run the colour pass and return corrupted time ranges (including a truncated tail, if any).
pub fn corruption_ranges(path: &Path) -> Result<Vec<TimeRange>> {
    let info = probe_video_info(path)?;
    let (src_w, src_h) = (info.width, info.height);
    anyhow::ensure!(src_w > 0 && src_h > 0, "Invalid video dimensions");
    let w = WIDTH.min(src_w).max(2) & !1;
    let h = (((src_h as f64 * w as f64 / src_w as f64).round() as u32) & !1).max(2);
    let frame_bytes = (w as usize) * (h as usize) * 3;

    let vf = format!("fps={FPS},scale={w}:{h}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Failed to spawn ffmpeg for {}", path.display()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Failed to capture ffmpeg stdout"))?;

    let mut acc = RangeAccumulator::new(MIN_DURATION_SECS);
    let mut buf = vec![0u8; frame_bytes];
    let mut frames = 0_usize;
    loop {
        let mut got = 0;
        while got < frame_bytes {
            let n = stdout.read(&mut buf[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if got < frame_bytes {
            break;
        }
        acc.push(frames, is_corrupt_frame(&color_stats(&buf)));
        frames += 1;
    }
    // A damaged file can make ffmpeg exit non-zero after the frames we already read; that is the signal we want.
    let _ = child.wait();

    let decoded_secs = frames as f64 / FPS;
    let duration = info.duration_secs.unwrap_or(decoded_secs);
    let mut ranges = if frames > 0 {
        acc.finish(FPS, decoded_secs.min(duration.max(0.01)))
    } else {
        Vec::new()
    };
    let gap = duration - decoded_secs;
    if gap > TRUNCATION_MIN_GAP_SECS.max(0.05 * duration) {
        ranges.push(TimeRange {
            start_secs: (decoded_secs * 100.0).round() / 100.0,
            end_secs: (duration * 100.0).round() / 100.0,
        });
    }
    Ok(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(r: u8, g: u8, b: u8) -> Vec<u8> {
        std::iter::repeat([r, g, b])
            .take(64 * 36)
            .flatten()
            .collect()
    }

    #[test]
    fn uniform_green_is_corrupt() {
        assert!(is_corrupt_frame(&color_stats(&flat(0, 135, 0))));
    }

    #[test]
    fn flat_grey_is_corrupt_but_black_and_white_are_left_to_exposure_checks() {
        assert!(is_corrupt_frame(&color_stats(&flat(120, 120, 120))));
        assert!(!is_corrupt_frame(&color_stats(&flat(0, 0, 0))));
        assert!(!is_corrupt_frame(&color_stats(&flat(255, 255, 255))));
    }

    #[test]
    fn textured_green_scene_is_not_corrupt() {
        // Grass-like frame: green dominant but with strong spatial variation.
        let mut v = Vec::new();
        for i in 0..(64 * 36) {
            let g = if i % 2 == 0 { 220 } else { 60 };
            v.extend_from_slice(&[30, g, 30]);
        }
        assert!(!is_corrupt_frame(&color_stats(&v)));
    }

    #[test]
    fn ordinary_textured_frame_is_not_corrupt() {
        let mut v = Vec::new();
        for i in 0..(64 * 36) {
            let x = (i * 37 % 256) as u8;
            v.extend_from_slice(&[x, x.wrapping_add(40), x.wrapping_add(90)]);
        }
        assert!(!is_corrupt_frame(&color_stats(&v)));
    }
}
