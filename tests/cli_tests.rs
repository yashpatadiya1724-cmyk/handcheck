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
