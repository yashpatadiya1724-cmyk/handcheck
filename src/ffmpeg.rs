use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Copy)]
pub struct VideoMeta {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_secs: f64,
    pub frame_count: usize,
    pub source_width: u32,
    pub source_height: u32,
    pub source_fps: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub struct SourceVideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_secs: Option<f64>,
    pub fps: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<String>,
    r_frame_rate: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
}

#[derive(Debug, Deserialize)]
struct FfprobeSideData {
    rotation: Option<f64>,
}

/// Rotation (degrees) that ffmpeg applies automatically when decoding: the display-matrix
/// side data, or the legacy `rotate` tag.
fn stream_rotation(stream: &FfprobeStream) -> f64 {
    stream
        .side_data_list
        .iter()
        .find_map(|d| d.rotation)
        .or_else(|| {
            stream
                .tags
                .get("rotate")
                .and_then(|r| r.trim().parse::<f64>().ok())
        })
        .unwrap_or(0.0)
}

/// Dimensions as ffmpeg will actually decode them (swapped for 90/270 degree rotation).
fn display_dimensions(width: u32, height: u32, rotation_deg: f64) -> (u32, u32) {
    let quarter_turns = (rotation_deg / 90.0).round() as i64;
    if quarter_turns.rem_euclid(2) == 1 {
        (height, width)
    } else {
        (width, height)
    }
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
}

/// Verify that `ffmpeg` and `ffprobe` are available on PATH.
pub fn check_tools() -> Result<()> {
    for tool in ["ffmpeg", "ffprobe"] {
        let status = Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .with_context(|| {
                format!(
                    "Required tool `{tool}` not found or not executable. Please install ffmpeg/ffprobe and ensure it is on PATH."
                )
            })?;
        if !status.success() {
            bail!("`{tool} -version` exited with status {status}");
        }
    }
    Ok(())
}

fn parse_frame_rate(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num = num_s.parse::<f64>().ok()?;
        let den = den_s.parse::<f64>().ok()?;
        if den > 0.0 && num.is_finite() && den.is_finite() && num > 0.0 {
            return Some(num / den);
        }
        return None;
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// Probe source dimensions and duration using `ffprobe`.
pub fn probe_video(path: &Path) -> Result<(u32, u32, Option<f64>)> {
    let info = probe_video_info(path)?;
    Ok((info.width, info.height, info.duration_secs))
}

/// Probe source dimensions, duration, and frame rate using `ffprobe`.
pub fn probe_video_info(path: &Path) -> Result<SourceVideoInfo> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,duration,r_frame_rate:stream_tags=rotate:stream_side_data=rotation",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .with_context(|| format!("Failed to invoke ffprobe on {}", path.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed for {}: {}", path.display(), stderr.trim());
    }

    let parsed: FfprobeOutput = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Invalid ffprobe JSON for {}", path.display()))?;

    let stream = parsed
        .streams
        .first()
        .ok_or_else(|| anyhow!("No video stream found in {}", path.display()))?;

    let width = stream
        .width
        .ok_or_else(|| anyhow!("Missing video width in {}", path.display()))?;
    let height = stream
        .height
        .ok_or_else(|| anyhow!("Missing video height in {}", path.display()))?;

    let (width, height) = display_dimensions(width, height, stream_rotation(stream));

    let duration = parsed
        .format
        .and_then(|f| f.duration)
        .or_else(|| stream.duration.clone())
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);

    let fps = stream.r_frame_rate.as_deref().and_then(parse_frame_rate);

    Ok(SourceVideoInfo {
        width,
        height,
        duration_secs: duration,
        fps,
    })
}

/// Stream grayscale frames one by one from `ffmpeg` stdout using a single reusable buffer.
/// Decodes at `min(blur_width, src_w).max(base_width)` so blur can run at higher resolution
/// while other checks downsample in memory to `base_width`.
pub fn stream_grayscale_frames<F>(
    path: &Path,
    target_fps: f64,
    base_width: u32,
    blur_width: u32,
    mut on_frame: F,
) -> Result<VideoMeta>
where
    F: FnMut(&[u8], u32, u32) -> Result<()>,
{
    let info = probe_video_info(path)?;
    let (src_w, src_h, probed_duration, source_fps) =
        (info.width, info.height, info.duration_secs, info.fps);
    anyhow::ensure!(src_w > 0 && src_h > 0, "Invalid video dimensions");

    let target_width = blur_width.min(src_w).max(base_width);
    // Compute proportional even height so ffmpeg scaling matches our exact buffer size.
    let raw_h = (src_h as f64 * target_width as f64 / src_w as f64).round() as u32;
    let target_height = (raw_h & !1).max(2);
    let frame_bytes = (target_width as usize) * (target_height as usize);

    let vf = format!("fps={target_fps},scale={target_width}:{target_height}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to spawn ffmpeg for {}", path.display()))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Failed to capture ffmpeg stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("Failed to capture ffmpeg stderr"))?;

    // Drain stderr on a helper thread to avoid pipe deadlock on large errors.
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf);
        buf
    });

    let mut buf = vec![0u8; frame_bytes];
    let mut frame_count = 0_usize;
    loop {
        let mut read_so_far = 0;
        while read_so_far < frame_bytes {
            let n = stdout
                .read(&mut buf[read_so_far..])
                .with_context(|| format!("Error reading ffmpeg stdout for {}", path.display()))?;
            if n == 0 {
                break;
            }
            read_so_far += n;
        }
        if read_so_far < frame_bytes {
            break;
        }
        on_frame(&buf, target_width, target_height)?;
        frame_count += 1;
    }

    let status = child
        .wait()
        .with_context(|| format!("Failed waiting for ffmpeg on {}", path.display()))?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        bail!(
            "ffmpeg failed for {} ({}): {}",
            path.display(),
            status,
            stderr_text.trim()
        );
    }

    if frame_count == 0 {
        bail!("No frames decoded from {}", path.display());
    }

    let duration_secs = probed_duration.unwrap_or_else(|| frame_count as f64 / target_fps);

    Ok(VideoMeta {
        width: target_width,
        height: target_height,
        fps: target_fps,
        duration_secs,
        frame_count,
        source_width: src_w,
        source_height: src_h,
        source_fps,
    })
}

/// Presentation timestamps (seconds, sorted) of every video packet in the first video stream.
/// Reads container timing only; nothing is decoded.
pub fn probe_packet_pts(path: &Path) -> Result<Vec<f64>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .context("failed to run ffprobe for packet timestamps")?;
    if !output.status.success() {
        bail!("ffprobe could not read packet timestamps");
    }
    let mut pts: Vec<f64> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect();
    pts.sort_by(|a, b| a.total_cmp(b));
    Ok(pts)
}

#[cfg(test)]
mod tests {
    use super::display_dimensions;

    #[test]
    fn rotation_swaps_dimensions_for_quarter_turns() {
        assert_eq!(display_dimensions(768, 576, -90.0), (576, 768));
        assert_eq!(display_dimensions(768, 576, 90.0), (576, 768));
        assert_eq!(display_dimensions(768, 576, 270.0), (576, 768));
        assert_eq!(display_dimensions(768, 576, 180.0), (768, 576));
        assert_eq!(display_dimensions(768, 576, 0.0), (768, 576));
    }
}
