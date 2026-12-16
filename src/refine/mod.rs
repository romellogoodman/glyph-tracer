//! Refine a fitted outline against the scan itself.
//!
//! `fit` decides the structure of an outline (how many points, which are
//! corners, which segments are lines, where the extremes are) from the
//! contour polyline, and holds every segment within a tolerance of it. That
//! is not the same as matching the page. `refine` takes the structure as
//! given and adjusts what is left free until the outline's exact-area
//! coverage matches the gray values, pixel by pixel. It is an optimisation
//! against the printed page, not a model of letters: no point is added or
//! removed, and nothing is pulled toward any shape but the scan's.
//!
//! # Objective
//!
//! The sum over pixels of `(coverage - target)^2`, where `target` is the
//! scan turned into the coverage a sharp edge would give (`target`). Only
//! pixels an edge can reach ever change, so the sum is local to the outline
//! by construction; with a mask, pixels more than a few pixels from its ink
//! are left out, so a neighbouring letter in the crop pulls nothing.
//!
//! # What may change, and what may not (`model`)
//!
//! - An on-curve point moves, at most `max_move` from where `fit` put it and
//!   at most a quarter of its shorter neighbouring chord.
//! - A handle changes length, within 0.5 to 1.6 times its fitted length.
//! - A handle that is exactly horizontal or vertical stays so: an extremum
//!   stays an extremum. A handle at a corner keeps its direction.
//! - The two handles of a smooth join turn together, a few degrees at most.
//! - Where a line meets a curve smoothly, the handle goes on continuing the
//!   line wherever the line's ends move.
//! - Lines stay lines, cubics stay cubics, and the path comes back with the
//!   same elements in the same order.
//!
//! # Optimiser (`solve`)
//!
//! Block Gauss-Newton, one node at a time. Moving a node changes coverage
//! only next to its two segments (four when a neighbour's handle follows a
//! line), so its Jacobian is a handful of small re-rasterisations
//! (`window`). Each step is damped (Levenberg-Marquardt), clipped to the
//! parameters' ranges, and then tested exactly: it is taken only if the
//! objective falls. A few sweeps over the nodes; a node that has stopped
//! gaining is skipped until a neighbour moves.
//!
//! # Guards
//!
//! - No step is taken that raises the objective, so the result is never
//!   further from the target than the fit was.
//! - No step is taken that pushes coverage outside 0..1: the outline cannot
//!   be made to cross itself or another contour.
//! - Ranges keep every handle pointing the way it did and every chord at
//!   least half as long as it was.
//! - A contour that still comes out wrong (a value that is not finite) is
//!   returned as `fit` left it.

mod model;
mod solve;
mod target;
#[cfg(test)]
mod tests;
mod window;

use crate::gray::Gray;
use kurbo::BezPath;

#[derive(Clone, Debug)]
pub struct RefineOptions {
    /// Run the stage at all.
    pub enabled: bool,
    /// Farthest an on-curve point may move from where `fit` put it, in pixels.
    pub max_move: f64,
    /// Most passes over the nodes.
    pub sweeps: usize,
    /// Width of the scan's edge ramp (the sigma of a Gaussian edge, in
    /// pixels) used to build the target. `None` measures it on the glyph;
    /// 0 compares coverage with the scan as it is.
    pub blur: Option<f32>,
}

impl Default for RefineOptions {
    fn default() -> Self {
        RefineOptions { enabled: true, max_move: 1.0, sweeps: 4, blur: None }
    }
}

/// What a run did, for tests and tuning.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// The ramp width the target was built with.
    pub sigma: f32,
    pub sweeps: usize,
    /// Node steps attempted.
    pub steps: usize,
    /// Total fall of the objective (squared coverage, summed over pixels).
    pub gain: f64,
}

/// Refine `path` (closed subpaths of lines and cubics, as `fit` writes them)
/// against `img`. `level` is the iso-level the contour was taken at
/// (`Trace::level`); `mask` as for `trace_glyph`.
pub fn refine(path: &BezPath, img: &Gray, mask: Option<&Gray>, level: f32, opts: &RefineOptions) -> BezPath {
    refine_with_stats(path, img, mask, level, opts).0
}

pub fn refine_with_stats(
    path: &BezPath,
    img: &Gray,
    mask: Option<&Gray>,
    level: f32,
    opts: &RefineOptions,
) -> (BezPath, Stats) {
    // TEMP-EXPERIMENT
    let mut o = opts.clone();
    if let Ok(v) = std::env::var("GT_BLUR") { o.blur = v.parse().ok(); }
    if let Ok(v) = std::env::var("GT_MOVE") { o.max_move = v.parse().unwrap(); }
    if let Ok(v) = std::env::var("GT_SWEEPS") { o.sweeps = v.parse().unwrap(); }
    let opts = &o;
    let usable = opts.enabled
        && opts.sweeps > 0
        && opts.max_move > 0.0
        && img.width > 0
        && img.height > 0
        && mask.is_none_or(|m| (m.width, m.height) == (img.width, img.height))
        && path.is_finite();
    if !usable {
        return (path.clone(), Stats::default());
    }
    let subs = model::parse(path, opts.max_move);
    if !subs.iter().any(|s| matches!(s, model::Sub::Model(_))) {
        return (path.clone(), Stats::default());
    }
    let mut solver = solve::Solver::new(subs, img, mask, level, opts);
    let stats = solver.run();
    let out = model::write(&solver.subs);
    if !out.is_finite() || out.elements().len() != path.elements().len() {
        return (path.clone(), Stats::default());
    }
    (out, stats)
}
