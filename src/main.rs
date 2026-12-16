use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use glyph_tracer::{TraceOptions, eval, gray::Gray, svg, trace_glyph};

/// A tracer for printed letters: grayscale scan crop in, type-ready outline out.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args, Clone, Debug)]
struct Tuning {
    /// Iso-level in ink units, 0..1 (default: chosen from the image)
    #[arg(long)]
    level: Option<f32>,
    /// Blur before contouring, in pixels
    #[arg(long)]
    blur: Option<f32>,
    /// Drop contours smaller than this many square pixels
    #[arg(long)]
    min_area: Option<f64>,
    /// Largest distance between the scan's edge and the fitted curve, in pixels
    #[arg(long)]
    tolerance: Option<f64>,
    /// Turns sharper than this many degrees stay hard corners
    #[arg(long)]
    corner_angle: Option<f64>,
    /// Runs within this many pixels of their chord become straight lines
    #[arg(long)]
    line_tolerance: Option<f64>,
    /// Don't force on-curve points at extrema
    #[arg(long)]
    no_extrema: bool,
}

impl Tuning {
    fn options(&self) -> TraceOptions {
        let mut o = TraceOptions::default();
        o.contour.level = self.level;
        if let Some(v) = self.blur {
            o.contour.blur_sigma = v;
        }
        if let Some(v) = self.min_area {
            o.contour.min_area = v;
        }
        if let Some(v) = self.tolerance {
            o.fit.tolerance = v;
        }
        if let Some(v) = self.corner_angle {
            o.fit.corner_angle = v;
        }
        if let Some(v) = self.line_tolerance {
            o.fit.line_tolerance = v;
        }
        if self.no_extrema {
            o.fit.extrema = false;
        }
        o
    }
}

#[derive(Subcommand)]
enum Command {
    /// Trace one glyph crop (PNG or JPEG) to SVG
    Trace {
        /// Grayscale crop of one letter
        input: PathBuf,
        /// Where to write the SVG (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Same-size image, black where the glyph is; other ink in the crop is ignored
        #[arg(long)]
        mask: Option<PathBuf>,
        #[command(flatten)]
        tuning: Tuning,
    },
    /// Trace a corpus with glyph-tracer and potrace and score both against the scans
    Eval {
        /// Corpus directory (see agent_docs/corpus.md)
        corpus: PathBuf,
        /// Only faces whose name contains this
        #[arg(long)]
        face: Option<String>,
        /// Stop after this many glyphs
        #[arg(long)]
        limit: Option<usize>,
        /// Write per-glyph scores as CSV
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Write a side-by-side HTML sheet
        #[arg(long)]
        sheet: Option<PathBuf>,
        #[command(flatten)]
        tuning: Tuning,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Trace { input, output, mask, tuning } => {
            let img = Gray::load(&input)?;
            let mask = mask.map(|p| Gray::load(&p)).transpose()?;
            let trace = trace_glyph(&img, mask.as_ref(), &tuning.options());
            let out = svg::write(&trace.path, img.width, img.height);
            match output {
                Some(p) => std::fs::write(p, out)?,
                None => print!("{out}"),
            }
        }
        Command::Eval { corpus, face, limit, csv, sheet, tuning } => {
            eval::run(&corpus, &eval::EvalOptions { trace: tuning.options(), face, limit, csv, sheet })?;
        }
    }
    Ok(())
}
