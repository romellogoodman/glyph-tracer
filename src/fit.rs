//! Fit cubic Beziers to a closed polyline, following type conventions:
//! on-curve points at x/y extrema with horizontal/vertical handles there,
//! straight lines where the edge is straight, hard corners kept hard.

use kurbo::{BezPath, Point};

#[derive(Clone, Debug)]
pub struct FitOptions {
    /// Largest allowed distance, in pixels, between the polyline and the fitted outline.
    pub tolerance: f64,
    /// A vertex whose turn is sharper than this many degrees is a hard corner.
    pub corner_angle: f64,
    /// A run is a straight line if it stays within this many pixels of its chord.
    pub line_tolerance: f64,
    /// Put on-curve points at x/y extrema, with horizontal/vertical handles.
    pub extrema: bool,
}

impl Default for FitOptions {
    fn default() -> Self {
        FitOptions { tolerance: 0.35, corner_angle: 35.0, line_tolerance: 0.3, extrema: true }
    }
}

/// Fit one closed polyline. Returns a single closed subpath (MoveTo, then
/// LineTo/CurveTo elements, then ClosePath) that keeps the polyline's winding.
pub fn fit(_polyline: &[Point], _opts: &FitOptions) -> BezPath {
    todo!("fit stage")
}
