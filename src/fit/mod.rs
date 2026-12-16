//! Fit lines and cubic Beziers to closed polylines, following type
//! conventions: on-curve points at x/y extrema with horizontal/vertical
//! handles there, straight lines where the edge is straight, hard corners
//! kept hard.
//!
//! (The algorithm is described at the end of this change; see `outline.rs`.)

// `!(x > 0.0)` is written on purpose throughout: unlike `x <= 0.0` it is also
// true of NaN, which is exactly what those guards are for.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

mod cubic;
mod extrema;
mod geom;
mod outline;
mod structure;
#[cfg(test)]
mod tests;

use geom::{Ring, clean, polygon};
use kurbo::{BezPath, Point};

/// What a caller may set. `None` means: derive it from the size of the glyph.
#[derive(Clone, Debug)]
pub struct FitOptions {
    /// Largest allowed distance, in pixels, between the polyline and the
    /// fitted outline, either way. `None`: scaled to the glyph (`Scale`).
    pub tolerance: Option<f64>,
    /// A run is proposed as a straight line if it stays within this many
    /// pixels of one. `None`: scaled to the glyph.
    pub line_tolerance: Option<f64>,
    /// A vertex whose turn is sharper than this many degrees is a hard corner.
    pub corner_angle: f64,
    /// Put on-curve points at x/y extrema, with horizontal/vertical handles.
    pub extrema: bool,
}

impl Default for FitOptions {
    fn default() -> Self {
        FitOptions { tolerance: None, line_tolerance: None, corner_angle: 35.0, extrema: true }
    }
}

/// The automatic tolerance is this fraction of the glyph's size...
pub const TOLERANCE_PER_SIZE: f64 = 0.008;
/// ...but never below or above these many pixels.
pub const TOLERANCE_MIN: f64 = 0.4;
pub const TOLERANCE_MAX: f64 = 0.8;
/// The automatic line tolerance, as a fraction of the tolerance.
pub const LINE_TOLERANCE_RATIO: f64 = 0.85;

/// Where a stroke or a gap is thin the tolerance is no more than this
/// fraction of its thickness...
pub const THIN_PART: f64 = 0.15;
/// ...but not less than this many pixels, which is about what the contour
/// itself is good for.
pub const THIN_MIN: f64 = 0.25;

/// Every length the fitter works with, settled for one glyph.
#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    /// The glyph size (larger side of its bounding box, in pixels) this was derived from.
    pub size: f64,
    pub tolerance: f64,
    pub line_tolerance: f64,
    pub corner_angle: f64,
    pub extrema: bool,
    /// Arc length, in pixels, either side of a vertex over which directions
    /// are measured: for the turn at a corner and for the smoothed tangent.
    pub corner_window: f64,
    /// Shortest straight stretch, in pixels, that becomes a line when it is
    /// part of a longer smooth run. Runs between two corners are not held to it.
    pub min_line_length: f64,
    /// The tangent must pass this many degrees beyond horizontal/vertical on
    /// both sides before an extremum is looked for on the polyline.
    pub extrema_margin: f64,
}

impl FitOptions {
    /// Settle every length for a glyph of the given size. Explicit options win.
    pub fn scale(&self, size: f64) -> Scale {
        let size = if size.is_finite() { size.max(1.0) } else { 1.0 };
        let auto = (env("GT_TPS", TOLERANCE_PER_SIZE) * size).clamp(env("GT_TMIN", TOLERANCE_MIN), env("GT_TMAX", TOLERANCE_MAX));
        let tolerance = self.tolerance.unwrap_or(auto).max(1e-3);
        let line_tolerance = self.line_tolerance.unwrap_or(LINE_TOLERANCE_RATIO * tolerance).max(0.0);
        Scale {
            size,
            tolerance,
            line_tolerance,
            corner_angle: self.corner_angle,
            extrema: self.extrema,
            corner_window: env("GT_WINDOW", 3.0),
            min_line_length: (0.1 * size).clamp(24.0, 40.0),
            extrema_margin: 6.0,
        }
    }
}

// TEMPORARY: knobs for sweeps.
pub(crate) fn env(name: &str, default: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// The size of a glyph for scaling purposes: the larger side of the bounding
/// box of all its contours.
pub fn glyph_size(contours: &[Vec<Point>]) -> f64 {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in contours.iter().flatten().filter(|p| p.x.is_finite() && p.y.is_finite()) {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    if x1 < x0 { 0.0 } else { (x1 - x0).max(y1 - y0) }
}

/// Fit one closed polyline on its own: it is its own glyph. Returns a single
/// closed subpath (MoveTo, then LineTo/CurveTo elements, then ClosePath)
/// that keeps the polyline's winding.
pub fn fit(polyline: &[Point], opts: &FitOptions) -> BezPath {
    fit_glyph(std::slice::from_ref(&polyline.to_vec()), opts).pop().unwrap_or_default()
}

/// Fit all the contours of one glyph: one closed subpath per contour, in
/// order. The glyph's size sets the tolerances (unless given), and the other
/// contours tell how thick the stroke is where a corner is sharpened.
pub fn fit_glyph(contours: &[Vec<Point>], opts: &FitOptions) -> Vec<BezPath> {
    let scale = opts.scale(glyph_size(contours));
    let cleaned: Vec<Vec<Point>> = contours.iter().map(|c| clean(c)).collect();
    let near = geom::Neighbours::new(&cleaned);
    cleaned
        .iter()
        .enumerate()
        .map(|(id, pts)| {
            if pts.len() < 3 {
                return polygon(pts);
            }
            let fitter = Fitter::new(pts, &scale, &near, id);
            fitter
                .run()
                .and_then(|nodes| outline::assemble(&nodes))
                .unwrap_or_else(|| polygon(pts))
        })
        .collect()
}

struct Fitter<'a> {
    ring: Ring,
    opts: &'a Scale,
    near: &'a geom::Neighbours,
    /// Which of the glyph's contours this is.
    id: usize,
    /// The tolerance at every vertex: the glyph's, or less where the stroke
    /// (or the gap) the vertex borders is thin.
    vtol: Vec<f64>,
    /// Direction window (arc length either side).
    w: f64,
    /// Arc length next to a corner that is left out of line fits: the scan
    /// rounds the corner there.
    trim: f64,
    /// A straight stretch ending this close to a corner runs into it.
    attach: f64,
    /// Minimum length of a straight stretch inside a smooth run.
    lmin: f64,
    /// Minimum length of a straight stretch that starts at a corner.
    lmin_corner: f64,
    /// Extrema are not marked closer than this to a knot or to each other.
    min_sep: f64,
    /// An arc of at least this radius counts as straight where it stays
    /// within the line tolerance.
    flat_radius: f64,
}

impl<'a> Fitter<'a> {
    fn new(pts: &[Point], opts: &'a Scale, near: &'a geom::Neighbours, id: usize) -> Fitter<'a> {
        let ring = Ring::new(pts);
        let size = glyph_size(std::slice::from_ref(&pts.to_vec()));
        let w = opts.corner_window.max(0.1).min(ring.len / 12.0);
        let lmin_corner = opts.min_line_length.max(2.0 * w);
        let part = env("GT_THIN", THIN_PART);
        let vtol = (0..ring.n)
            .map(|i| opts.tolerance.min(part * near.across(id, i, opts.tolerance / part)).max(THIN_MIN.min(opts.tolerance)))
            .collect();
        Fitter {
            vtol,
            w,
            trim: 0.5 * w,
            attach: w,
            lmin: lmin_corner.max(structure::LINE_MIN_FRACTION * size),
            lmin_corner,
            min_sep: 4.0_f64.min(ring.len / 16.0),
            flat_radius: structure::FLAT_RADIUS * size.max(1.0),
            ring,
            opts,
            near,
            id,
        }
    }
}
