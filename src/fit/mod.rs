//! Fit lines and cubic Beziers to the closed polylines of one glyph,
//! following type conventions: on-curve points at x/y extrema with
//! horizontal/vertical handles there, straight lines where the edge is
//! straight, hard corners kept hard.
//!
//! # The rule everything answers to
//!
//! Heuristics propose, the polyline disposes. Corners, lines and extrema are
//! found by rules of thumb (`structure`, `extrema`), but nothing they propose
//! reaches the output unless it holds **the invariant** (`Fitter::holds` in
//! `outline`):
//!
//! - every polyline vertex is within tolerance of the outline, **and** every
//!   point of the outline is within tolerance of the polyline, each segment
//!   measured against its own stretch of the polyline;
//! - the tolerance at a vertex is the glyph's, or `THIN_PART` of the
//!   thickness of the stroke or gap there if that is less, so a hairline
//!   cannot be drawn fatter, thinner or shorter than it is;
//! - the one exception is a corner put back sharp: there the outline may
//!   leave the polyline by up to `SHARPEN_MAX` px more (never more than
//!   `SHARPEN_PART` of the room around the corner), in full as far from the
//!   corner as it was moved and fading out within a few pixels beyond.
//!
//! A proposal that fails is repaired where it fails: a line becomes a stretch
//! for the curve fitter, a corner that cannot be sharpened is traced round,
//! a cubic is cut in two. The cutting ends at single polyline edges, which
//! hold trivially, so the invariant is true of every outline by construction.
//! `tests::corpus_invariant` measures it independently over a corpus.
//!
//! # Sizes
//!
//! Lengths are settled once per glyph (`FitOptions::scale`) from the larger
//! side of the bounding box of all its contours. The automatic tolerance is
//! `TOLERANCE_PER_SIZE` of that, between `TOLERANCE_MIN` and `TOLERANCE_MAX`
//! px. The ceiling is what the corpus set: past about 0.8 px the outline
//! starts losing to potrace on edge error at every size, because a scan pins
//! the edge down to a fraction of a pixel however large the letter is. An
//! explicit tolerance wins.
//!
//! # The passes
//!
//! 1. **Corners** (`structure::find_corners`): local maxima of the turn
//!    between the chords arriving and leaving over `corner_window` of arc,
//!    above `corner_angle`, that stand out from the turn one window either
//!    side (which a tight round end does not).
//! 2. **Lines** (`classify_run`, `find_lines`): a run between corners that
//!    stays within `line_tolerance` of its least-squares line is a line;
//!    inside other runs seed windows that fit a line are grown, joined across
//!    bumps, thrown out where they are pieces of one flat curve, and cut back
//!    to where the edge leaves the line (`trim_end`).
//! 3. **Knots** (`outline::run`, `knots`): a corner between lines goes
//!    towards their intersection, as far as its allowance lets it. If the
//!    lines then fail the invariant the corner is round: the lines are cut
//!    back and the bend is fitted as a curve. Lines that still fail are
//!    given to the curve fitter. Lines are *not* snapped to horizontal or
//!    vertical.
//! 4. **Curves** (`fit_curve`, `fit_rec`, `cubic::fit_one`): extrema found on
//!    the polyline (`extrema`) become knots with exact H/V tangents; each
//!    stretch between knots is fitted by least squares (Schneider, Graphics
//!    Gems, 1990) with tangents fixed where they are known, and cut at its
//!    worst point or its middle while it does not hold.
//! 5. **Extrema, guaranteed** (`split_extrema`): every cubic is cut at the
//!    x/y extrema left inside it. The cut is exact (de Casteljau), so the
//!    shape does not change and the new point's handles are exactly
//!    horizontal or vertical. Left alone: curves bulging under `BULGE` px,
//!    and an extremum that would put a point within `CLOSE` px of a line end
//!    or corner the curve leaves already heading that way.
//! 6. **Merge** (`merge`): up to three knots in a row that are neither
//!    corners nor line ends are taken out when one cubic across them holds
//!    the invariant and, cut at its own extrema, leaves fewer points. A
//!    nearly straight stretch, lines included, becomes one line (the curves
//!    beyond its ends are refitted to arrive in its direction) or one cubic
//!    when that also fits the polyline about as well as what it replaces:
//!    this joins the pieces of a rippled stem and takes in the sliver of
//!    curve between a line's end and an extremum a few pixels on.
//!
//! # What the result guarantees
//!
//! - One closed subpath per contour, same winding as the input.
//! - The invariant above, everywhere.
//! - Joins are hard corners or tangent-continuous. (Where a single polyline
//!   edge would not hold as a curve it is drawn as a line.)
//! - No cubic has an x/y extremum inside it, in the sense of step 5.
//! - Too little to work with (fewer than three distinct points) comes back
//!   as the polygon itself.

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
    /// The blur of the edge the polylines were traced from, as the sigma of a
    /// Gaussian in pixels (`edge_blur` measures it). A corner between two
    /// straight edges that is no rounder than this blur makes a sharp one is
    /// drawn sharp. `None`: unknown, corners go by `SHARPEN_MAX` alone.
    pub blur: Option<f64>,
}

impl Default for FitOptions {
    fn default() -> Self {
        FitOptions { tolerance: None, line_tolerance: None, corner_angle: 35.0, extrema: true, blur: None }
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
    /// Sigma of the edge's blur in pixels; 0 when it is not known.
    pub blur: f64,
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
        let auto = (TOLERANCE_PER_SIZE * size).clamp(TOLERANCE_MIN, TOLERANCE_MAX);
        let tolerance = self.tolerance.unwrap_or(auto).max(1e-3);
        let line_tolerance = self.line_tolerance.unwrap_or(LINE_TOLERANCE_RATIO * tolerance).max(0.0);
        Scale {
            size,
            tolerance,
            line_tolerance,
            corner_angle: self.corner_angle,
            extrema: self.extrema,
            blur: self.blur.filter(|b| b.is_finite()).unwrap_or(0.0).max(0.0),
            corner_window: 3.0,
            min_line_length: (0.1 * size).clamp(24.0, 40.0),
            extrema_margin: 6.0,
        }
    }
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

/// The blur of the ink edge along the contours, as the sigma in pixels of the
/// Gaussian that would turn a clean step from paper to ink into the ramp the
/// image has there. A step of height h blurred by sigma has slope
/// `h / (sigma * sqrt(2 pi))` where it crosses half way, so the slope of the
/// image at each vertex gives a sigma; the answer is the median over all
/// vertices. `pre_blur` is the sigma of any blur applied to the image before
/// the contours were traced, which the edge they follow has on top.
/// `None` when there is nothing to measure.
pub fn edge_blur(img: &crate::gray::Gray, contours: &[Vec<Point>], pre_blur: f64) -> Option<f64> {
    let (paper, ink) = img.levels();
    let height = f64::from(ink - paper);
    if !(height > 1e-3) {
        return None;
    }
    let mut var: Vec<f64> = Vec::new();
    for p in contours.iter().flatten().filter(|p| p.x.is_finite() && p.y.is_finite()) {
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let gx = f64::from(img.get(x + 1, y) - img.get(x - 1, y)) / 2.0;
        let gy = f64::from(img.get(x, y + 1) - img.get(x, y - 1)) / 2.0;
        let slope = gx.hypot(gy) / height;
        if slope > 1e-3 {
            // The difference across two pixels widens the ramp by a box of
            // that width (variance 1/3).
            var.push((1.0 / (std::f64::consts::TAU * slope * slope) - 1.0 / 3.0).max(0.0));
        }
    }
    if var.is_empty() {
        return None;
    }
    let mid = var.len() / 2;
    let (_, median, _) = var.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    Some((*median + pre_blur * pre_blur).sqrt())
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
        let part = THIN_PART;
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
