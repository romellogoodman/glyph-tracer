//! `glyph-tracer compare`: one scan crop in, one figure out. The figure puts
//! the scan, potrace's outline and glyph-tracer's outline side by side.

use clap::Args;
use kurbo::Rect;
use serde_json::json;
use std::path::{Path, PathBuf};

use super::error::{Class, CliError, Result, cause};
use super::trace::load;
use super::ui::Ui;
use super::{Tuning, write_atomic};
use glyph_tracer::eval::{Metrics, score};
use glyph_tracer::figure::{self, FigureOptions, Traced};
use glyph_tracer::{gray::Gray, potrace, trace_glyph};

#[derive(Args, Debug)]
pub struct CompareArgs {
    /// Grayscale crop of one letter, PNG or JPEG (- reads stdin)
    #[arg(value_name = "FILE")]
    input: PathBuf,

    /// Add a panel that enlarges this box of the scan (in scan pixels) with both outlines over it
    #[arg(long, value_name = "X,Y,W,H")]
    detail: Option<String>,

    /// Show the outlines as solid black shapes instead of points and handles
    #[arg(long)]
    fill: bool,

    /// Print the numbers as JSON
    #[arg(long)]
    json: bool,

    /// Image the size of FILE, black where the letter is; potrace traces this instead of a threshold of FILE
    #[arg(long, value_name = "FILE")]
    mask: Option<PathBuf>,

    /// Write the SVG figure here (- or omitted: stdout)
    #[arg(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,

    #[command(flatten)]
    tuning: Tuning,
}

/// `X,Y,W,H` as four numbers, or why not.
fn parse_detail(text: &str) -> std::result::Result<[f64; 4], String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    let values: Vec<f64> = parts.iter().filter_map(|p| p.parse::<f64>().ok()).filter(|v| v.is_finite()).collect();
    if parts.len() != 4 || values.len() != 4 {
        return Err(format!("{text} is not four numbers X,Y,W,H"));
    }
    if values[2] <= 0.0 || values[3] <= 0.0 {
        return Err(format!("{text} has no width or no height"));
    }
    Ok([values[0], values[1], values[2], values[3]])
}

pub fn run(args: &CompareArgs, ui: &Ui) -> Result<()> {
    let opts = args.tuning.options("compare")?;
    let detail = match args.detail.as_deref().map(parse_detail) {
        Some(Err(why)) => {
            let mut err = CliError::usage("invalid_arguments", "Can't run compare. 1 option is invalid.");
            err.rows = vec![("--detail".to_string(), why)];
            return Err(err.recover("See what each option accepts", "glyph-tracer compare --help"));
        }
        Some(Ok(v)) => Some(v),
        None => None,
    };
    if !potrace::available() {
        return Err(CliError::new(Class::NotFound, "missing_command", "Can't run compare without potrace. It isn't installed or isn't on PATH.")
            .recover("Install potrace", "brew install potrace"));
    }

    let shown = args.input.display().to_string();
    let img = load(&args.input, "the image")?;
    let mask = args.mask.as_deref().map(|p| load(p, "the mask")).transpose()?;
    if let Some(m) = &mask {
        if (m.width, m.height) != (img.width, img.height) {
            return Err(CliError::usage(
                "invalid_arguments",
                format!("Can't use --mask {} with {shown}. They are different sizes.", args.mask.as_ref().unwrap().display()),
            )
            .row("Image", format!("{} x {} px", img.width, img.height))
            .row("Mask", format!("{} x {} px", m.width, m.height)));
        }
    }
    let detail = match detail {
        Some([x, y, w, h]) => {
            if x < 0.0 || y < 0.0 || x + w > img.width as f64 || y + h > img.height as f64 {
                return Err(CliError::usage("invalid_arguments", format!("Can't use --detail {} with {shown}. The box reaches outside the image.", args.detail.as_ref().unwrap()))
                    .row("Image", format!("{} x {} px", img.width, img.height)));
            }
            Some(Rect::new(x, y, x + w, y + h))
        }
        None => None,
    };

    let trace = trace_glyph(&img, mask.as_ref(), &opts);
    if trace.path.elements().is_empty() {
        return Err(CliError::new(Class::Failed, "no_ink", format!("Couldn't find a letter in {shown}. Nothing in it is darker than the level."))
            .row("Level", format!("{:.3}", trace.level))
            .recover("Set the level yourself, lower for fainter ink", format!("glyph-tracer compare {shown} --level 0.3")));
    }

    // potrace needs black and white: the mask when there is one, otherwise
    // the crop cut at its Otsu level. The same image stands in for the mask
    // when scoring.
    let bilevel = mask.clone().unwrap_or_else(|| {
        let level = img.otsu();
        Gray { width: img.width, height: img.height, ink: img.ink.iter().map(|&v| if v > level { 1.0 } else { 0.0 }).collect() }
    });
    let control = potrace::trace(&bilevel)
        .map_err(|e| CliError::new(Class::Failed, "potrace_failed", format!("Couldn't trace {shown} with potrace. {}", cause(&e))))?;

    let ours = score(&trace.path, &img, &bilevel);
    let theirs = score(&control, &img, &bilevel);
    let document = figure::compare(
        &img,
        &Traced { path: &control, points: theirs.nodes, scan_error: theirs.scan_error },
        &Traced { path: &trace.path, points: ours.nodes, scan_error: ours.scan_error },
        &FigureOptions { fill: args.fill, detail },
    );

    let to_file = args.output.as_deref().filter(|p| *p != Path::new("-"));
    if let Some(path) = to_file {
        write_atomic(path, document.as_bytes())
            .map_err(|e| CliError::new(Class::Failed, "write_failed", format!("Failed to write {}. {}.", path.display(), cause(&e.into()).trim_end_matches('.'))))?;
    }

    if args.json {
        let numbers = |m: &Metrics| {
            json!({
                "points": m.nodes,
                "lines": m.lines,
                "curves": m.curves,
                "contours": m.contours,
                "scanError": m.scan_error,
                "edgeError": m.gray_mae,
            })
        };
        let doc = json!({
            "compare": {
                "input": shown,
                "output": to_file.map(|p| p.display().to_string()),
                "width": img.width,
                "height": img.height,
                "blackAndWhite": if mask.is_some() { "mask" } else { "threshold" },
                "detail": detail.map(|d| json!({ "x": d.x0, "y": d.y0, "width": d.width(), "height": d.height() })),
                "glyphTracer": numbers(&ours),
                "potrace": numbers(&theirs),
            },
            "outcome": "compared",
        });
        super::ui::answer(&format!("{}\n", if ui.out.tty { serde_json::to_string_pretty(&doc).unwrap() } else { doc.to_string() }))?;
        return Ok(());
    }

    match to_file {
        // The figure is the answer: it goes to stdout alone, with nothing on stderr.
        None => super::ui::answer(&document)?,
        Some(path) => {
            let line = |m: &Metrics| format!("{} points, scan error {:.4}", m.nodes, m.scan_error);
            ui.done("Compared", &shown);
            ui.row("Output", &path.display().to_string());
            ui.row("Size", &format!("{} x {} px", img.width, img.height));
            ui.row("glyph-tracer", &line(&ours));
            ui.row("potrace", &line(&theirs));
            if !ui.out.tty {
                super::ui::answer(&format!("{}\n", path.display()))?;
            }
        }
    }
    Ok(())
}
