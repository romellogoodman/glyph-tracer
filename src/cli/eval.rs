//! `glyph-tracer eval`: both tracers over a corpus, scored against the scans.

use clap::Args;
use serde_json::json;
use std::path::PathBuf;

use super::Tuning;
use super::error::{Class, CliError, Result, cause};
use super::ui::{Ui, answer, count, duration, plural, table};
use glyph_tracer::eval::{EvalOptions, GlyphResult, Metrics, Outcome, run_with};

#[derive(Args, Debug)]
pub struct EvalArgs {
    /// Corpus folder holding index.csv (layout: agent_docs/corpus.md)
    #[arg(value_name = "DIR")]
    corpus: PathBuf,

    /// Write one row per glyph and tracer as CSV
    #[arg(long, value_name = "PATH")]
    csv: Option<PathBuf>,

    /// Only faces whose name contains this
    #[arg(long, value_name = "NAME")]
    face: Option<String>,

    /// Print the result as JSON
    #[arg(long)]
    json: bool,

    /// Stop after this many glyphs
    #[arg(short = 'n', long, value_name = "NUMBER")]
    limit: Option<usize>,

    /// Write an HTML sheet of scan, glyph-tracer and potrace side by side, worst first
    #[arg(long, value_name = "PATH")]
    sheet: Option<PathBuf>,

    #[command(flatten)]
    tuning: Tuning,
}

/// One line of the summary: one tracer over one size range.
struct Line {
    size: &'static str,
    engine: &'static str,
    glyphs: usize,
    scan_error: f64,
    edge_error: f64,
    edge_rmse: f64,
    edge_bias: f64,
    mask_iou: f64,
    nodes: f64,
    extrema: f64,
    hv_handles: f64,
    /// Share of glyphs where this tracer's scan error is lower than the other's.
    closer: f64,
}

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let v: Vec<f64> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 }
}

fn line(size: &'static str, engine: &'static str, glyphs: &[&GlyphResult], pick: fn(&GlyphResult) -> (&Outcome, &Outcome)) -> Line {
    let scored: Vec<&Metrics> = glyphs.iter().filter_map(|g| pick(g).0.metrics.as_ref()).collect();
    let pairs: Vec<(f64, f64)> = glyphs
        .iter()
        .filter_map(|g| {
            let (mine, other) = pick(g);
            Some((mine.metrics.as_ref()?.scan_error, other.metrics.as_ref()?.scan_error))
        })
        .collect();
    let m = |f: fn(&Metrics) -> f64| mean(scored.iter().map(|m| f(m)));
    Line {
        size,
        engine,
        glyphs: scored.len(),
        scan_error: m(|m| m.scan_error),
        edge_error: m(|m| m.gray_mae),
        edge_rmse: m(|m| m.gray_rmse),
        edge_bias: m(|m| m.edge_bias),
        mask_iou: m(|m| m.iou_mask),
        nodes: m(|m| m.nodes as f64),
        extrema: m(|m| m.extrema_on_curve),
        hv_handles: m(|m| m.hv_handles),
        closer: if pairs.is_empty() { f64::NAN } else { pairs.iter().filter(|(a, b)| a < b).count() as f64 / pairs.len() as f64 },
    }
}

fn lines(glyphs: &[GlyphResult]) -> Vec<Line> {
    type Bucket = (&'static str, fn(f64) -> bool);
    let buckets: [Bucket; 4] = [
        ("All", |_| true),
        ("Under 150 px", |c| c < 150.0),
        ("150 to 300 px", |c| (150.0..=300.0).contains(&c)),
        ("Over 300 px", |c| c > 300.0),
    ];
    let mut out = Vec::new();
    for (name, keep) in buckets {
        let subset: Vec<&GlyphResult> =
            glyphs.iter().filter(|g| name == "All" || g.row.cap_px().is_some_and(keep)).collect();
        if subset.is_empty() {
            continue;
        }
        out.push(line(name, "glyph-tracer", &subset, |g| (&g.glyph_tracer, &g.potrace)));
        out.push(line(name, "potrace", &subset, |g| (&g.potrace, &g.glyph_tracer)));
    }
    out
}

fn num(v: f64, decimals: usize) -> String {
    if v.is_finite() { format!("{v:.decimals$}") } else { String::new() }
}

pub fn run(args: &EvalArgs, ui: &Ui) -> Result<()> {
    let trace = args.tuning.options("eval")?;
    if args.limit == Some(0) {
        return Err(CliError::usage("invalid_arguments", "Can't use 0 for --limit. It takes 1 or more."));
    }
    let index = args.corpus.join("index.csv");
    if !index.exists() {
        return Err(CliError::new(Class::NotFound, "not_found", format!("Couldn't find index.csv in {}.", args.corpus.display()))
            .recover("Build the corpus from a Phantom Foundry checkout", "uv run scripts/corpus.py --foundry <DIR> --out corpus"));
    }

    ui.phase(&format!("Tracing {} with glyph-tracer and potrace", args.corpus.display()));
    let start = std::time::Instant::now();
    let opts = EvalOptions { trace, face: args.face.clone(), limit: args.limit, csv: args.csv.clone(), sheet: args.sheet.clone() };
    let report = run_with(&args.corpus, &opts, &glyph_tracer::trace_glyph).map_err(|e| {
        let text = format!("{e:#}");
        if text.contains("no glyphs to evaluate") {
            let mut err = CliError::new(Class::NotFound, "not_found", format!("No glyphs in {} match this filter.", args.corpus.display()));
            if let Some(f) = &args.face {
                err = err.row("Face", f.clone());
            }
            err
        } else if text.starts_with("writing") {
            CliError::new(Class::Failed, "write_failed", format!("Failed to write the results. {}", cause(&e)))
        } else {
            CliError::new(Class::Failed, "invalid_corpus", format!("Couldn't read the corpus in {}. {}", args.corpus.display(), cause(&e)))
        }
    })?;
    let seconds = start.elapsed().as_secs_f64();

    let total = report.glyphs.len();
    let faces = {
        let mut f: Vec<&str> = report.glyphs.iter().map(|g| g.row.face.as_str()).collect();
        f.sort();
        f.dedup();
        f.len()
    };
    let summary = lines(&report.glyphs);
    let failed: Vec<&GlyphResult> = report.glyphs.iter().filter(|g| g.glyph_tracer.metrics.is_none()).collect();

    if args.json {
        let doc = json!({
            "eval": {
                "corpus": args.corpus.display().to_string(),
                "glyphs": total,
                "faces": faces,
                "seconds": seconds,
                "csv": args.csv.as_ref().map(|p| p.display().to_string()),
                "sheet": args.sheet.as_ref().map(|p| p.display().to_string()),
                "summary": summary.iter().map(|l| json!({
                    "size": l.size, "engine": l.engine, "glyphs": l.glyphs,
                    "scanError": finite(l.scan_error), "edgeError": finite(l.edge_error), "edgeRmse": finite(l.edge_rmse), "edgeBias": finite(l.edge_bias),
                    "maskIou": finite(l.mask_iou), "nodes": finite(l.nodes), "extrema": finite(l.extrema),
                    "hvHandles": finite(l.hv_handles), "closer": finite(l.closer),
                })).collect::<Vec<_>>(),
                "failures": failed.iter().map(|g| json!({
                    "face": g.row.face, "glyph": g.row.glyph, "error": g.glyph_tracer.error,
                })).collect::<Vec<_>>(),
            },
            "outcome": if failed.is_empty() { "scored" } else { "partial" },
        });
        answer(&format!("{}\n", if ui.out.tty { serde_json::to_string_pretty(&doc).unwrap() } else { doc.to_string() }))?;
        return if failed.is_empty() { Ok(()) } else { Err(silent_partial()) };
    }

    if failed.is_empty() {
        ui.done("Scored", &format!("{} in {} from {}", plural(total, "glyph"), plural(faces, "face"), args.corpus.display()));
    }
    if failed.is_empty() || total > failed.len() {
        ui.row("Time", &duration(seconds));
        if let Some(p) = &args.csv {
            ui.row("CSV", &p.display().to_string());
        }
        if let Some(p) = &args.sheet {
            ui.row("Sheet", &p.display().to_string());
        }
        ui.blank();
    }
    if report.potrace_failures > 0 {
        ui.warn(&format!("potrace has no outline for {}. They are left out of its rows.", plural(report.potrace_failures, "glyph")));
    }

    let header = ["Size", "Tracer", "Glyphs", "Scan Error", "Edge Error", "Edge RMSE", "Edge Bias", "Mask IoU", "Points", "Extrema", "H/V Handles", "Closer"];
    let rows: Vec<Vec<String>> = summary
        .iter()
        .map(|l| {
            vec![
                l.size.to_string(),
                l.engine.to_string(),
                if ui.out.tty { count(l.glyphs) } else { l.glyphs.to_string() },
                num(l.scan_error, 4),
                num(l.edge_error, 4),
                num(l.edge_rmse, 4),
                if l.edge_bias.is_finite() { format!("{:+.4}", l.edge_bias) } else { String::new() },
                num(l.mask_iou, 4),
                num(l.nodes, 1),
                num(l.extrema, 3),
                num(l.hv_handles, 3),
                if l.closer.is_finite() { format!("{:.0}%", l.closer * 100.0) } else { String::new() },
            ]
        })
        .collect();
    answer(&table(&ui.out, &header, &rows))?;

    if !failed.is_empty() {
        ui.blank();
        let mut err = CliError::new(
            Class::Partial,
            "partial_failure",
            format!("Traced {} of {}. {} failed.", count(total - failed.len()), plural(total, "glyph"), count(failed.len())),
        );
        for g in failed.iter().take(5) {
            err = err.row(format!("{}/{}", g.row.face, g.row.glyph), g.glyph_tracer.error.clone().unwrap_or_default());
        }
        if failed.len() > 5 {
            err = err.row("", format!("and {} more", count(failed.len() - 5)));
        }
        return Err(err.recover("List every failure", format!("glyph-tracer eval {} --json", args.corpus.display())));
    }
    if args.sheet.is_none() {
        ui.next("See the worst glyphs side by side", &format!("glyph-tracer eval {} --sheet sheet.html", args.corpus.display()));
    }
    Ok(())
}

fn finite(v: f64) -> serde_json::Value {
    if v.is_finite() { json!(v) } else { serde_json::Value::Null }
}

/// With --json a partial run's document is already on stdout; the exit code
/// carries the failure and nothing more is written.
fn silent_partial() -> CliError {
    CliError::new(Class::Partial, "partial_failure_reported", "")
}
