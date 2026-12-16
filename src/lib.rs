//! glyph-tracer: a tracer for printed letters.
//!
//! It takes a grayscale scan crop of one printed letter and returns a Bézier
//! outline drawn the way type is drawn: points at extrema, horizontal and
//! vertical handles, straight stems as lines, hard corners kept hard. It
//! traces what was printed; no stage has an idea of what a letter should
//! look like.
//!
//! Stages, each in its own module: `gray` loads a scan crop as an ink field,
//! `contour` finds its sub-pixel edge, `fit` draws that edge as lines and
//! cubics, `refine` adjusts those against the scan's gray values, `svg` writes it. `raster`, `potrace` and `eval` score outlines
//! against the scan, and `figure` draws the scan and both tracers side by side.
//!
//! # Example
//!
//! [`trace_glyph`] is the whole pipeline in one call. Here the "scan" is a
//! disc painted by hand; a real one comes from [`gray::Gray::load`].
//!
//! ```
//! use glyph_tracer::{TraceOptions, gray::Gray, svg, trace_glyph};
//!
//! // A 64 x 64 crop with a black disc of radius 20 on white paper.
//! let mut img = Gray::new(64, 64);
//! for y in 0..64 {
//!     for x in 0..64 {
//!         let d = ((x as f32 - 31.5).powi(2) + (y as f32 - 31.5).powi(2)).sqrt();
//!         img.ink[y * 64 + x] = (20.5 - d).clamp(0.0, 1.0);
//!     }
//! }
//!
//! let trace = trace_glyph(&img, None, &TraceOptions::default());
//!
//! // One closed contour, in the image's pixel coordinates.
//! let bounds = glyph_tracer::kurbo::Shape::bounding_box(&trace.path);
//! assert!((bounds.width() - 40.0).abs() < 1.0);
//! let document = svg::write(&trace.path, img.width, img.height);
//! assert!(document.starts_with("<svg"));
//! ```
//!
//! An image with no ink gives an empty [`Trace::path`]; nothing here panics
//! on a blank, tiny or all-black image.
//!
//! # Stages
//!
//! Each stage is a module whose contract is in its doc comments:
//!
//! | module | what it does |
//! | --- | --- |
//! | [`gray`] | load a scan crop as an ink field (0 = paper, 1 = ink) |
//! | [`contour`] | sub-pixel iso-contours of the ink field (closed polylines) |
//! | [`fit`] | polylines to lines and cubic Béziers that follow type conventions |
//! | [`svg`] | write an outline as SVG |
//! | [`raster`] | exact-area coverage rendering of an outline (for scoring) |
//! | [`eval`] | score outlines against the scan; run a corpus |
//! | [`potrace`] | the control trace: run the `potrace` binary, parse its SVG |
//!
//! The first four are the tracer. The last three exist to measure it against
//! potrace and are what the CLI's `eval` command is built on.
//!
//! # Coordinates
//!
//! Everywhere: image space, x right, y DOWN, in pixels. Pixel (i, j) covers
//! the square \[i, i+1\] x \[j, j+1\]; its sample sits at its center
//! (i + 0.5, j + 0.5). Outlines are [`kurbo::BezPath`]s in these coordinates.

pub mod contour;
pub mod eval;
pub mod figure;
pub mod fit;
pub mod gray;
pub mod potrace;
pub mod raster;
pub mod refine;
pub mod svg;

/// The geometry crate the outlines are made of, re-exported so a caller can
/// name [`kurbo::BezPath`] without matching this crate's kurbo version.
pub use kurbo;

use kurbo::{BezPath, Point};

/// A closed polyline. The closing edge from the last point back to the first
/// is implicit; the first point is not repeated at the end.
pub type Polyline = Vec<Point>;

/// Settings for [`trace_glyph`], one group per stage. The defaults are the
/// ones the tracer is tuned and scored with.
#[derive(Clone, Debug, Default)]
pub struct TraceOptions {
    /// Where the ink edge is taken: level, blur and the smallest shape kept.
    pub contour: contour::ContourOptions,
    /// How the edge is drawn: tolerances, corners and points at extrema.
    pub fit: fit::FitOptions,
    pub refine: refine::RefineOptions,
}

/// What [`trace_glyph`] returns: the outline and the level it was taken at.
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
///
/// An image with nothing darker than the level gives an empty path. Ink that
/// runs off the crop is closed along the image's border, since everything
/// outside the image counts as paper.
pub fn trace_glyph(img: &gray::Gray, mask: Option<&gray::Gray>, opts: &TraceOptions) -> Trace {
    // Both ends of the trace want the image's gray levels counted: once will do.
    let src = gray::Counted::new(img);
    let contours = contour::trace_counted(&src, &opts.contour);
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
    let path = refine::refine_counted(&path, &src, mask, contours.level, &opts.refine).0;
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
