//! glyph-tracer: a tracer for printed letters.
//!
//! Stages, each in its own module:
//!   gray     load a scan crop as an ink field (0 = paper, 1 = ink)
//!   contour  sub-pixel iso-contours of the ink field (closed polylines)
//!   fit      polylines -> lines and cubic Beziers that follow type conventions
//!   refine   adjust the fitted outline, structure untouched, to match the gray scan
//!   raster   exact-area coverage rendering of an outline (for scoring)
//!   eval     score outlines against the scan; run a corpus
//!   potrace  the control trace: run the potrace binary, parse its SVG
//!   svg      write an outline as SVG
//!
//! Coordinates everywhere: image space, x right, y DOWN, in pixels. Pixel
//! (i, j) covers the square [i, i+1] x [j, j+1]; its sample sits at its
//! center (i + 0.5, j + 0.5).

pub mod contour;
pub mod eval;
pub mod fit;
pub mod gray;
pub mod potrace;
pub mod raster;
pub mod refine;
pub mod svg;

use kurbo::{BezPath, Point};

/// A closed polyline. The closing edge from the last point back to the first
/// is implicit; the first point is not repeated at the end.
pub type Polyline = Vec<Point>;

#[derive(Clone, Debug, Default)]
pub struct TraceOptions {
    pub contour: contour::ContourOptions,
    pub fit: fit::FitOptions,
    pub refine: refine::RefineOptions,
}

#[derive(Clone, Debug)]
pub struct Trace {
    /// The iso-level (in ink units, 0..1) the contours were taken at.
    pub level: f32,
    /// All contours of the glyph as one path, one closed subpath per contour.
    /// Outer boundaries and holes wind in opposite directions, so the path
    /// fills correctly under the nonzero rule.
    pub path: BezPath,
}

/// Trace one glyph crop. `mask`, when given, is the same size as `img` with
/// ink = 1 where the glyph is; contours that lie mostly outside it (a
/// neighbouring letter poking into the crop, a speck) are dropped.
pub fn trace_glyph(img: &gray::Gray, mask: Option<&gray::Gray>, opts: &TraceOptions) -> Trace {
    let contours = contour::trace(img, &opts.contour);
    // The contours are fitted together: the size of the whole glyph sets the
    // tolerances (`fit::FitOptions::scale`), not the size of each contour.
    let kept: Vec<Polyline> =
        contours.polylines.into_iter().filter(|poly| mask.is_none_or(|m| mostly_inside(poly, m))).collect();
    let mut path = BezPath::new();
    for sub in fit::fit_glyph(&kept, &opts.fit) {
        for el in sub.elements() {
            path.push(*el);
        }
    }
    let path = refine::refine(&path, img, mask, contours.level, &opts.refine);
    Trace { level: contours.level, path }
}

/// True when at least half of the polyline's vertices are within 3 px of mask ink.
fn mostly_inside(poly: &[Point], mask: &gray::Gray) -> bool {
    let r = 3i64;
    let near = |p: &Point| {
        let (cx, cy) = (p.x.floor() as i64, p.y.floor() as i64);
        (-r..=r).any(|dy| (-r..=r).any(|dx| mask.get(cx + dx, cy + dy) > 0.5))
    };
    let hits = poly.iter().filter(|p| near(p)).count();
    hits * 2 >= poly.len()
}
