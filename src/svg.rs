//! Write an outline as SVG.
//!
//! The document is in the scan's pixel coordinates (y down), so it lays
//! over the image it was traced from without any transform.

use kurbo::BezPath;

/// A standalone SVG document, `width` x `height` pixels, with the outline
/// filled black under the nonzero rule. Coordinates are written to two
/// decimal places (a hundredth of a scan pixel).
///
/// ```
/// use kurbo::{BezPath, Shape};
///
/// let square: BezPath = kurbo::Rect::new(1.0, 1.0, 3.0, 3.0).to_path(0.1);
/// let document = glyph_tracer::svg::write(&square, 4, 4);
/// assert!(document.contains("viewBox=\"0 0 4 4\""));
/// assert!(document.contains("d=\"M1 1L3 1L3 3L1 3Z\""));
/// ```
pub fn write(path: &BezPath, width: usize, height: usize) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n<path fill=\"#000\" fill-rule=\"nonzero\" d=\"{d}\"/>\n</svg>\n",
        w = width,
        h = height,
        d = path_data(path, 2),
    )
}

/// SVG path data (the `d` attribute) with absolute commands and coordinates
/// rounded to `decimals` places; trailing zeros are dropped.
///
/// A coordinate that is not finite is written as Rust prints it (`NaN`,
/// `inf`), which is not valid SVG; the tracer never produces one.
pub fn path_data(path: &BezPath, decimals: usize) -> String {
    use kurbo::PathEl::*;
    let f = |v: f64| {
        let s = format!("{:.*}", decimals, v);
        let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
        if s == "-0" { "0".to_string() } else { s }
    };
    let mut out = String::new();
    for el in path.elements() {
        match *el {
            MoveTo(p) => out += &format!("M{} {}", f(p.x), f(p.y)),
            LineTo(p) => out += &format!("L{} {}", f(p.x), f(p.y)),
            QuadTo(a, p) => out += &format!("Q{} {} {} {}", f(a.x), f(a.y), f(p.x), f(p.y)),
            CurveTo(a, b, p) => {
                out += &format!("C{} {} {} {} {} {}", f(a.x), f(a.y), f(b.x), f(b.y), f(p.x), f(p.y))
            }
            ClosePath => out += "Z",
        }
    }
    out
}
