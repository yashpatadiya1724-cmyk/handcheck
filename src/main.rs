use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde::Deserialize;

use handcheck::checks::{TimeRange, Verdict, VideoAnalysis};
use handcheck::config::Config;
use handcheck::gate::{run_gate, GateVerdict, Severity};
use handcheck::{run_check_full, run_check_with, RunOptions};

#[derive(Parser)]
#[command(
    name = "handcheck",
    version,
    about = "Offline quality checker for egocentric robot-training videos"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Analyze a video file or folder of videos
    Check {
        /// Path to a video file or folder
        input: PathBuf,
        /// Output directory for report.json and report.html
        #[arg(long, default_value = "report")]
        out: PathBuf,
        /// Optional path to config.toml
        #[arg(long)]
        config: Option<PathBuf>,
        /// Write per-frame explain.csv metrics for each video (off by default)
        #[arg(long, default_value_t = false)]
        explain: bool,
        /// Enable experimental blur check (off by default; 12.5% recall / 50.0% precision on 32-clip truth set)
        #[arg(long, default_value_t = false)]
        experimental_blur: bool,
        /// Enable experimental camera-shake check (off by default; 16.7% precision on real-base footage)
        #[arg(long, default_value_t = false)]
        experimental_shake: bool,
        /// Check per-camera resolution and FPS consistency across episodes (auto-enabled for LeRobot datasets with meta/info.json)
        #[arg(long, default_value_t = false)]
        lerobot: bool,
        /// Exit with code 2 if any video receives a Review or Fail verdict (useful for CI/upload gates)
        #[arg(long, default_value_t = false)]
        strict: bool,

        /// Save thumbnails of flagged frames into the report folder (writes frames of your footage to disk).
        #[arg(long, default_value_t = false)]
        evidence: bool,
    },
    /// Station accept/reject gate: ACCEPT or REJECT per video, with reject reason codes.
    /// Exit code 0 = all ACCEPT, 2 = at least one REJECT, 1 = runtime error.
    Gate {
        /// Path to an episode video or a folder of episode videos
        input: PathBuf,
        /// Output directory for gate.json (one per episode) and gate_summary.json
        #[arg(long, default_value = "report")]
        out: PathBuf,
        /// Optional path to config.toml (see the [gate] section)
        #[arg(long)]
        config: Option<PathBuf>,
        /// Check per-camera resolution and FPS consistency across episodes (auto-enabled for LeRobot datasets with meta/info.json)
        #[arg(long, default_value_t = false)]
        lerobot: bool,
    },
    /// Evaluate HandCheck against a labels.json ground-truth file (skips duplicate check)
    Eval {
        /// Folder containing labeled videos
        input: PathBuf,
        /// Path to labels.json
        #[arg(long)]
        labels: PathBuf,
        /// Optional path to config.toml
        #[arg(long)]
        config: Option<PathBuf>,
        /// Enable experimental blur check during evaluation
        #[arg(long, default_value_t = false)]
        experimental_blur: bool,
        /// Enable experimental camera-shake check during evaluation
        #[arg(long, default_value_t = false)]
        experimental_shake: bool,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ClipLabel {
    blur: bool,
    darkness: bool,
    overexposure: bool,
    shake: bool,
    idle: bool,
}

#[derive(Default)]
struct CheckStats {
    tp: usize,
    fp: usize,
    fn_: usize,
    flagged_clips: Vec<String>,
    missed_clips: Vec<String>,
    pos_flagged_secs: f64,
    pos_total_secs: f64,
    neg_flagged_secs: f64,
    neg_total_secs: f64,
}

impl CheckStats {
    fn update(&mut self, file: &str, ranges: &[TimeRange], duration_secs: f64, actual: bool) {
        let predicted = !ranges.is_empty();
        let flagged_secs: f64 = ranges
            .iter()
            .map(|r| (r.end_secs - r.start_secs).max(0.0))
            .sum();

        match (predicted, actual) {
            (true, true) => {
                self.tp += 1;
                self.flagged_clips.push(format!("{file} (TP)"));
            }
            (true, false) => {
                self.fp += 1;
                self.flagged_clips.push(format!("{file} (FP)"));
            }
            (false, true) => {
                self.fn_ += 1;
                self.missed_clips.push(file.to_string());
            }
            (false, false) => {}
        }

        if actual {
            self.pos_flagged_secs += flagged_secs;
            self.pos_total_secs += duration_secs;
        } else {
            self.neg_flagged_secs += flagged_secs;
            self.neg_total_secs += duration_secs;
        }
    }

    fn precision(&self) -> f64 {
        if self.tp + self.fp == 0 {
            1.0
        } else {
            self.tp as f64 / (self.tp + self.fp) as f64
        }
    }

    fn recall(&self) -> f64 {
        if self.tp + self.fn_ == 0 {
            1.0
        } else {
            self.tp as f64 / (self.tp + self.fn_) as f64
        }
    }

    fn pos_time_pct(&self) -> f64 {
        if self.pos_total_secs > 0.0 {
            (self.pos_flagged_secs / self.pos_total_secs) * 100.0
        } else {
            0.0
        }
    }

    fn neg_time_pct(&self) -> f64 {
        if self.neg_total_secs > 0.0 {
            (self.neg_flagged_secs / self.neg_total_secs) * 100.0
        } else {
            0.0
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Commands::Check {
            input,
            out,
            config,
            explain,
            experimental_blur,
            experimental_shake,
            lerobot,
            strict,
            evidence,
        } => {
            let cfg = match Config::load(config.as_deref()) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error loading config: {err:#}");
                    return ExitCode::from(1);
                }
            };

            match run_check_with(
                &input,
                &out,
                &cfg,
                &RunOptions {
                    explain,
                    experimental_blur,
                    experimental_shake,
                    skip_duplicates: false,
                    lerobot,
                    evidence,
                },
            ) {
                Ok(analyses) => {
                    for a in &analyses {
                        println!(
                            "[{:?}] {} -> {:.1}s / {:.1}s usable | {}",
                            a.verdict, a.file, a.usable_seconds, a.duration_secs, a.reason
                        );
                    }
                    if strict && analyses.iter().any(|a| a.verdict != Verdict::Pass) {
                        return ExitCode::from(2);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err:#}");
                    ExitCode::from(1)
                }
            }
        }
        Commands::Gate {
            input,
            out,
            config,
            lerobot,
        } => {
            let cfg = match Config::load(config.as_deref()) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error loading config: {err:#}");
                    return ExitCode::from(1);
                }
            };
            match run_gate(&input, &out, &cfg, lerobot) {
                Ok(reports) => {
                    for r in &reports {
                        let mut codes: Vec<&str> = r
                            .reasons
                            .iter()
                            .filter(|x| x.severity == Severity::Reject)
                            .map(|x| x.code.as_str())
                            .collect();
                        codes.dedup();
                        let warns = r
                            .reasons
                            .iter()
                            .filter(|x| x.severity == Severity::Warn)
                            .count();
                        let verdict = match r.verdict {
                            GateVerdict::Accept => "ACCEPT",
                            GateVerdict::Reject => "REJECT",
                        };
                        println!(
                            "[{verdict}] {} | reject: {} | warnings: {warns}",
                            r.episode,
                            if codes.is_empty() {
                                "none".to_string()
                            } else {
                                codes.join(", ")
                            }
                        );
                    }
                    if reports.iter().any(|r| r.verdict == GateVerdict::Reject) {
                        return ExitCode::from(2);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err:#}");
                    ExitCode::from(1)
                }
            }
        }
        Commands::Eval {
            input,
            labels,
            config,
            experimental_blur,
            experimental_shake,
        } => {
            let cfg = match Config::load(config.as_deref()) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error loading config: {err:#}");
                    return ExitCode::from(1);
                }
            };
            let raw_labels = match std::fs::read_to_string(&labels) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error reading {}: {err}", labels.display());
                    return ExitCode::from(1);
                }
            };
            let label_map: HashMap<String, ClipLabel> = match serde_json::from_str(&raw_labels) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("Error parsing {}: {err}", labels.display());
                    return ExitCode::from(1);
                }
            };

            let temp_out = std::env::temp_dir().join("handcheck_eval_report");
            let analyses = match run_check_full(
                &input,
                &temp_out,
                &cfg,
                false,
                experimental_blur,
                experimental_shake,
                true,
            ) {
                Ok(a) => a,
                Err(err) => {
                    eprintln!("Error: {err:#}");
                    return ExitCode::from(1);
                }
            };
            let _ = std::fs::remove_dir_all(&temp_out);

            let by_file: HashMap<&str, &VideoAnalysis> =
                analyses.iter().map(|a| (a.file.as_str(), a)).collect();

            let mut c_blur = CheckStats::default();
            let mut c_dark = CheckStats::default();
            let mut c_over = CheckStats::default();
            let mut c_shake = CheckStats::default();
            let mut c_idle = CheckStats::default();

            let mut keys: Vec<&String> = label_map.keys().collect();
            keys.sort();

            for file in keys {
                let exp = &label_map[file];
                let Some(a) = by_file.get(file.as_str()) else {
                    eprintln!(
                        "Warning: labeled file `{file}` not found in {}",
                        input.display()
                    );
                    continue;
                };
                c_blur.update(file, &a.checks.blur, a.duration_secs, exp.blur);
                c_dark.update(file, &a.checks.darkness, a.duration_secs, exp.darkness);
                c_over.update(
                    file,
                    &a.checks.overexposure,
                    a.duration_secs,
                    exp.overexposure,
                );
                c_shake.update(file, &a.checks.shake, a.duration_secs, exp.shake);
                c_idle.update(file, &a.checks.idle, a.duration_secs, exp.idle);
            }

            println!(
                "Check         | TP | FP | FN | Precision | Recall | PosTimeFlagged | NegTimeFlagged"
            );
            println!(
                "--------------+----+----+----+-----------+--------+----------------+---------------"
            );
            for (name, c) in [
                ("blur", &c_blur),
                ("darkness", &c_dark),
                ("overexposure", &c_over),
                ("shake", &c_shake),
                ("idle", &c_idle),
            ] {
                println!(
                    "{name:<13} | {:>2} | {:>2} | {:>2} | {:>8.1}% | {:>5.1}% | {:>13.1}% | {:>13.1}%",
                    c.tp,
                    c.fp,
                    c.fn_,
                    c.precision() * 100.0,
                    c.recall() * 100.0,
                    c.pos_time_pct(),
                    c.neg_time_pct(),
                );
            }

            println!("\nFlagged / Missed clips per check:");
            for (name, c) in [
                ("blur", &c_blur),
                ("darkness", &c_dark),
                ("overexposure", &c_over),
                ("shake", &c_shake),
                ("idle", &c_idle),
            ] {
                let flagged = if c.flagged_clips.is_empty() {
                    String::from("none")
                } else {
                    c.flagged_clips.join(", ")
                };
                let missed = if c.missed_clips.is_empty() {
                    String::from("none")
                } else {
                    c.missed_clips.join(", ")
                };
                println!("  {name}: flagged=[{flagged}] | missed=[{missed}]");
            }

            ExitCode::SUCCESS
        }
    }
}
