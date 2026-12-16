//! Write an outline as SVG.

use kurbo::BezPath;

/// A standalone SVG, `width` x `height` pixels, with the outline filled black.
pub fn write(path: &BezPath, width: usize, height: usize) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n<path fill=\"#000\" fill-rule=\"nonzero\" d=\"{d}\"/>\n</svg>\n",
        w = width,
        h = height,
        d = path_data(path, 2),
    )
}

/// SVG path data with coordinates rounded to `decimals` places.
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
