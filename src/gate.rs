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

    let verdict = if reasons.iter().any(|r| r.severity == Severity::Reject) {
        GateVerdict::Reject
    } else {
        GateVerdict::Accept
    };

    GateReport {
        episode: a.file.clone(),
        verdict,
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

    let reports: Vec<GateReport> = analyses.iter().map(|a| evaluate(a, &cfg.gate)).collect();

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
}
