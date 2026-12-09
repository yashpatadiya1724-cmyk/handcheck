use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub sampling: SamplingConfig,
    pub processing: ProcessingConfig,
    pub blur: BlurConfig,
    pub exposure: ExposureConfig,
    pub shake: ShakeConfig,
    pub idle: IdleConfig,
    pub duplicate: DuplicateConfig,
    pub verdict: VerdictConfig,
    pub gate: GateConfig,
}

/// Reason codes the `gate` command can emit. `reject_on` may only contain these.
pub const GATE_CODES: &[&str] = &[
    "DARK",
    "OVEREXPOSED",
    "FROZEN",
    "CORRUPT_FRAMES",
    "FORMAT_MISMATCH",
    "DROPPED_FRAMES",
    "STREAM_DESYNC",
];

/// Settings for the station accept/reject gate (`handcheck gate`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GateConfig {
    /// Reason codes that cause a REJECT. Any other detected code is reported as a warning only.
    pub reject_on: Vec<String>,
    /// A range-based code only rejects when its flagged time adds up to at least this many seconds.
    /// Shorter flags are still listed, as warnings. Does not apply to FORMAT_MISMATCH.
    pub min_reject_secs: f64,
    pub timing: GateTimingConfig,
    pub sync: GateSyncConfig,
}

/// Dropped-frame detection from container timestamps (`[gate.timing]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GateTimingConfig {
    /// A gap between two frames counts as dropped frames when it is longer than this many
    /// median frame intervals. Must be >= 1.5 (the smallest gap the analysis records).
    pub gap_factor: f64,
    /// DROPPED_FRAMES rejects when the estimated missing frames add up to at least this many.
    /// Fewer are listed as warnings.
    pub reject_dropped_frames: u32,
}

impl Default for GateTimingConfig {
    fn default() -> Self {
        Self {
            gap_factor: 2.0,
            reject_dropped_frames: 3,
        }
    }
}

/// Sync between the camera streams of one episode (`[gate.sync]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GateSyncConfig {
    /// STREAM_DESYNC when the cameras of one episode start or end more than this many frame
    /// intervals apart.
    pub max_offset_frames: f64,
}

impl Default for GateSyncConfig {
    fn default() -> Self {
        Self {
            max_offset_frames: 2.0,
        }
    }
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            // FROZEN is a warning by default: the idle check is about 71% precise on the
            // project's own truth set, so it should not discard an episode by itself.
            reject_on: [
                "DARK",
                "OVEREXPOSED",
                "CORRUPT_FRAMES",
                "FORMAT_MISMATCH",
                "DROPPED_FRAMES",
                "STREAM_DESYNC",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            min_reject_secs: 1.0,
            timing: GateTimingConfig::default(),
            sync: GateSyncConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SamplingConfig {
    pub fps: f64,
    pub width: u32,
    pub blur_width: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessingConfig {
    /// 0 = use number of available CPU cores.
    pub max_workers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BlurConfig {
    pub min_laplacian_var: f64,
    pub min_duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExposureConfig {
    pub min_mean_brightness: f64,
    pub max_mean_brightness: f64,
    pub dark_pixel_threshold: u8,
    pub bright_pixel_threshold: u8,
    pub max_dark_clipped_ratio: f64,
    pub max_bright_clipped_ratio: f64,
    pub min_duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShakeConfig {
    pub min_mad: f64,
    pub min_mad_std: f64,
    pub max_steady_mad: f64,
    pub min_duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IdleConfig {
    pub max_mad: f64,
    pub min_duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DuplicateConfig {
    pub max_hamming_distance: f64,
    pub min_sharpness_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VerdictConfig {
    pub pass_min_usable_ratio: f64,
    pub review_min_usable_ratio: f64,
}

impl Default for SamplingConfig {
    fn default() -> Self {
        Self {
            fps: 5.0,
            width: 320,
            blur_width: 960,
        }
    }
}

impl Default for BlurConfig {
    fn default() -> Self {
        Self {
            min_laplacian_var: 17.0,
            min_duration_secs: 0.4,
        }
    }
}

impl Default for ExposureConfig {
    fn default() -> Self {
        Self {
            min_mean_brightness: 40.0,
            max_mean_brightness: 215.0,
            dark_pixel_threshold: 8,
            bright_pixel_threshold: 247,
            max_dark_clipped_ratio: 0.65,
            max_bright_clipped_ratio: 0.50,
            min_duration_secs: 0.4,
        }
    }
}

impl Default for ShakeConfig {
    fn default() -> Self {
        Self {
            min_mad: 10.0,
            min_mad_std: 1.5,
            max_steady_mad: 45.0,
            min_duration_secs: 0.8,
        }
    }
}

impl Default for IdleConfig {
    fn default() -> Self {
        Self {
            max_mad: 2.0,
            min_duration_secs: 2.0,
        }
    }
}

impl Default for DuplicateConfig {
    fn default() -> Self {
        Self {
            max_hamming_distance: 6.0,
            min_sharpness_ratio: 0.50,
        }
    }
}

impl Default for VerdictConfig {
    fn default() -> Self {
        Self {
            pass_min_usable_ratio: 0.85,
            review_min_usable_ratio: 0.50,
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        match path {
            Some(p) => {
                let raw = fs::read_to_string(p)
                    .with_context(|| format!("Failed to read config file: {}", p.display()))?;
                let cfg: Config = toml::from_str(&raw)
                    .with_context(|| format!("Failed to parse TOML config: {}", p.display()))?;
                cfg.validate()?;
                Ok(cfg)
            }
            None => Ok(Self::default()),
        }
    }

    pub fn effective_workers(&self) -> usize {
        if self.processing.max_workers > 0 {
            self.processing.max_workers
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
        }
    }

    fn validate(&self) -> Result<()> {
        anyhow::ensure!(self.sampling.fps > 0.0, "sampling.fps must be > 0");
        anyhow::ensure!(self.sampling.width >= 16, "sampling.width must be >= 16");
        anyhow::ensure!(
            self.gate.min_reject_secs >= 0.0,
            "gate.min_reject_secs must be >= 0"
        );
        anyhow::ensure!(
            self.gate.timing.gap_factor >= 1.5,
            "gate.timing.gap_factor must be >= 1.5"
        );
        anyhow::ensure!(
            self.gate.sync.max_offset_frames >= 0.0,
            "gate.sync.max_offset_frames must be >= 0"
        );
        for code in &self.gate.reject_on {
            anyhow::ensure!(
                GATE_CODES.contains(&code.to_ascii_uppercase().as_str()),
                "gate.reject_on has unknown code `{code}` (valid: {})",
                GATE_CODES.join(", ")
            );
        }
        Ok(())
    }
}
