use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::checks::{TimeRange, Verdict, VideoAnalysis};

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Per-video output folder names, using the same sanitising and de-duplication as
/// [`write_reports_with`], so every report type lands in the same folder for a given video.
pub fn episode_dir_names(analyses: &[VideoAnalysis]) -> Vec<String> {
    let mut used_stems: HashMap<String, usize> = HashMap::new();
    analyses
        .iter()
        .map(|analysis| {
            let base_stem = Path::new(&analysis.file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("video")
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect::<String>();
            let count = used_stems.entry(base_stem.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                base_stem
            } else {
                format!("{base_stem}_{count}")
            }
        })
        .collect()
}

pub fn write_reports(out_dir: &Path, analyses: &[VideoAnalysis], explain: bool) -> Result<()> {
    write_reports_with(out_dir, analyses, explain, false)
}

pub fn write_reports_with(
    out_dir: &Path,
    analyses: &[VideoAnalysis],
    explain: bool,
    evidence: bool,
) -> Result<()> {
    fs::create_dir_all(out_dir)
        .with_context(|| format!("Failed to create output directory: {}", out_dir.display()))?;

    let mut used_stems: HashMap<String, usize> = HashMap::new();
    let mut evidence_sections = String::new();
    for analysis in analyses {
        let base_stem = Path::new(&analysis.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();

        let count = used_stems.entry(base_stem.clone()).or_insert(0);
        *count += 1;
        let dir_name = if *count == 1 {
            base_stem
        } else {
            format!("{base_stem}_{count}")
        };

        let video_dir = out_dir.join(&dir_name);
        fs::create_dir_all(&video_dir)?;
        if evidence {
            let frames = crate::evidence::extract(analysis, &video_dir.join("evidence"));
            evidence_sections.push_str(&render_evidence(analysis, &dir_name, &frames));
        }
        let json_path = video_dir.join("report.json");
        let json = serde_json::to_string_pretty(analysis)?;
        fs::write(&json_path, &json)
            .with_context(|| format!("Failed to write {}", json_path.display()))?;

        if analyses.len() == 1 {
            let root_json = out_dir.join("report.json");
            fs::write(&root_json, &json)
                .with_context(|| format!("Failed to write {}", root_json.display()))?;
        }

        if explain {
            let csv = render_explain_csv(analysis);
            let csv_path = video_dir.join("explain.csv");
            fs::write(&csv_path, &csv)
                .with_context(|| format!("Failed to write {}", csv_path.display()))?;
            if analyses.len() == 1 {
                let root_csv = out_dir.join("explain.csv");
                fs::write(&root_csv, &csv)
                    .with_context(|| format!("Failed to write {}", root_csv.display()))?;
            }
        }
    }

    let html_path = out_dir.join("report.html");
    let html = render_html(analyses, &evidence_sections);
    fs::write(&html_path, html)
        .with_context(|| format!("Failed to write {}", html_path.display()))?;

    Ok(())
}

fn render_explain_csv(a: &VideoAnalysis) -> String {
    let mut out = String::from(
        "time,mean_brightness,normalized_laplacian_var,overall_mad,camera_mad,flags\n",
    );
    for row in &a.explain_frames {
        out.push_str(&format!(
            "{:.2},{:.2},{:.2},{:.2},{:.2},{}\n",
            row.time_secs,
            row.mean_brightness,
            row.normalized_laplacian_var,
            row.overall_mad,
            row.camera_mad,
            row.flags_string()
        ));
    }
    out
}

fn render_evidence(
    a: &VideoAnalysis,
    dir_name: &str,
    frames: &[crate::evidence::EvidenceFrame],
) -> String {
    if frames.is_empty() {
        return String::new();
    }
    let mut figs = String::new();
    for f in frames {
        figs.push_str(&format!(
            "<figure><img loading=\"lazy\" src=\"{}/evidence/{}\" alt=\"{}\"><figcaption>{} @ {:.1}s</figcaption></figure>",
            escape_html(dir_name),
            escape_html(&f.file),
            escape_html(f.check),
            escape_html(f.check),
            f.time_secs
        ));
    }
    format!(
        "<details class=\"ev\"><summary>{}: {}</summary><div class=\"thumbs\">{figs}</div></details>\n",
        escape_html(&a.file),
        escape_html(&a.reason)
    )
}

fn render_timeline(a: &VideoAnalysis) -> String {
    let dur = a.duration_secs.max(0.001);
    let mut bars = String::new();

    let layers: &[(&[TimeRange], &str, &str)] = &[
        (&a.checks.blur, "#e67e22", "Blur"),
        (&a.checks.darkness, "#2c3e50", "Dark"),
        (&a.checks.overexposure, "#f1c40f", "Overexposed"),
        (&a.checks.shake, "#e74c3c", "Shake"),
        (&a.checks.idle, "#95a5a6", "Idle"),
        (&a.checks.corruption, "#8e44ad", "Corrupt"),
    ];

    for &(ranges, color, label) in layers {
        for r in ranges {
            let left = (r.start_secs / dur * 100.0).clamp(0.0, 100.0);
            let width = ((r.end_secs - r.start_secs) / dur * 100.0).clamp(0.5, 100.0 - left);
            bars.push_str(&format!(
                "<div class=\"seg\" style=\"left:{left:.2}%;width:{width:.2}%;background:{color}\" title=\"{label}: {:.2}s-{:.2}s\"></div>",
                r.start_secs, r.end_secs
            ));
        }
    }

    format!("<div class=\"timeline\">{bars}</div>")
}

fn render_html(analyses: &[VideoAnalysis], evidence_sections: &str) -> String {
    let mut rows = String::new();
    // Review queue order: highest triage priority first, then by file name.
    let mut ordered: Vec<&VideoAnalysis> = analyses.iter().collect();
    ordered.sort_by(|x, y| {
        y.priority
            .cmp(&x.priority)
            .then_with(|| x.file.cmp(&y.file))
    });
    for a in ordered {
        let verdict_str = match a.verdict {
            Verdict::Pass => "PASS",
            Verdict::Review => "REVIEW",
            Verdict::Fail => "FAIL",
        };
        let verdict_class = verdict_str.to_lowercase();
        let usable_pct = if a.duration_secs > 0.0 {
            (a.usable_seconds / a.duration_secs) * 100.0
        } else {
            0.0
        };
        let source_text = match (a.source_width, a.source_height, a.source_fps) {
            (Some(w), Some(h), Some(f)) => match &a.timing {
                Some(t) if t.variable_cadence => format!(
                    "{w}x{h} @ {f:.1} fps nominal, {:.1} avg (variable cadence: check timestamps)",
                    t.avg_fps
                ),
                _ => format!("{w}x{h} @ {f:.1} fps"),
            },
            (Some(w), Some(h), None) => format!("{w}x{h}"),
            _ => String::from("-"),
        };
        let dup_text = if a.duplicate_of.is_empty() {
            String::from("-")
        } else {
            escape_html(&a.duplicate_of.join(", "))
        };

        rows.push_str(&format!(
            "<tr>
  <td>{}</td>
  <td data-val=\"{:.2}\">{:.2}s</td>
  <td>{}</td>
  <td data-val=\"{:.2}\">{:.2}s ({:.0}%)</td>
  <td><span class=\"badge {verdict_class}\">{verdict_str}</span> <span class=\"prio\" title=\"Review priority (0-100)\">{}</span></td>
  <td>{}</td>
  <td>{}</td>
  <td>{}</td>
</tr>\n",
            escape_html(&a.file),
            a.duration_secs,
            a.duration_secs,
            escape_html(&source_text),
            a.usable_seconds,
            a.usable_seconds,
            usable_pct,
            a.priority,
            dup_text,
            render_timeline(a),
            escape_html(&a.reason),
        ));
    }

    let evidence_html = if evidence_sections.is_empty() {
        String::new()
    } else {
        format!("<h2>Evidence frames</h2>\n<p>Thumbnails of flagged time ranges, so you can see why a clip was flagged. Rows above are ordered by review priority.</p>\n{evidence_sections}")
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>HandCheck Report</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; margin: 24px; color: #1a1a1a; background: #fafafa; }}
  h1 {{ margin-bottom: 8px; }}
  .legend {{ font-size: 13px; margin-bottom: 16px; display: flex; gap: 12px; flex-wrap: wrap; }}
  .dot {{ display: inline-block; width: 10px; height: 10px; border-radius: 2px; margin-right: 4px; }}
  table {{ width: 100%; border-collapse: collapse; background: #fff; box-shadow: 0 1px 3px rgba(0,0,0,0.08); }}
  th, td {{ padding: 10px 12px; border-bottom: 1px solid #e5e5e5; text-align: left; font-size: 14px; }}
  th {{ background: #f2f2f2; cursor: pointer; user-select: none; }}
  th:hover {{ background: #e8e8e8; }}
  .badge {{ padding: 2px 8px; border-radius: 4px; font-weight: 600; font-size: 12px; color: #fff; }}
  .pass {{ background: #27ae60; }}
  .review {{ background: #d35400; }}
  .fail {{ background: #c0392b; }}
  .timeline {{ position: relative; width: 200px; height: 14px; background: #dff0d8; border-radius: 3px; overflow: hidden; }}
  .seg {{ position: absolute; top: 0; bottom: 0; opacity: 0.9; }}
  .prio {{ color: #777; font-size: 12px; margin-left: 4px; }}
  details.ev {{ margin: 10px 0; }}
  details.ev summary {{ cursor: pointer; font-weight: 600; }}
  .thumbs {{ display: flex; flex-wrap: wrap; gap: 8px; margin: 8px 0; }}
  .thumbs figure {{ margin: 0; }}
  .thumbs img {{ display: block; width: 240px; border: 1px solid #ccc; border-radius: 3px; }}
  .thumbs figcaption {{ font-size: 12px; color: #555; }}
</style>
</head>
<body>
<h1>HandCheck Video Quality Report</h1>
<div class="legend">
  <span><span class="dot" style="background:#dff0d8;border:1px solid #bbb"></span>Usable</span>
  <span><span class="dot" style="background:#e67e22"></span>Blur</span>
  <span><span class="dot" style="background:#2c3e50"></span>Dark</span>
  <span><span class="dot" style="background:#f1c40f"></span>Overexposed</span>
  <span><span class="dot" style="background:#e74c3c"></span>Shake</span>
  <span><span class="dot" style="background:#95a5a6"></span>Idle</span>
  <span><span class="dot" style="background:#8e44ad"></span>Corrupt</span>
</div>
<table id="reportTable">
<thead>
<tr>
  <th onclick="sortTable(0)">File</th>
  <th onclick="sortTable(1, true)">Duration</th>
  <th onclick="sortTable(2)">Source</th>
  <th onclick="sortTable(3, true)">Usable</th>
  <th onclick="sortTable(4)">Verdict</th>
  <th onclick="sortTable(5)">Duplicates</th>
  <th>Timeline</th>
  <th onclick="sortTable(7)">Reason</th>
</tr>
</thead>
<tbody>
{rows}</tbody>
</table>
{evidence_html}<script>
let sortDir = {{}};
function sortTable(col, numeric) {{
  const table = document.getElementById("reportTable");
  const tbody = table.tBodies[0];
  const rows = Array.from(tbody.rows);
  const asc = !sortDir[col];
  sortDir[col] = asc;
  rows.sort((a, b) => {{
    const ca = a.cells[col];
    const cb = b.cells[col];
    if (numeric) {{
      const va = parseFloat(ca.dataset.val || ca.textContent) || 0;
      const vb = parseFloat(cb.dataset.val || cb.textContent) || 0;
      return asc ? va - vb : vb - va;
    }}
    return asc
      ? ca.textContent.localeCompare(cb.textContent)
      : cb.textContent.localeCompare(ca.textContent);
  }});
  rows.forEach(r => tbody.appendChild(r));
}}
</script>
</body>
</html>
"#
    )
}
