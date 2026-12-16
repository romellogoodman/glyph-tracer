//! Sub-pixel iso-contours of the ink field.

use crate::Polyline;
use crate::gray::Gray;

#[derive(Clone, Debug)]
pub struct ContourOptions {
    /// Iso-level in ink units (0..1). `None` picks one from the image.
    pub level: Option<f32>,
    /// Gaussian blur applied to the ink field before contouring, in pixels.
    pub blur_sigma: f32,
    /// Contours enclosing less than this many square pixels are dropped.
    pub min_area: f64,
}

impl Default for ContourOptions {
    fn default() -> Self {
        ContourOptions { level: None, blur_sigma: 0.6, min_area: 4.0 }
    }
}

#[derive(Clone, Debug)]
pub struct Contours {
    /// The iso-level used.
    pub level: f32,
    /// Closed polylines in image coordinates. With the shoelace formula in
    /// image space (y down), outer ink boundaries have POSITIVE signed area
    /// and holes NEGATIVE.
    pub polylines: Vec<Polyline>,
}

/// Find every closed iso-contour of `img` at the chosen level. Everything
/// outside the image counts as paper, so contours always close.
pub fn trace(_img: &Gray, _opts: &ContourOptions) -> Contours {
    todo!("contour stage")
}
