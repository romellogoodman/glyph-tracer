//! Exact-area coverage rendering of an outline.

use kurbo::BezPath;

/// Render `path` (image coordinates, nonzero fill rule) to a `width * height`
/// row-major buffer. Each value is the fraction of that pixel's square
/// covered by the outline, 0..=1.
pub fn coverage(_path: &BezPath, _width: usize, _height: usize) -> Vec<f32> {
    todo!("raster stage")
}
