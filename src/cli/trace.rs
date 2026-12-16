//! `glyph-tracer trace`: one scan crop in, one SVG outline out.

use clap::Args;
use kurbo::PathEl;
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::error::{Class, CliError, Result, cause};
use super::ui::{Ui, duration};
use super::{Tuning, write_atomic};
use glyph_tracer::{gray::Gray, svg, trace_glyph};

#[derive(Args, Debug)]
pub struct TraceArgs {
    /// Grayscale crop of one letter, PNG or JPEG (- reads stdin)
    #[arg(value_name = "FILE")]
    input: PathBuf,

    /// Print the result as JSON
    #[arg(long)]
    json: bool,

    /// Image the size of FILE, black where the letter is; other ink is left out
    #[arg(long, value_name = "FILE")]
    mask: Option<PathBuf>,

    /// Write the SVG here (- or omitted: stdout)
    #[arg(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,

    #[command(flatten)]
    tuning: Tuning,
}

pub(super) fn load(path: &Path, what: &str) -> Result<Gray> {
    let shown = path.display();
    if path == Path::new("-") {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|e| CliError::new(Class::Failed, "read_failed", format!("Couldn't read {what} from stdin. {e}.")))?;
        return Gray::from_bytes(&bytes).map_err(|_| {
            CliError::new(Class::Failed, "invalid_image", format!("Couldn't read {what} from stdin. It isn't a PNG or JPEG image."))
        });
    }
    if !path.exists() {
        return Err(CliError::new(Class::NotFound, "not_found", format!("Couldn't find {shown}.")));
    }
    Gray::load(path).map_err(|e| {
        let why = if e.root_cause().downcast_ref::<std::io::Error>().is_some() {
            cause(&e)
        } else {
            "It isn't a PNG or JPEG image.".to_string()
        };
        CliError::new(Class::Failed, "invalid_image", format!("Couldn't read {shown}. {why}"))
    })
}

pub fn run(args: &TraceArgs, ui: &Ui) -> Result<()> {
    let opts = args.tuning.options("trace")?;
    let img = load(&args.input, "the image")?;
    let mask = args.mask.as_deref().map(|p| load(p, "the mask")).transpose()?;
    if let Some(m) = &mask {
        if (m.width, m.height) != (img.width, img.height) {
            return Err(CliError::usage(
                "invalid_arguments",
                format!("Can't use --mask {} with {}. They are different sizes.", args.mask.as_ref().unwrap().display(), args.input.display()),
            )
            .row("Image", format!("{} x {} px", img.width, img.height))
            .row("Mask", format!("{} x {} px", m.width, m.height)));
        }
    }

    let start = std::time::Instant::now();
    let trace = trace_glyph(&img, mask.as_ref(), &opts);
    let seconds = start.elapsed().as_secs_f64();

    let (mut contours, mut lines, mut curves) = (0usize, 0usize, 0usize);
    for el in trace.path.elements() {
        match el {
            PathEl::MoveTo(_) => contours += 1,
            PathEl::LineTo(_) => lines += 1,
            PathEl::CurveTo(..) | PathEl::QuadTo(..) => curves += 1,
            PathEl::ClosePath => {}
        }
    }
    if contours == 0 {
        return Err(CliError::new(Class::Failed, "no_ink", format!("Couldn't find a letter in {}. Nothing in it is darker than the level.", args.input.display()))
            .row("Level", format!("{:.3}", trace.level))
            .recover("Set the level yourself, lower for fainter ink", format!("glyph-tracer trace {} --level 0.3", args.input.display())));
    }

    let document = svg::write(&trace.path, img.width, img.height);
    let to_file = args.output.as_deref().filter(|p| *p != Path::new("-"));
    if let Some(path) = to_file {
        write_atomic(path, document.as_bytes())
            .map_err(|e| CliError::new(Class::Failed, "write_failed", format!("Failed to write {}. {}.", path.display(), cause(&e.into()).trim_end_matches('.'))))?;
    }

    if args.json {
        let doc = json!({
            "trace": {
                "input": args.input.display().to_string(),
                "output": to_file.map(|p| p.display().to_string()),
                "width": img.width,
                "height": img.height,
                "level": trace.level,
                "contours": contours,
                "nodes": lines + curves,
                "lines": lines,
                "curves": curves,
                "path": svg::path_data(&trace.path, 2),
            },
            "outcome": "traced",
        });
        println!("{}", if ui.out.tty { serde_json::to_string_pretty(&doc).unwrap() } else { doc.to_string() });
        return Ok(());
    }

    match to_file {
        // The SVG is the answer: it goes to stdout alone, with nothing on stderr.
        None => print!("{document}"),
        Some(path) => {
            ui.done("Traced", &args.input.display().to_string());
            ui.row("Output", &path.display().to_string());
            ui.row("Size", &format!("{} x {} px", img.width, img.height));
            ui.row("Level", &format!("{:.3}", trace.level));
            ui.row("Contours", &contours.to_string());
            ui.row("Points", &format!("{} ({} on lines, {} on curves)", lines + curves, lines, curves));
            ui.row("Time", &duration(seconds));
            // A script capturing stdout gets the path of what was written.
            if !ui.out.tty {
                println!("{}", path.display());
            }
        }
    }
    Ok(())
}
