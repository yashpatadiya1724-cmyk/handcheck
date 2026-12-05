//! Evidence frames: small JPEG thumbnails of flagged time ranges, so a reviewer can see *why* a clip was flagged.
//!
//! Opt-in (`--evidence`): this writes frames of the footage to the report folder.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::checks::{TimeRange, VideoAnalysis};

/// Thumbnail width in pixels.
pub const THUMB_WIDTH: u32 = 320;
const MAX_PER_CHECK: usize = 3;
const MAX_PER_VIDEO: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceFrame {
    pub check: &'static str,
    pub time_secs: f64,
    /// File name inside the evidence folder.
    pub file: String,
}

/// Pick up to `MAX_PER_CHECK` timestamps from the ranges: the middle of each range, plus the end of long ones.
pub fn pick_times(ranges: &[TimeRange]) -> Vec<f64> {
    let mut times = Vec::new();
    for r in ranges {
        let len = (r.end_secs - r.start_secs).max(0.0);
        let mid = r.start_secs + len / 2.0;
        times.push(mid);
        if len > 4.0 {
            times.push((r.end_secs - 0.2).max(r.start_secs));
        }
    }
    times.truncate(MAX_PER_CHECK);
    times
}

/// Timestamps to extract for an analysis, in report order, capped per video.
pub fn plan(analysis: &VideoAnalysis) -> Vec<(&'static str, f64)> {
    let layers: [(&'static str, &[TimeRange]); 6] = [
        ("corruption", &analysis.checks.corruption),
        ("darkness", &analysis.checks.darkness),
        ("overexposure", &analysis.checks.overexposure),
        ("idle", &analysis.checks.idle),
        ("shake", &analysis.checks.shake),
        ("blur", &analysis.checks.blur),
    ];
    let mut out = Vec::new();
    for (name, ranges) in layers {
        for t in pick_times(ranges) {
            out.push((name, t));
        }
    }
    out.truncate(MAX_PER_VIDEO);
    out
}

/// Extract thumbnails for `analysis` into `dest_dir` (created if needed). Failures are skipped, never fatal.
pub fn extract(analysis: &VideoAnalysis, dest_dir: &Path) -> Vec<EvidenceFrame> {
    let Some(src) = analysis.source_path.as_deref() else {
        return Vec::new();
    };
    let wanted = plan(analysis);
    if wanted.is_empty() || std::fs::create_dir_all(dest_dir).is_err() {
        return Vec::new();
    }
    let mut frames = Vec::new();
    for (check, t) in wanted {
        let file = format!("{check}_{:08.2}.jpg", t);
        let out = dest_dir.join(&file);
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-ss", &format!("{t:.2}"), "-i"])
            .arg(src)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &format!("scale={THUMB_WIDTH}:-2"),
                "-q:v",
                "5",
            ])
            .arg(&out)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && out.exists() {
            frames.push(EvidenceFrame {
                check,
                time_secs: t,
                file,
            });
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(a: f64, b: f64) -> TimeRange {
        TimeRange {
            start_secs: a,
            end_secs: b,
        }
    }

    #[test]
    fn picks_midpoint_and_caps() {
        assert_eq!(pick_times(&[r(2.0, 4.0)]), vec![3.0]);
        let many: Vec<TimeRange> = (0..10).map(|i| r(i as f64, i as f64 + 1.0)).collect();
        assert_eq!(pick_times(&many).len(), MAX_PER_CHECK);
    }

    #[test]
    fn long_range_adds_an_end_frame() {
        let t = pick_times(&[r(0.0, 10.0)]);
        assert_eq!(t.len(), 2);
        assert!((t[1] - 9.8).abs() < 1e-9);
    }
}
