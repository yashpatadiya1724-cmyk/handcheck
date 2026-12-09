//! Station accept/reject gate.
//!
//! Runs the existing pixel checks on each episode video and turns the result into a single
//! `ACCEPT` / `REJECT` decision with stable reason codes. It adds no new detection: it only
//! maps what the checks already find. Each video file is judged on its own; combining the
//! cameras of one episode is not done yet.
//!
//! Thresholds here are not validated on real station data.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::checks::{TimeRange, VideoAnalysis};
use crate::config::{Config, GateConfig};
use crate::{analyze_batch, report, RunOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum GateVerdict {
    Accept,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Counts toward REJECT.
    Reject,
    /// Listed for the operator, does not change the verdict.
    Warn,
}

#[derive(Debug, Clone, Serialize)]
pub struct GateReason {
    pub code: String,
    pub severity: Severity,
    /// `None` for whole-episode reasons such as FORMAT_MISMATCH.
    pub start_secs: Option<f64>,
    pub end_secs: Option<f64>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GateReport {
    pub episode: String,
    pub verdict: GateVerdict,
    pub duration_secs: f64,
    pub reasons: Vec<GateReason>,
}

fn total_secs(ranges: &[TimeRange]) -> f64 {
    ranges
        .iter()
        .map(|r| (r.end_secs - r.start_secs).max(0.0))
        .sum()
}

fn is_reject_code(cfg: &GateConfig, code: &str) -> bool {
    cfg.reject_on.iter().any(|c| c.eq_ignore_ascii_case(code))
}

fn verdict_of(reasons: &[GateReason]) -> GateVerdict {
    if reasons.iter().any(|r| r.severity == Severity::Reject) {
        GateVerdict::Reject
    } else {
        GateVerdict::Accept
    }
}

/// Key shared by the camera videos of one LeRobot episode: the path with the
/// `observation.*` camera folder removed. `None` for paths without a camera folder.
pub fn episode_key(file: &str) -> Option<String> {
    let parts: Vec<&str> = file.split(['/', '\\']).collect();
    let cam = parts.iter().position(|p| p.starts_with("observation."))?;
    let rest: Vec<&str> = parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != cam)
        .map(|(_, p)| *p)
        .collect();
    Some(rest.join("/"))
}

/// Add STREAM_DESYNC to every stream of an episode whose cameras start or end too far apart,
/// then refresh the verdicts. `reports` and `analyses` must be in the same order.
pub fn add_sync_reasons(reports: &mut [GateReport], analyses: &[VideoAnalysis], cfg: &GateConfig) {
    use std::collections::BTreeMap;

    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, a) in analyses.iter().enumerate() {
        if a.timing.is_some() {
            if let Some(key) = episode_key(&a.file) {
                groups.entry(key).or_default().push(i);
            }
        }
    }

    for (key, idx) in groups {
        if idx.len() < 2 {
            continue;
        }
        let timings: Vec<_> = idx
            .iter()
            .filter_map(|&i| analyses[i].timing.as_ref())
            .collect();
        let spread = |f: fn(&crate::checks::TimingInfo) -> f64| {
            let vals: Vec<f64> = timings.iter().map(|t| f(t)).collect();
            vals.iter().cloned().fold(f64::MIN, f64::max)
                - vals.iter().cloned().fold(f64::MAX, f64::min)
        };
        let start_spread = spread(|t| t.first_pts_secs);
        let end_spread = spread(|t| t.last_pts_secs);
        let interval = timings
            .iter()
            .map(|t| t.median_interval_secs)
            .fold(0.0_f64, f64::max);
        let limit = cfg.sync.max_offset_frames * interval;
        if start_spread <= limit && end_spread <= limit {
            continue;
        }
        let severity = if is_reject_code(cfg, "STREAM_DESYNC") {
            Severity::Reject
        } else {
            Severity::Warn
        };
        for &i in &idx {
            reports[i].reasons.push(GateReason {
                code: "STREAM_DESYNC".to_string(),
                severity,
                start_secs: None,
                end_secs: None,
                detail: format!(
                    "{} cameras of {key}: start times differ by {start_spread:.2}s, end times by {end_spread:.2}s (limit {limit:.2}s)",
                    idx.len()
                ),
            });
            reports[i].verdict = verdict_of(&reports[i].reasons);
        }
    }
}

/// Turn one analysis into a gate decision.
pub fn evaluate(a: &VideoAnalysis, cfg: &GateConfig) -> GateReport {
    let mut reasons = Vec::new();

    let range_checks: [(&str, &[TimeRange], &str); 4] = [
        ("DARK", &a.checks.darkness, "frame too dark"),
        ("OVEREXPOSED", &a.checks.overexposure, "frame overexposed"),
        ("FROZEN", &a.checks.idle, "almost no pixel motion"),
        (
            "CORRUPT_FRAMES",
            &a.checks.corruption,
            "corrupted frames or undecodable tail",
        ),
    ];

    for (code, ranges, what) in range_checks {
        if ranges.is_empty() {
            continue;
        }
        let severity = if is_reject_code(cfg, code) && total_secs(ranges) >= cfg.min_reject_secs {
            Severity::Reject
        } else {
            Severity::Warn
        };
        for r in ranges {
            reasons.push(GateReason {
                code: code.to_string(),
                severity,
                start_secs: Some(r.start_secs),
                end_secs: Some(r.end_secs),
                detail: format!("{what} ({:.1}s)", (r.end_secs - r.start_secs).max(0.0)),
            });
        }
    }

    if let Some(t) = &a.timing {
        let min_gap = cfg.timing.gap_factor * t.median_interval_secs;
        let gaps: Vec<(&TimeRange, u32)> = t
            .gaps
            .iter()
            .filter(|g| g.end_secs - g.start_secs > min_gap)
            .map(|g| {
                let missing = ((g.end_secs - g.start_secs) / t.median_interval_secs).round() - 1.0;
                (g, missing.max(1.0) as u32)
            })
            .collect();
        let total_missing: u32 = gaps.iter().map(|(_, n)| *n).sum();
        let severity = if is_reject_code(cfg, "DROPPED_FRAMES")
            && total_missing >= cfg.timing.reject_dropped_frames
        {
            Severity::Reject
        } else {
            Severity::Warn
        };
        for (g, missing) in gaps {
            reasons.push(GateReason {
                code: "DROPPED_FRAMES".to_string(),
                severity,
                start_secs: Some(g.start_secs),
                end_secs: Some(g.end_secs),
                detail: format!("about {missing} frame(s) missing between these timestamps"),
            });
        }
    }

    if let Some(detail) = &a.stream_mismatch {
        let severity = if is_reject_code(cfg, "FORMAT_MISMATCH") {
            Severity::Reject
        } else {
            Severity::Warn
        };
        reasons.push(GateReason {
            code: "FORMAT_MISMATCH".to_string(),
            severity,
            start_secs: None,
            end_secs: None,
            detail: detail.clone(),
        });
    }

    GateReport {
        episode: a.file.clone(),
        verdict: verdict_of(&reasons),
        duration_secs: a.duration_secs,
        reasons,
    }
}

#[derive(Serialize)]
struct SummaryRow<'a> {
    episode: &'a str,
    verdict: GateVerdict,
    reject_codes: Vec<&'a str>,
}

/// Analyze `input` (a video or a folder of videos), write `gate.json` per episode under
/// `out_dir/<episode>/` plus `out_dir/gate_summary.json`, and return the decisions.
pub fn run_gate(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    lerobot: bool,
) -> Result<Vec<GateReport>> {
    let analyses = analyze_batch(
        input,
        cfg,
        &RunOptions {
            // Duplicates are a cross-episode question, not a per-episode accept/reject one.
            skip_duplicates: true,
            lerobot,
            ..RunOptions::default()
        },
    )?;

    let mut reports: Vec<GateReport> = analyses.iter().map(|a| evaluate(a, &cfg.gate)).collect();
    add_sync_reasons(&mut reports, &analyses, &cfg.gate);

    fs::create_dir_all(out_dir)
        .with_context(|| format!("Failed to create output directory: {}", out_dir.display()))?;
    let dirs = report::episode_dir_names(&analyses);
    for (rep, dir) in reports.iter().zip(&dirs) {
        let episode_dir = out_dir.join(dir);
        fs::create_dir_all(&episode_dir)?;
        let json = serde_json::to_string_pretty(rep)?;
        let path = episode_dir.join("gate.json");
        fs::write(&path, &json).with_context(|| format!("Failed to write {}", path.display()))?;
        if reports.len() == 1 {
            let root = out_dir.join("gate.json");
            fs::write(&root, &json)
                .with_context(|| format!("Failed to write {}", root.display()))?;
        }
    }

    let summary: Vec<SummaryRow> = reports
        .iter()
        .map(|r| SummaryRow {
            episode: &r.episode,
            verdict: r.verdict,
            reject_codes: {
                let mut codes: Vec<&str> = r
                    .reasons
                    .iter()
                    .filter(|x| x.severity == Severity::Reject)
                    .map(|x| x.code.as_str())
                    .collect();
                codes.dedup();
                codes
            },
        })
        .collect();
    let summary_path = out_dir.join("gate_summary.json");
    fs::write(&summary_path, serde_json::to_string_pretty(&summary)?)
        .with_context(|| format!("Failed to write {}", summary_path.display()))?;

    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{CheckRanges, Verdict};

    fn range(a: f64, b: f64) -> TimeRange {
        TimeRange {
            start_secs: a,
            end_secs: b,
        }
    }

    fn analysis(checks: CheckRanges, mismatch: Option<&str>) -> VideoAnalysis {
        VideoAnalysis {
            file: "ep0.mp4".into(),
            duration_secs: 10.0,
            usable_seconds: 10.0,
            source_width: None,
            source_height: None,
            source_fps: None,
            timing: None,
            checks,
            duplicate_of: vec![],
            stream_mismatch: mismatch.map(|s| s.to_string()),
            verdict: Verdict::Pass,
            reason: String::new(),
            priority: 0,
            frame_signatures: vec![],
            explain_frames: vec![],
            source_path: None,
        }
    }

    fn empty() -> CheckRanges {
        CheckRanges {
            blur: vec![],
            darkness: vec![],
            overexposure: vec![],
            shake: vec![],
            idle: vec![],
            corruption: vec![],
        }
    }

    #[test]
    fn clean_episode_is_accepted() {
        let r = evaluate(&analysis(empty(), None), &GateConfig::default());
        assert_eq!(r.verdict, GateVerdict::Accept);
        assert!(r.reasons.is_empty());
    }

    #[test]
    fn long_dark_range_rejects() {
        let mut c = empty();
        c.darkness = vec![range(1.0, 4.0)];
        let r = evaluate(&analysis(c, None), &GateConfig::default());
        assert_eq!(r.verdict, GateVerdict::Reject);
        assert_eq!(r.reasons[0].code, "DARK");
        assert_eq!(r.reasons[0].severity, Severity::Reject);
    }

    #[test]
    fn short_dark_range_only_warns() {
        let mut c = empty();
        c.darkness = vec![range(1.0, 1.4)];
        let r = evaluate(&analysis(c, None), &GateConfig::default());
        assert_eq!(r.verdict, GateVerdict::Accept);
        assert_eq!(r.reasons[0].severity, Severity::Warn);
    }

    #[test]
    fn frozen_warns_by_default_but_rejects_when_configured() {
        let mut c = empty();
        c.idle = vec![range(0.0, 8.0)];
        let a = analysis(c, None);
        assert_eq!(
            evaluate(&a, &GateConfig::default()).verdict,
            GateVerdict::Accept
        );
        let strict = GateConfig {
            reject_on: vec!["frozen".into()],
            ..GateConfig::default()
        };
        assert_eq!(evaluate(&a, &strict).verdict, GateVerdict::Reject);
    }

    #[test]
    fn format_mismatch_rejects_with_no_time_range() {
        let r = evaluate(
            &analysis(empty(), Some("320x240 vs 160x120")),
            &GateConfig::default(),
        );
        assert_eq!(r.verdict, GateVerdict::Reject);
        assert_eq!(r.reasons[0].code, "FORMAT_MISMATCH");
        assert!(r.reasons[0].start_secs.is_none());
    }

    #[test]
    fn empty_reject_list_never_rejects() {
        let mut c = empty();
        c.darkness = vec![range(0.0, 9.0)];
        c.corruption = vec![range(0.0, 9.0)];
        let cfg = GateConfig {
            reject_on: vec![],
            ..GateConfig::default()
        };
        let r = evaluate(&analysis(c, Some("x")), &cfg);
        assert_eq!(r.verdict, GateVerdict::Accept);
        assert_eq!(r.reasons.len(), 3);
    }

    fn timing(
        median: f64,
        first: f64,
        last: f64,
        gaps: Vec<TimeRange>,
    ) -> crate::checks::TimingInfo {
        crate::checks::TimingInfo {
            frames: 100,
            avg_fps: 1.0 / median,
            median_interval_secs: median,
            max_interval_secs: median,
            irregular_intervals: gaps.len(),
            variable_cadence: !gaps.is_empty(),
            first_pts_secs: first,
            last_pts_secs: last,
            gaps,
        }
    }

    fn with_timing(file: &str, t: crate::checks::TimingInfo) -> VideoAnalysis {
        let mut a = analysis(empty(), None);
        a.file = file.into();
        a.timing = Some(t);
        a
    }

    #[test]
    fn many_missing_frames_reject_and_few_only_warn() {
        let m = 0.1;
        // Three gaps of 3 intervals = 2 missing frames each = 6 missing.
        let many = timing(
            m,
            0.0,
            10.0,
            vec![range(1.0, 1.3), range(3.0, 3.3), range(5.0, 5.3)],
        );
        let r = evaluate(&with_timing("a.mp4", many), &GateConfig::default());
        assert_eq!(r.verdict, GateVerdict::Reject);
        assert_eq!(r.reasons.len(), 3);
        assert!(r.reasons.iter().all(|x| x.code == "DROPPED_FRAMES"));

        // One gap of 3 intervals = 2 missing frames, below the default of 3.
        let few = timing(m, 0.0, 10.0, vec![range(1.0, 1.3)]);
        let r = evaluate(&with_timing("a.mp4", few), &GateConfig::default());
        assert_eq!(r.verdict, GateVerdict::Accept);
        assert_eq!(r.reasons[0].severity, Severity::Warn);
    }

    #[test]
    fn gap_below_gap_factor_is_ignored() {
        // 1.8 intervals: recorded by the analysis (>1.5x) but under the default factor of 2.0.
        let t = timing(0.1, 0.0, 10.0, vec![range(1.0, 1.18)]);
        let r = evaluate(&with_timing("a.mp4", t), &GateConfig::default());
        assert!(r.reasons.is_empty());
    }

    #[test]
    fn episode_key_removes_only_the_camera_folder() {
        assert_eq!(
            episode_key("videos/chunk-000/observation.images.top/episode_000000.mp4").as_deref(),
            Some("videos/chunk-000/episode_000000.mp4")
        );
        assert_eq!(
            episode_key("videos\\chunk-000\\observation.images.wrist\\episode_000000.mp4")
                .as_deref(),
            Some("videos/chunk-000/episode_000000.mp4")
        );
        assert_eq!(episode_key("clips/a.mp4"), None);
    }

    fn sync_reports(streams: Vec<VideoAnalysis>, cfg: &GateConfig) -> Vec<GateReport> {
        let mut reports: Vec<GateReport> = streams.iter().map(|a| evaluate(a, cfg)).collect();
        add_sync_reasons(&mut reports, &streams, cfg);
        reports
    }

    const TOP: &str = "videos/chunk-000/observation.images.top/episode_000000.mp4";
    const WRIST: &str = "videos/chunk-000/observation.images.wrist/episode_000000.mp4";

    #[test]
    fn aligned_cameras_are_not_desynced() {
        let cfg = GateConfig::default();
        let reps = sync_reports(
            vec![
                with_timing(TOP, timing(0.1, 0.0, 10.0, vec![])),
                with_timing(WRIST, timing(0.1, 0.1, 10.1, vec![])),
            ],
            &cfg,
        );
        assert!(reps
            .iter()
            .all(|r| r.verdict == GateVerdict::Accept && r.reasons.is_empty()));
    }

    #[test]
    fn start_offset_or_length_difference_rejects_both_streams() {
        let cfg = GateConfig::default();
        // Wrist starts 0.5s late (5 frames, limit is 2).
        let reps = sync_reports(
            vec![
                with_timing(TOP, timing(0.1, 0.0, 10.0, vec![])),
                with_timing(WRIST, timing(0.1, 0.5, 10.0, vec![])),
            ],
            &cfg,
        );
        assert!(reps.iter().all(|r| r.verdict == GateVerdict::Reject));
        assert!(reps.iter().all(|r| r.reasons[0].code == "STREAM_DESYNC"));
        // Wrist ends 3s early.
        let reps = sync_reports(
            vec![
                with_timing(TOP, timing(0.1, 0.0, 10.0, vec![])),
                with_timing(WRIST, timing(0.1, 0.0, 7.0, vec![])),
            ],
            &cfg,
        );
        assert!(reps.iter().all(|r| r.verdict == GateVerdict::Reject));
    }

    #[test]
    fn single_camera_and_flat_folders_skip_sync() {
        let cfg = GateConfig::default();
        let one = sync_reports(vec![with_timing(TOP, timing(0.1, 0.0, 10.0, vec![]))], &cfg);
        assert!(one[0].reasons.is_empty());
        let flat = sync_reports(
            vec![
                with_timing("a.mp4", timing(0.1, 0.0, 10.0, vec![])),
                with_timing("b.mp4", timing(0.1, 0.0, 3.0, vec![])),
            ],
            &cfg,
        );
        assert!(flat.iter().all(|r| r.reasons.is_empty()));
    }

    #[test]
    fn desync_only_warns_when_not_in_reject_list() {
        let cfg = GateConfig {
            reject_on: vec![],
            ..GateConfig::default()
        };
        let reps = sync_reports(
            vec![
                with_timing(TOP, timing(0.1, 0.0, 10.0, vec![])),
                with_timing(WRIST, timing(0.1, 0.5, 10.0, vec![])),
            ],
            &cfg,
        );
        assert!(reps.iter().all(|r| r.verdict == GateVerdict::Accept));
        assert_eq!(reps[0].reasons[0].severity, Severity::Warn);
    }
}
