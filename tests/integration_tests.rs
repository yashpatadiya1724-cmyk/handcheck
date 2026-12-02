use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use handcheck::checks::{Verdict, VideoAnalysis};
use handcheck::config::Config;
use handcheck::ffmpeg::check_tools;
use handcheck::{analyze_single_file, run_check, run_check_full};

#[derive(Debug, Deserialize)]
struct ExpectedCase {
    #[serde(default)]
    verdict: Option<Verdict>,
    expect_blur: bool,
    expect_darkness: bool,
    expect_overexposure: bool,
    expect_shake: bool,
    expect_idle: bool,
    expect_duplicate_of: Vec<String>,
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn load_cfg() -> Config {
    Config::load(Some(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("config.toml"),
    ))
    .expect("load config.toml")
}

fn run_ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(args)
        .status()
        .expect("invoke ffmpeg");
    assert!(status.success(), "ffmpeg failed with status {status}");
}

static FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Ensure main fixtures exist (auto-generates via ffmpeg on clean clone; skips if ffmpeg missing).
fn ensure_main_fixtures_or_skip() -> bool {
    if check_tools().is_err() {
        eprintln!("SKIPPING integration test: ffmpeg/ffprobe not found on PATH.");
        return false;
    }

    let _guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = fixtures_dir();
    let expected_path = dir.join("expected.json");
    if expected_path.exists() {
        return true;
    }

    // Try bash scripts/make_test_videos.sh if bash is available, else generate directly via ffmpeg.
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("scripts").join("make_test_videos.sh");
    if let Ok(status) = Command::new("bash")
        .arg(&script)
        .arg(&dir)
        .current_dir(manifest_dir)
        .status()
    {
        if status.success() && expected_path.exists() {
            return true;
        }
    }

    std::fs::create_dir_all(&dir).expect("create fixtures dir");
    let clean = dir.join("clean.mp4");
    let clean_s = clean.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=15:duration=5",
        "-vf",
        "scroll=horizontal=0.005:vertical=0",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &clean_s,
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_s,
        "-vf",
        "gblur=sigma=8",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &dir.join("blurred.mp4").to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_s,
        "-vf",
        "eq=brightness=-0.45:contrast=0.45",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &dir.join("darkened.mp4").to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_s,
        "-vf",
        "eq=brightness=0.50:contrast=0.45",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &dir.join("overexposed.mp4").to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_s,
        "-vf",
        "crop=520:280:60+55*sin(n*1.05):40+35*cos(n*1.15)",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &dir.join("shaky.mp4").to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-t",
        "1",
        "-i",
        &clean_s,
        "-vf",
        "tpad=stop_mode=clone:stop_duration=4",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &dir.join("frozen.mp4").to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_s,
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "26",
        &dir.join("duplicate.mp4").to_string_lossy(),
    ]);
    let expected_json = r#"{
  "clean.mp4": {
    "verdict": "PASS",
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "blurred.mp4": {
    "expect_blur": true,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "darkened.mp4": {
    "expect_blur": false,
    "expect_darkness": true,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "overexposed.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": true,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "shaky.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": true,
    "expect_idle": false,
    "expect_duplicate_of": []
  },
  "frozen.mp4": {
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": true,
    "expect_duplicate_of": []
  },
  "duplicate.mp4": {
    "verdict": "REVIEW",
    "expect_blur": false,
    "expect_darkness": false,
    "expect_overexposure": false,
    "expect_shake": false,
    "expect_idle": false,
    "expect_duplicate_of": ["clean.mp4"]
  }
}"#;
    std::fs::write(&expected_path, expected_json).expect("write expected.json");
    true
}

#[test]
fn integration_synthetic_cases() {
    if !ensure_main_fixtures_or_skip() {
        return;
    }

    let dir = fixtures_dir();
    let raw_expected =
        std::fs::read_to_string(dir.join("expected.json")).expect("read expected.json");
    let expected: HashMap<String, ExpectedCase> =
        serde_json::from_str(&raw_expected).expect("parse expected.json");
    let cfg = load_cfg();

    let out_dir = std::env::temp_dir().join("handcheck_integration_report");
    let _ = std::fs::remove_dir_all(&out_dir);

    let analyses = run_check_full(&dir, &out_dir, &cfg, false, true, true, false)
        .expect("run_check_full on fixtures");
    let by_file: HashMap<String, &VideoAnalysis> =
        analyses.iter().map(|a| (a.file.clone(), a)).collect();

    for (file, exp) in &expected {
        let a = by_file
            .get(file)
            .unwrap_or_else(|| panic!("Missing analysis for {file}"));

        if let Some(want_verdict) = &exp.verdict {
            assert_eq!(
                &a.verdict, want_verdict,
                "{file}: verdict mismatch (reason: {})",
                a.reason
            );
        }
        assert_eq!(
            !a.checks.blur.is_empty(),
            exp.expect_blur,
            "{file}: blur mismatch (ranges: {:?})",
            a.checks.blur
        );
        assert_eq!(
            !a.checks.darkness.is_empty(),
            exp.expect_darkness,
            "{file}: darkness mismatch (ranges: {:?})",
            a.checks.darkness
        );
        assert_eq!(
            !a.checks.overexposure.is_empty(),
            exp.expect_overexposure,
            "{file}: overexposure mismatch (ranges: {:?})",
            a.checks.overexposure
        );
        assert_eq!(
            !a.checks.shake.is_empty(),
            exp.expect_shake,
            "{file}: shake mismatch (ranges: {:?})",
            a.checks.shake
        );
        assert_eq!(
            !a.checks.idle.is_empty(),
            exp.expect_idle,
            "{file}: idle mismatch (ranges: {:?})",
            a.checks.idle
        );
        assert_eq!(
            a.duplicate_of, exp.expect_duplicate_of,
            "{file}: duplicate_of mismatch"
        );
    }

    // Explicitly verify fully shaky 5s video has < 1.0s usable, and smooth pan (clean.mp4) has 5.0s usable.
    let shaky = by_file["shaky.mp4"];
    assert!(
        shaky.usable_seconds < 1.0,
        "shaky.mp4 should have < 1.0s usable, got {:.2}s (ranges: {:?})",
        shaky.usable_seconds,
        shaky.checks.shake
    );
    assert_eq!(by_file["clean.mp4"].usable_seconds, 5.0);

    assert!(out_dir.join("report.html").exists(), "report.html missing");
    assert!(
        out_dir.join("clean").join("report.json").exists(),
        "clean/report.json missing"
    );
    let _ = std::fs::remove_dir_all(&out_dir);
}

#[test]
fn integration_same_layout_not_duplicate_and_mild_blur() {
    if !ensure_main_fixtures_or_skip() {
        return;
    }

    let work = std::env::temp_dir().join("handcheck_dup_edge_cases");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();

    // Two different videos sharing the exact same 640x360 bordered layout must NOT be duplicates.
    let layout_a = work.join("a_layout.mp4");
    let layout_b = work.join("b_layout.mp4");
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "life=size=640x360:rate=15:ratio=0.3",
        "-t",
        "5",
        "-vf",
        "drawbox=x=0:y=0:w=640:h=40:color=white:t=fill",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &layout_a.to_string_lossy(),
    ]);
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "mandelbrot=size=640x360:rate=15",
        "-t",
        "5",
        "-vf",
        "drawbox=x=0:y=0:w=640:h=40:color=white:t=fill",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &layout_b.to_string_lossy(),
    ]);

    // Copy clean.mp4 as 00_clean.mp4 and create mildly blurred copy (sigma=2).
    let clean_src = fixtures_dir().join("clean.mp4");
    let clean_copy = work.join("00_clean.mp4");
    std::fs::copy(&clean_src, &clean_copy).unwrap();
    let mild_blur = work.join("01_mild_blur.mp4");
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-i",
        &clean_copy.to_string_lossy(),
        "-vf",
        "gblur=sigma=2",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &mild_blur.to_string_lossy(),
    ]);

    let cfg = load_cfg();
    let out_dir = work.join("report");
    let analyses = run_check_full(&work, &out_dir, &cfg, false, true, false, false)
        .expect("run_check_full on dup edge cases");
    let by_file: HashMap<String, &VideoAnalysis> =
        analyses.iter().map(|a| (a.file.clone(), a)).collect();

    assert!(
        by_file["a_layout.mp4"].duplicate_of.is_empty()
            && by_file["b_layout.mp4"].duplicate_of.is_empty(),
        "Different content with same layout should NOT be flagged as duplicates: a={:?}, b={:?}",
        by_file["a_layout.mp4"].duplicate_of,
        by_file["b_layout.mp4"].duplicate_of
    );

    // Mild blur (sigma=2) blurs fine detail below min_sharpness_ratio=0.50, so it is NOT treated
    // as an identical duplicate of 00_clean.mp4, while still being evaluated on its own quality.
    println!(
        "01_mild_blur.mp4 -> verdict={:?}, blur={:?}, duplicate_of={:?}",
        by_file["01_mild_blur.mp4"].verdict,
        by_file["01_mild_blur.mp4"].checks.blur,
        by_file["01_mild_blur.mp4"].duplicate_of
    );
    assert!(by_file["01_mild_blur.mp4"].duplicate_of.is_empty());

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn integration_diverse_lavfi_sources() {
    if check_tools().is_err() {
        eprintln!("SKIPPING integration_diverse_lavfi_sources: ffmpeg/ffprobe not found.");
        return;
    }

    let work = std::env::temp_dir().join("handcheck_diverse_lavfi");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();

    // 1. Conway's Game of Life (crisp evolving binary cells)
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "life=size=640x360:rate=15:ratio=0.3:mold=10",
        "-t",
        "5",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &work.join("life.mp4").to_string_lossy(),
    ]);
    // 2. Mandelbrot fractal zoom (smooth continuous motion)
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "mandelbrot=size=640x360:rate=15",
        "-t",
        "5",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &work.join("mandelbrot.mp4").to_string_lossy(),
    ]);
    // 3. Elementary cellular automaton (high-contrast scrolling pattern)
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "cellauto=size=640x360:rate=15",
        "-t",
        "5",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        "18",
        &work.join("cellauto.mp4").to_string_lossy(),
    ]);

    let cfg = load_cfg();
    let out_dir = work.join("report");
    let analyses = run_check(&work, &out_dir, &cfg).expect("run_check on diverse lavfi");
    for a in &analyses {
        println!(
            "DIVERSE [{:?}] {} -> {:.1}s / {:.1}s usable | {}",
            a.verdict, a.file, a.usable_seconds, a.duration_secs, a.reason
        );
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn integration_ten_minute_real_video_cli() {
    if check_tools().is_err() {
        eprintln!("SKIPPING integration_ten_minute_real_video_cli: ffmpeg/ffprobe not found.");
        return;
    }

    let work = std::env::temp_dir().join("handcheck_ten_min_real");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();

    let video_path = work.join("ten_min.mp4");
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x180:rate=5:duration=600",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        &video_path.to_string_lossy(),
    ]);

    let cfg = load_cfg();
    let analysis = analyze_single_file(&video_path, "ten_min.mp4".to_string(), &cfg)
        .expect("analyze 10-min video");
    assert!((analysis.duration_secs - 600.0).abs() <= 1.0);
    assert_eq!(analysis.frame_signatures.len(), 3000);

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
#[ignore]
fn compare_blur_approaches_real_and_truth() {
    use handcheck::checks::{
        crop_black_borders, merge_flagged_ranges, normalize_contrast, reblur_sharpness_score,
        strong_edge_sharpness,
    };
    use handcheck::ffmpeg::stream_grayscale_frames;

    let base = std::env::var("HANDCHECK_SAMPLES_DIR").unwrap_or_default();
    if base.is_empty() {
        eprintln!(
            "SKIPPING: set HANDCHECK_SAMPLES_DIR to run compare_blur_approaches_real_and_truth."
        );
        return;
    }
    let base_path = PathBuf::from(base);
    let tune_dir = base_path.join("tune");
    let holdout_dir = base_path.join("holdout");
    let truth_dir = base_path.join("truth");
    let groups = [
        ("TUNE", tune_dir.as_path()),
        ("HOLDOUT", holdout_dir.as_path()),
        ("TRUTH", truth_dir.as_path()),
    ];

    for (gname, dir) in groups {
        if !dir.exists() {
            continue;
        }
        println!("\n=== {gname} ===");
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ["mp4", "webm", "ogv"].contains(&ext))
            })
            .collect();
        files.sort();

        for path in files {
            let fname = path.file_name().unwrap().to_string_lossy().into_owned();
            // Skip non-blur variants in TRUTH except steady, blurry_s2, blurry_s6 to keep output concise.
            if gname == "TRUTH"
                && !(fname.ends_with("_steady.mp4")
                    || fname.ends_with("_blurry_s2.mp4")
                    || fname.ends_with("_blurry_s6.mp4"))
            {
                continue;
            }
            let mut reblurs = Vec::new();
            let mut edges = Vec::new();
            let meta = stream_grayscale_frames(&path, 5.0, 320, 960, |frame, w, h| {
                let (c, cw, ch) = crop_black_borders(frame, w as usize, h as usize);
                let mut norm = Vec::new();
                normalize_contrast(&c, &mut norm);
                reblurs.push(reblur_sharpness_score(&norm, cw, ch));
                edges.push(strong_edge_sharpness(&norm, cw, ch));
                Ok(())
            })
            .unwrap();

            let mut r_sorted = reblurs.clone();
            r_sorted.sort_by(|a, b| a.total_cmp(b));
            let r_med = r_sorted[r_sorted.len() / 2];
            let rel_flags: Vec<bool> = reblurs.iter().map(|&v| v < 0.65 * r_med).collect();
            let rel_ranges = merge_flagged_ranges(&rel_flags, 5.0, meta.duration_secs, 0.4);

            let mut e_sorted = edges.clone();
            e_sorted.sort_by(|a, b| a.total_cmp(b));
            let e_p50 = e_sorted[e_sorted.len() / 2];
            let e_p10 = e_sorted[e_sorted.len() / 10];

            println!(
                "{fname:<36} | self_rel(<0.65*med)={} ranges | strong_edge p10={:.1} p50={:.1}",
                rel_ranges.len(),
                e_p10,
                e_p50
            );
        }
    }
}
