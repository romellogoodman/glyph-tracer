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
//! The sum over pixels of `(coverage - target)^2`. `target` is the scan put
//! through one monotone curve per glyph that turns its edge ramp (a few
//! pixels wide) into the ramp exact coverage has (one pixel wide); the
//! reason, and the measurement that settles the curve, are in `target`.
//! Only pixels an edge can reach ever change, so the sum is local to the
//! outline by construction. With a mask, pixels more than a few pixels from
//! its ink are left out, so a neighbouring letter in the crop pulls nothing.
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
//! line). Its Jacobian is one walk along those segments, sharing the area
//! the edge sweeps among the pixels it crosses. Each step is damped
//! (Levenberg-Marquardt), clipped to the parameters' ranges, and then tested
//! exactly by re-rasterising that stretch (`window`): it is taken only if
//! the objective falls. A few sweeps over the nodes; a node that has stopped
//! gaining is skipped until a neighbour moves.
//!
//! # Guards
//!
//! - No step is taken that raises the objective, so the result is never
//!   further from the target than the fit was.
//! - No step is taken that pushes coverage outside 0..1: the outline cannot
//!   be made to cross itself or another contour.
//! - No step is taken that gives a cubic an x/y extremum inside it that the
//!   fitted cubic did not have, or moves one that `fit` left beside a corner
//!   further in: every extreme that had a point still has it.
//! - A small pull back to the fitted values holds whatever the scan says
//!   nothing about (a point sliding along its own curve).
//! - Ranges keep every handle pointing the way it did and every chord at
//!   least half as long as it was.
//! - If the result is not finite it is dropped and the fit's outline returned.

mod model;
mod solve;
mod target;
#[cfg(test)]
mod tests;
mod window;

use crate::gray::{Counted, Gray};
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
    pub ramp_sigma: Option<f32>,
}

impl Default for RefineOptions {
    fn default() -> Self {
        RefineOptions { enabled: true, max_move: 1.0, sweeps: 4, ramp_sigma: None }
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
    refine_counted(path, &Counted::new(img), mask, level, opts)
}

/// [`refine_with_stats`], for an image whose gray levels may have been
/// counted already.
pub(crate) fn refine_counted(
    path: &BezPath,
    src: &Counted,
    mask: Option<&Gray>,
    level: f32,
    opts: &RefineOptions,
) -> (BezPath, Stats) {
    let img = src.img;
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
    let (mut contours, subs) = model::parse(path, opts.max_move);
    // The scan says nothing about what lies beyond the crop: no point may go
    // further out of it than `fit` left it.
    let (w, h) = (img.width as f64, img.height as f64);
    for contour in &mut contours {
        for node in &mut contour.nodes {
            node.inside = kurbo::Rect::new(0.0, 0.0, w, h).union_pt(node.p);
        }
    }
    if contours.is_empty() {
        return (path.clone(), Stats::default());
    }
    let mut solver = solve::Solver::new(contours, &subs, src, mask, level, opts);
    let stats = solver.run();
    let out = model::write(&solver.contours, &subs);
    // Nor may the outline grow past both the crop and where `fit` left it.
    use kurbo::Shape;
    let allowed = path.bounding_box().union(kurbo::Rect::new(0.0, 0.0, w, h)).inflate(1e-9, 1e-9);
    let grew = out.bounding_box().union(allowed) != allowed;
    if grew || !out.is_finite() || out.elements().len() != path.elements().len() {
        return (path.clone(), Stats::default());
    }
    (out, stats)
}
