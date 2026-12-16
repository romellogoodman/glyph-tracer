//! The control trace: potrace, run as a subprocess with Phantom Foundry's settings.

use anyhow::Result;
use kurbo::BezPath;

use crate::gray::Gray;

/// Phantom Foundry's potrace arguments (potrace's defaults).
pub const ARGS: [&str; 6] = ["--turdsize", "2", "--alphamax", "1.0", "--opttolerance", "0.2"];

/// Parse an SVG written by `potrace --svg` into one path in image
/// coordinates (y down, pixels), applying the file's group transform.
pub fn parse_svg(_svg: &str) -> Result<BezPath> {
    todo!("potrace svg parser")
}

/// Binarize `mask` at 0.5, run the `potrace` binary on it with [`ARGS`], and
/// return its outline in the mask's image coordinates.
pub fn trace(_mask: &Gray) -> Result<BezPath> {
    todo!("potrace runner")
}
