pub mod checks;
pub mod config;
pub mod evidence;
pub mod ffmpeg;
pub mod gate;
pub mod report;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rayon::prelude::*;

use crate::checks::{
    check_stream_consistency, detect_duplicates, StreamingAnalyzer, VideoAnalysis,
};
use crate::config::Config;

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "mkv", "avi", "webm", "m4v", "ogv"];

pub fn collect_video_files(input: &Path) -> Result<Vec<PathBuf>> {
    if !input.exists() {
        bail!("Input path does not exist: {}", input.display());
    }

    if input.is_file() {
        return Ok(vec![input.to_path_buf()]);
    }

    let mut files = Vec::new();
    collect_recursive(input, &mut files)?;
    files.sort();

    if files.is_empty() {
        bail!("No video files found in {}", input.display());
    }
    Ok(files)
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)
        .with_context(|| format!("Failed to read directory: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_recursive(&path, out)?;
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if VIDEO_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
            {
                out.push(path);
            }
        }
    }
    Ok(())
}

pub fn analyze_single_file(path: &Path, label: String, cfg: &Config) -> Result<VideoAnalysis> {
    analyze_single_file_with_options(path, label, cfg, false, false, false)
}

pub fn analyze_single_file_with_explain(
    path: &Path,
    label: String,
    cfg: &Config,
    explain: bool,
) -> Result<VideoAnalysis> {
    analyze_single_file_with_options(path, label, cfg, explain, false, false)
}

pub fn analyze_single_file_with_options(
    path: &Path,
    label: String,
    cfg: &Config,
    explain: bool,
    experimental_blur: bool,
    experimental_shake: bool,
) -> Result<VideoAnalysis> {
    let mut analyzer =
        StreamingAnalyzer::with_options(cfg, explain, experimental_blur, experimental_shake);
    // Separate low-res colour pass (green/flat frames, truncated tail). Never fatal.
    match crate::checks::color::corruption_ranges(path) {
        Ok(ranges) => analyzer.set_corruption(ranges),
        Err(err) => eprintln!(
            "warning: colour pass skipped for {}: {err:#}",
            path.display()
        ),
    }
    let blur_w = if experimental_blur || explain {
        cfg.sampling.blur_width
    } else {
        cfg.sampling.width
    };
    let meta = ffmpeg::stream_grayscale_frames(
        path,
        cfg.sampling.fps,
        cfg.sampling.width,
        blur_w,
        |frame, w, h| {
            analyzer.push_frame(frame, w as usize, h as usize);
            Ok(())
        },
    )?;
    let mut analysis = analyzer.finish(label, meta.fps, meta.duration_secs);
    analysis.source_width = Some(meta.source_width);
    analysis.source_height = Some(meta.source_height);
    analysis.source_fps = meta.source_fps;
    analysis.source_path = Some(path.to_path_buf());
    match ffmpeg::probe_packet_pts(path) {
        Ok(pts) => analysis.timing = checks::timing_from_pts(&pts),
        Err(e) => eprintln!("Warning: frame timing not read for {}: {e}", analysis.file),
    }
    Ok(analysis)
}

pub fn run_check(input: &Path, out_dir: &Path, cfg: &Config) -> Result<Vec<VideoAnalysis>> {
    run_check_with_options(input, out_dir, cfg, false)
}

pub fn run_check_with_options(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    explain: bool,
) -> Result<Vec<VideoAnalysis>> {
    run_check_full(input, out_dir, cfg, explain, false, false, false)
}

pub fn run_check_full(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    explain: bool,
    experimental_blur: bool,
    experimental_shake: bool,
    skip_duplicates: bool,
) -> Result<Vec<VideoAnalysis>> {
    run_check_batch(
        input,
        out_dir,
        cfg,
        explain,
        experimental_blur,
        experimental_shake,
        skip_duplicates,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
/// Options for [`run_check_with`]. `Default` matches the plain `check` command.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub explain: bool,
    pub experimental_blur: bool,
    pub experimental_shake: bool,
    pub skip_duplicates: bool,
    pub lerobot: bool,
    /// Save small thumbnails of flagged frames next to the reports. Off by default because it writes
    /// frames of your footage (possibly with faces) to disk.
    pub evidence: bool,
}

pub fn run_check_with(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    opts: &RunOptions,
) -> Result<Vec<VideoAnalysis>> {
    run_check_inner(input, out_dir, cfg, opts)
}

#[allow(clippy::too_many_arguments)]
pub fn run_check_batch(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    explain: bool,
    experimental_blur: bool,
    experimental_shake: bool,
    skip_duplicates: bool,
    lerobot: bool,
) -> Result<Vec<VideoAnalysis>> {
    run_check_inner(
        input,
        out_dir,
        cfg,
        &RunOptions {
            explain,
            experimental_blur,
            experimental_shake,
            skip_duplicates,
            lerobot,
            evidence: false,
        },
    )
}

fn run_check_inner(
    input: &Path,
    out_dir: &Path,
    cfg: &Config,
    opts: &RunOptions,
) -> Result<Vec<VideoAnalysis>> {
    let analyses = analyze_batch(input, cfg, opts)?;
    report::write_reports_with(out_dir, &analyses, opts.explain, opts.evidence)?;
    Ok(analyses)
}

/// Analyze every video under `input` and return the results without writing any report files.
/// Shared by `check` (which then writes reports) and `gate` (which writes its own).
pub fn analyze_batch(input: &Path, cfg: &Config, opts: &RunOptions) -> Result<Vec<VideoAnalysis>> {
    let RunOptions {
        explain,
        experimental_blur,
        experimental_shake,
        skip_duplicates,
        lerobot,
        ..
    } = *opts;
    ffmpeg::check_tools()?;
    let files = collect_video_files(input)?;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.effective_workers())
        .build()
        .context("Failed to build rayon thread pool")?;

    let mut analyses: Vec<VideoAnalysis> = pool.install(|| {
        files
            .par_iter()
            .map(|path| {
                let label = if input.is_dir() {
                    path.strip_prefix(input)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .replace('\\', "/")
                } else {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                };
                analyze_single_file_with_options(
                    path,
                    label,
                    cfg,
                    explain,
                    experimental_blur,
                    experimental_shake,
                )
            })
            .collect::<Result<Vec<VideoAnalysis>>>()
    })?;

    if !skip_duplicates {
        detect_duplicates(&mut analyses, cfg);
    } else {
        analyses.sort_by(|a, b| a.file.cmp(&b.file));
    }

    let is_lerobot_dir = input.is_dir() && input.join("meta").join("info.json").exists();
    if lerobot || is_lerobot_dir {
        check_stream_consistency(&mut analyses);
    }

    for a in &mut analyses {
        a.priority = crate::checks::triage_priority(a);
    }
    Ok(analyses)
}
