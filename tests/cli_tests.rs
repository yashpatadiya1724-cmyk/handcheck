//! End-to-end tests that drive the real `handcheck` binary on tiny generated clips.
//! They skip (with a message) when ffmpeg/ffprobe are not installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use handcheck::ffmpeg::check_tools;

fn work_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli_{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create work dir");
    dir
}

fn ffmpeg_ok(args: &[&str]) -> bool {
    Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y"])
        .args(args)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn gen_moving(path: &Path, size: &str) {
    let src = format!("testsrc2=size={size}:rate=15:duration=3");
    let p = path.to_str().unwrap();
    assert!(
        ffmpeg_ok(&["-f", "lavfi", "-i", &src, "-pix_fmt", "yuv420p", p]),
        "failed to generate {p}"
    );
}

fn gen_black(path: &Path) {
    let p = path.to_str().unwrap();
    assert!(
        ffmpeg_ok(&[
            "-f",
            "lavfi",
            "-i",
            "color=c=black:size=320x240:rate=15:duration=3",
            "-pix_fmt",
            "yuv420p",
            p
        ]),
        "failed to generate {p}"
    );
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_handcheck"))
        .args(args)
        .output()
        .expect("run handcheck")
}

fn have_ffmpeg() -> bool {
    if check_tools().is_err() {
        eprintln!("SKIPPING cli test: ffmpeg/ffprobe not found on PATH.");
        return false;
    }
    true
}

#[test]
fn cli_strict_exit_codes() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("strict");
    let clean = dir.join("clean.mp4");
    let dark = dir.join("dark.mp4");
    gen_moving(&clean, "320x240");
    gen_black(&dark);

    let out = dir.join("out");
    let ok = run(&[
        "check",
        clean.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--strict",
    ]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "clean clip must exit 0 with --strict"
    );

    let bad = run(&[
        "check",
        dark.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--strict",
    ]);
    assert_eq!(
        bad.status.code(),
        Some(2),
        "dark clip must exit 2 with --strict"
    );

    let lax = run(&[
        "check",
        dark.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(
        lax.status.code(),
        Some(0),
        "without --strict the exit code stays 0"
    );
}

#[test]
fn cli_lerobot_flags_resolution_mismatch() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("lerobot");
    let cam = dir.join("ds/videos/chunk-000/observation.images.top");
    fs::create_dir_all(&cam).unwrap();
    fs::create_dir_all(dir.join("ds/meta")).unwrap();
    fs::write(dir.join("ds/meta/info.json"), "{}").unwrap();
    gen_moving(&cam.join("ep0.mp4"), "320x240");
    gen_moving(&cam.join("ep1.mp4"), "320x240");
    gen_moving(&cam.join("ep2.mp4"), "160x120");

    let out = dir.join("out");
    // No --lerobot flag: meta/info.json must auto-enable the check.
    let res = run(&[
        "check",
        dir.join("ds").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&res.stdout);
    assert!(
        stdout.contains("resolution 160x120 != expected 320x240"),
        "expected a stream mismatch for ep2, got:\n{stdout}"
    );
    let ep0_line = stdout.lines().find(|l| l.contains("ep0.mp4")).unwrap();
    assert!(
        !ep0_line.contains("Stream mismatch"),
        "ep0 is the reference: {ep0_line}"
    );
}

#[test]
fn cli_rotated_video_reports_display_dimensions() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("rotation");
    let flat = dir.join("flat.mp4");
    let rotated = dir.join("rotated.mp4");
    gen_moving(&flat, "320x240");
    let ok = ffmpeg_ok(&[
        "-display_rotation",
        "90",
        "-i",
        flat.to_str().unwrap(),
        "-c",
        "copy",
        rotated.to_str().unwrap(),
    ]);
    if !ok {
        eprintln!("SKIPPING rotation test: this ffmpeg cannot set -display_rotation.");
        return;
    }

    let out = dir.join("out");
    let res = run(&[
        "check",
        rotated.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0));
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(out.join("report.json")).expect("report.json")).unwrap();
    assert_eq!(
        json["source_width"], 240,
        "width must be the displayed (rotated) width"
    );
    assert_eq!(
        json["source_height"], 320,
        "height must be the displayed (rotated) height"
    );
}

fn gen_green_tail(path: &Path) {
    let p = path.to_str().unwrap();
    assert!(
        ffmpeg_ok(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=15:duration=4",
            "-f",
            "lavfi",
            "-i",
            "color=c=0x008700:size=320x240:rate=15:duration=3",
            "-filter_complex",
            "[0][1]concat=n=2:v=1:a=0",
            "-pix_fmt",
            "yuv420p",
            p
        ]),
        "failed to generate {p}"
    );
}

fn load_report(out: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(out.join("report.json")).expect("report.json")).unwrap()
}

#[test]
fn cli_flags_green_tail_as_corruption_with_evidence_only_on_request() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("green");
    let clip = dir.join("green_tail.mp4");
    gen_green_tail(&clip);

    // Default run: corruption is detected, but no frames are written to disk.
    let out = dir.join("out_default");
    let res = run(&[
        "check",
        clip.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0));
    let json = load_report(&out);
    let ranges = json["checks"]["corruption"]
        .as_array()
        .expect("corruption array");
    assert_eq!(ranges.len(), 1, "one corrupted range expected: {json}");
    let start = ranges[0]["start_secs"].as_f64().unwrap();
    assert!(
        (3.5..=4.5).contains(&start),
        "corruption should start near 4s, got {start}"
    );
    assert_ne!(json["verdict"], "PASS");
    assert!(
        json["priority"].as_u64().unwrap() > 0,
        "flagged clip needs a priority"
    );
    assert!(
        !out.join("green_tail").join("evidence").exists(),
        "no evidence frames without --evidence"
    );

    // With --evidence: thumbnails exist and the HTML links them.
    let out2 = dir.join("out_evidence");
    run(&[
        "check",
        clip.to_str().unwrap(),
        "--out",
        out2.to_str().unwrap(),
        "--evidence",
    ]);
    let ev = out2.join("green_tail").join("evidence");
    let jpgs = fs::read_dir(&ev).expect("evidence dir").count();
    assert!(jpgs >= 1, "expected at least one evidence thumbnail");
    let html = fs::read_to_string(out2.join("report.html")).unwrap();
    assert!(html.contains("evidence/") && html.contains(".jpg"));
}

#[test]
fn cli_flags_truncated_file_tail() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("truncated");
    let full = dir.join("full.mp4");
    let src = "testsrc2=size=320x240:rate=15:duration=10";
    assert!(ffmpeg_ok(&[
        "-f",
        "lavfi",
        "-i",
        src,
        "-pix_fmt",
        "yuv420p",
        // moov atom first, so a byte-truncated file still has its index.
        "-movflags",
        "+faststart",
        full.to_str().unwrap()
    ]));
    let bytes = fs::read(&full).unwrap();
    let cut = dir.join("cut.mp4");
    fs::write(&cut, &bytes[..bytes.len() * 55 / 100]).unwrap();

    let out = dir.join("out");
    run(&[
        "check",
        cut.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let json = load_report(&out);
    let ranges = json["checks"]["corruption"].as_array().unwrap();
    assert!(!ranges.is_empty(), "truncated tail must be flagged: {json}");
    assert!(ranges[0]["end_secs"].as_f64().unwrap() > 9.0);
}

#[test]
fn cli_clean_clip_has_no_corruption_and_zero_priority() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("cleanprio");
    let clip = dir.join("clean.mp4");
    gen_moving(&clip, "320x240");
    let out = dir.join("out");
    run(&[
        "check",
        clip.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let json = load_report(&out);
    assert!(json["checks"]["corruption"].as_array().unwrap().is_empty());
    assert_eq!(json["priority"], 0);
}

#[test]
fn cli_reports_variable_cadence_when_frames_are_dropped() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("cadence");
    let even = dir.join("even.mp4");
    let drop = dir.join("dropped.mp4");
    let src = "testsrc2=size=160x90:rate=30:duration=3";
    assert!(ffmpeg_ok(&[
        "-f",
        "lavfi",
        "-i",
        src,
        "-pix_fmt",
        "yuv420p",
        even.to_str().unwrap()
    ]));
    assert!(ffmpeg_ok(&[
        "-f",
        "lavfi",
        "-i",
        src,
        "-vf",
        "select=not(eq(mod(n\\,5)\\,2))",
        "-fps_mode",
        "vfr",
        "-bf",
        "0",
        "-pix_fmt",
        "yuv420p",
        drop.to_str().unwrap()
    ]));
    for (clip, expect_variable) in [(&even, false), (&drop, true)] {
        let out = dir.join(format!("out_{expect_variable}"));
        run(&[
            "check",
            clip.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        let json = load_report(&out);
        assert_eq!(
            json["timing"]["variable_cadence"],
            expect_variable,
            "{}: {json}",
            clip.display()
        );
    }
}
