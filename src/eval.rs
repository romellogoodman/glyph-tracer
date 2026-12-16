//! Score outlines against the scan, and run a whole corpus.

use anyhow::Result;
use kurbo::BezPath;
use serde::Serialize;
use std::path::Path;

use crate::gray::Gray;

/// What one outline scores against one scan crop. See agent_docs/eval.md.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Metrics {
    /// Intersection over union of the outline (coverage >= 0.5) and the mask's ink.
    pub iou_mask: f64,
    /// Mean absolute difference between the outline's coverage and the scan's
    /// normalized ink, over pixels within a few px of the glyph. Lower is better.
    pub gray_mae: f64,
    pub contours: usize,
    /// On-curve points.
    pub nodes: usize,
    pub lines: usize,
    pub curves: usize,
    /// Share of the outline's x/y extrema that have an on-curve point (0..1).
    pub extrema_on_curve: f64,
    /// Share of curve handles that are horizontal or vertical (0..1).
    pub hv_handles: f64,
}

pub fn score(_path: &BezPath, _gray: &Gray, _mask: &Gray) -> Metrics {
    todo!("eval stage")
}

#[derive(Clone, Debug, Default)]
pub struct EvalOptions {
    pub trace: crate::TraceOptions,
    /// Only glyphs whose face name contains this.
    pub face: Option<String>,
    /// Stop after this many glyphs.
    pub limit: Option<usize>,
    /// Write per-glyph rows here as CSV.
    pub csv: Option<std::path::PathBuf>,
    /// Write a side-by-side HTML sheet (scan, glyph-tracer, potrace) here.
    pub sheet: Option<std::path::PathBuf>,
}

/// Trace every glyph in a corpus (layout in agent_docs/corpus.md) with
/// glyph-tracer and with potrace, score both, and print a summary.
pub fn run(_corpus: &Path, _opts: &EvalOptions) -> Result<()> {
    todo!("eval runner")
}
