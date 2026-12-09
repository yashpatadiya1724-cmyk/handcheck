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

// ---- gate command -------------------------------------------------------------------------

fn read_gate_json(path: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("gate.json is valid JSON")
}

fn reason_codes(v: &serde_json::Value, severity: &str) -> Vec<String> {
    v["reasons"]
        .as_array()
        .expect("reasons array")
        .iter()
        .filter(|r| r["severity"] == severity)
        .map(|r| r["code"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn cli_gate_accepts_clean_and_rejects_dark() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_basic");
    let clean = dir.join("clean.mp4");
    let dark = dir.join("dark.mp4");
    gen_moving(&clean, "320x240");
    gen_black(&dark);

    let out_ok = dir.join("out_ok");
    let ok = run(&[
        "gate",
        clean.to_str().unwrap(),
        "--out",
        out_ok.to_str().unwrap(),
    ]);
    assert_eq!(ok.status.code(), Some(0), "clean episode must exit 0");
    let v = read_gate_json(&out_ok.join("gate.json"));
    assert_eq!(v["verdict"], "ACCEPT");
    assert!(reason_codes(&v, "reject").is_empty());
    assert!(String::from_utf8_lossy(&ok.stdout).contains("[ACCEPT]"));

    let out_bad = dir.join("out_bad");
    let bad = run(&[
        "gate",
        dark.to_str().unwrap(),
        "--out",
        out_bad.to_str().unwrap(),
    ]);
    assert_eq!(bad.status.code(), Some(2), "dark episode must exit 2");
    let v = read_gate_json(&out_bad.join("gate.json"));
    assert_eq!(v["verdict"], "REJECT");
    assert!(reason_codes(&v, "reject").contains(&"DARK".to_string()));
    let first = &v["reasons"][0];
    assert!(first["start_secs"].is_number() && first["end_secs"].is_number());
    assert!(out_bad.join("gate_summary.json").exists());
    // The gate must not write the normal check reports.
    assert!(!out_bad.join("report.html").exists());
}

#[test]
fn cli_gate_folder_writes_one_json_per_episode_and_exits_2_if_any_reject() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_folder");
    let eps = dir.join("eps");
    fs::create_dir_all(&eps).unwrap();
    gen_moving(&eps.join("good.mp4"), "320x240");
    gen_black(&eps.join("bad.mp4"));

    let out = dir.join("out");
    let res = run(&[
        "gate",
        eps.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(2));
    assert_eq!(
        read_gate_json(&out.join("good").join("gate.json"))["verdict"],
        "ACCEPT"
    );
    assert_eq!(
        read_gate_json(&out.join("bad").join("gate.json"))["verdict"],
        "REJECT"
    );
    let summary = read_gate_json(&out.join("gate_summary.json"));
    assert_eq!(summary.as_array().unwrap().len(), 2);
}

#[test]
fn cli_gate_config_controls_which_codes_reject() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_config");
    let dark = dir.join("dark.mp4");
    gen_black(&dark);
    let cfg = dir.join("cfg.toml");
    fs::write(&cfg, "[gate]\nreject_on = []\n").unwrap();

    let out = dir.join("out");
    let res = run(&[
        "gate",
        dark.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--config",
        cfg.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0), "nothing configured to reject");
    let v = read_gate_json(&out.join("gate.json"));
    assert_eq!(v["verdict"], "ACCEPT");
    assert!(reason_codes(&v, "warn").contains(&"DARK".to_string()));
}

#[test]
fn cli_gate_rejects_unknown_reason_code_in_config() {
    let dir = work_dir("gate_badcfg");
    let cfg = dir.join("cfg.toml");
    fs::write(&cfg, "[gate]\nreject_on = [\"DRAK\"]\n").unwrap();
    let res = run(&[
        "gate",
        dir.join("nope.mp4").to_str().unwrap(),
        "--config",
        cfg.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&res.stderr).contains("DRAK"));
}

#[test]
fn cli_gate_flags_format_mismatch_in_lerobot_folder() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_lerobot");
    let cam = dir.join("ds/videos/chunk-000/observation.images.top");
    fs::create_dir_all(&cam).unwrap();
    fs::create_dir_all(dir.join("ds/meta")).unwrap();
    fs::write(dir.join("ds/meta/info.json"), "{}").unwrap();
    gen_moving(&cam.join("ep0.mp4"), "320x240");
    gen_moving(&cam.join("ep1.mp4"), "320x240");
    gen_moving(&cam.join("ep2.mp4"), "160x120");

    let out = dir.join("out");
    let res = run(&[
        "gate",
        dir.join("ds").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(2));
    let v = read_gate_json(&out.join("ep2").join("gate.json"));
    assert_eq!(v["verdict"], "REJECT");
    assert!(reason_codes(&v, "reject").contains(&"FORMAT_MISMATCH".to_string()));
    assert_eq!(
        read_gate_json(&out.join("ep0").join("gate.json"))["verdict"],
        "ACCEPT"
    );
}

fn gen_moving_secs(path: &Path, size: &str, secs: u32) {
    let src = format!("testsrc2=size={size}:rate=15:duration={secs}");
    let p = path.to_str().unwrap();
    assert!(
        ffmpeg_ok(&["-f", "lavfi", "-i", &src, "-pix_fmt", "yuv420p", p]),
        "failed to generate {p}"
    );
}

#[test]
fn cli_gate_rejects_dropped_frames_and_accepts_even_clip() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_dropped");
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
    // Remove two consecutive frames out of every ten: each gap is three frame intervals.
    assert!(ffmpeg_ok(&[
        "-f",
        "lavfi",
        "-i",
        src,
        "-vf",
        "select=not(between(mod(n\\,10)\\,3\\,4))",
        "-fps_mode",
        "vfr",
        "-bf",
        "0",
        "-pix_fmt",
        "yuv420p",
        drop.to_str().unwrap()
    ]));

    let out_even = dir.join("out_even");
    let ok = run(&[
        "gate",
        even.to_str().unwrap(),
        "--out",
        out_even.to_str().unwrap(),
    ]);
    assert_eq!(ok.status.code(), Some(0), "even clip must be accepted");
    assert!(reason_codes(&read_gate_json(&out_even.join("gate.json")), "reject").is_empty());

    let out_drop = dir.join("out_drop");
    let bad = run(&[
        "gate",
        drop.to_str().unwrap(),
        "--out",
        out_drop.to_str().unwrap(),
    ]);
    assert_eq!(
        bad.status.code(),
        Some(2),
        "clip with gaps must be rejected"
    );
    let v = read_gate_json(&out_drop.join("gate.json"));
    assert!(reason_codes(&v, "reject").contains(&"DROPPED_FRAMES".to_string()));
    let gap = v["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "DROPPED_FRAMES")
        .unwrap();
    assert!(gap["end_secs"].as_f64().unwrap() > gap["start_secs"].as_f64().unwrap());
}

#[test]
fn cli_gate_flags_desync_between_cameras_of_one_episode() {
    if !have_ffmpeg() {
        return;
    }
    let dir = work_dir("gate_desync");
    let top = dir.join("ds/videos/chunk-000/observation.images.top");
    let wrist = dir.join("ds/videos/chunk-000/observation.images.wrist");
    fs::create_dir_all(&top).unwrap();
    fs::create_dir_all(&wrist).unwrap();
    fs::create_dir_all(dir.join("ds/meta")).unwrap();
    fs::write(dir.join("ds/meta/info.json"), "{}").unwrap();
    // Episode 0: wrist camera is 1s shorter. Episode 1: both cameras are 3s.
    gen_moving_secs(&top.join("episode_000000.mp4"), "320x240", 3);
    gen_moving_secs(&wrist.join("episode_000000.mp4"), "320x240", 2);
    gen_moving_secs(&top.join("episode_000001.mp4"), "320x240", 3);
    gen_moving_secs(&wrist.join("episode_000001.mp4"), "320x240", 3);

    let out = dir.join("out");
    let res = run(&[
        "gate",
        dir.join("ds").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(2));
    let summary = read_gate_json(&out.join("gate_summary.json"));
    let rows = summary.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let desynced: Vec<&str> = rows
        .iter()
        .filter(|r| {
            r["reject_codes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "STREAM_DESYNC")
        })
        .map(|r| r["episode"].as_str().unwrap())
        .collect();
    assert_eq!(
        desynced.len(),
        2,
        "only episode 0 is desynced: {desynced:?}"
    );
    assert!(desynced.iter().all(|e| e.contains("episode_000000")));
    let ok: Vec<_> = rows.iter().filter(|r| r["verdict"] == "ACCEPT").collect();
    assert_eq!(ok.len(), 2);
}
