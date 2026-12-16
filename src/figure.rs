//! A comparison figure: the scan, potrace's outline and glyph-tracer's
//! outline of one letter, side by side at the same scale, as one
//! self-contained SVG.
//!
//! The figure is drawn the way a font editor shows a glyph: the scan faint
//! underneath, the outline as a thin stroke, corner points as squares, smooth
//! points as discs, handles as small rings on hairlines. With a detail box it
//! gains a fourth panel that enlarges one part of the scan until its pixels
//! are squares and lays both outlines over it.
//!
//! The file has to survive being an `<img>` (GitHub's README view): no
//! scripts, no external fonts or images. The scan is embedded once as a PNG
//! data URI and referenced by every panel. Everything but the scan is drawn
//! in figure units, so strokes and point markers keep one size whatever the
//! size of the letter.

use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Vec2};
use std::fmt::Write as _;

use crate::gray::Gray;
use crate::svg::path_data;

/// One tracer's result, as the figure shows it.
#[derive(Clone, Debug)]
pub struct Traced<'a> {
    /// The outline in the scan's pixel coordinates.
    pub path: &'a BezPath,
    /// On-curve points, for the caption.
    pub points: usize,
    /// Scan error (`eval::Metrics::scan_error`), for the caption.
    pub scan_error: f64,
}

#[derive(Clone, Debug, Default)]
pub struct FigureOptions {
    /// Show the outlines as solid black shapes instead of points and handles.
    pub fill: bool,
    /// A box in scan pixels to enlarge in a fourth panel, with both outlines
    /// drawn over it. It must lie inside the scan and have an area.
    pub detail: Option<Rect>,
}

/// potrace's colour: a vermilion, the lighter of the two.
pub const POTRACE_COLOR: &str = "#d9480f";
/// glyph-tracer's colour: a blue, the darker of the two. The pair differs in
/// lightness as well as hue, so it survives grayscale and colour blindness.
pub const GLYPH_TRACER_COLOR: &str = "#1c3fb7";

const BACKGROUND: &str = "#ffffff";
const TEXT: &str = "#1a1a1a";
const QUIET: &str = "#6b6b6b";
const FONT: &str = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif";

const MARGIN: f64 = 36.0;
const GAP: f64 = 30.0;
/// Baseline of the panel labels, and the top of the panels.
const LABEL_Y: f64 = MARGIN + 11.0;
const PANEL_Y: f64 = MARGIN + 26.0;
/// Caption baselines below the panels, and the space kept under them.
const CAPTION_1: f64 = 22.0;
const CAPTION_2: f64 = 39.0;
const BELOW: f64 = CAPTION_2 + MARGIN - 6.0;
/// The largest a letter panel may be, without and with a detail panel.
const PANEL_MAX: (f64, f64) = (284.0, 380.0);
const PANEL_MAX_WITH_DETAIL: (f64, f64) = (196.0, 300.0);
const DETAIL_MAX_WIDTH: f64 = 300.0;
/// How strongly the scan shows under an outline (it is not recoloured, only
/// let through at this opacity).
const UNDERLAY: f64 = 0.22;
const UNDERLAY_DETAIL: f64 = 0.5;
/// A point is smooth when its two tangents differ by at most this many degrees.
const SMOOTH_DEGREES: f64 = 12.0;

/// Build the figure. `scan` is the crop both outlines were traced from.
pub fn compare(scan: &Gray, potrace: &Traced, glyph_tracer: &Traced, opts: &FigureOptions) -> String {
    let (w, h) = (scan.width as f64, scan.height as f64);
    let detail = opts.detail.filter(|d| d.width() > 0.0 && d.height() > 0.0);
    let (max_w, max_h) = if detail.is_some() { PANEL_MAX_WITH_DETAIL } else { PANEL_MAX };
    let scale = (max_w / w).min(max_h / h);
    let (pw, ph) = (w * scale, h * scale);
    let xs: Vec<f64> = (0..3).map(|i| MARGIN + i as f64 * (pw + GAP)).collect();
    let detail_x = MARGIN + 3.0 * (pw + GAP);
    // The detail panel is as tall as the letters when its box allows.
    let zoom = detail.map(|d| (DETAIL_MAX_WIDTH / d.width()).min(ph.max(max_h * 0.75) / d.height()));
    let (dw, dh) = detail.zip(zoom).map_or((0.0, 0.0), |(d, z)| (d.width() * z, d.height() * z));
    let width = if detail.is_some() { detail_x + dw + MARGIN } else { xs[2] + pw + MARGIN };
    let height = PANEL_Y + ph.max(dh) + BELOW;

    let mut s = String::new();
    let _ = write!(
        s,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         width=\"{w0}\" height=\"{h0}\" viewBox=\"0 0 {w0} {h0}\" role=\"img\" \
         aria-label=\"One scanned letter, potrace's outline of it and glyph-tracer's outline of it\">\n",
        w0 = n(width.ceil()),
        h0 = n(height.ceil()),
    );
    let _ = write!(
        s,
        "<defs>\n<image id=\"scan\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{uri}\" xlink:href=\"{uri}\"/>\n",
        scan.width,
        scan.height,
        uri = png_data_uri(scan),
    );
    if let Some(_d) = detail {
        let _ = write!(
            s,
            "<clipPath id=\"detail-clip\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath>\n",
            n(detail_x),
            n(PANEL_Y),
            n(dw),
            n(dh)
        );
    }
    s += "</defs>\n";
    let _ = write!(s, "<rect width=\"100%\" height=\"100%\" fill=\"{BACKGROUND}\"/>\n");
    let _ = write!(s, "<g font-family=\"{FONT}\" font-size=\"13\" fill=\"{TEXT}\">\n");

    // An enlarged scan keeps its pixels square; a reduced one is resampled.
    let rendering = |z: f64| if z > 1.0 { " style=\"image-rendering:crisp-edges;image-rendering:pixelated\"" } else { "" };
    let place = |x: f64, y: f64, z: f64| Affine::translate((x, y)) * Affine::scale(z);
    let scan_use = |x: f64, y: f64, z: f64, opacity: f64| {
        let o = if opacity < 1.0 { format!(" opacity=\"{}\"", n(opacity)) } else { String::new() };
        format!(
            "<use href=\"#scan\" xlink:href=\"#scan\" transform=\"translate({} {}) scale({})\"{o}{}/>\n",
            n(x),
            n(y),
            n4(z),
            rendering(z)
        )
    };

    // Panel 1: the scan.
    let _ = write!(s, "<g id=\"panel-scan\">\n");
    label(&mut s, xs[0], "Scan");
    s += &scan_use(xs[0], PANEL_Y, scale, 1.0);
    if let Some(d) = detail {
        // Where the detail is: a dark hairline cased in white, so it reads on ink and on paper.
        let r = place(xs[0], PANEL_Y, scale).transform_rect_bbox(d);
        for (color, stroke) in [("#ffffff", 2.6), (TEXT, 1.0)] {
            let _ = write!(
                s,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{stroke}\"/>\n",
                n(r.x0),
                n(r.y0),
                n(r.width()),
                n(r.height())
            );
        }
    }
    caption(&mut s, xs[0], ph, 1, &format!("{} \u{00d7} {} px", scan.width, scan.height));
    s += "</g>\n";

    // Panels 2 and 3: one outline each.
    let traced = [("panel-potrace", "potrace", potrace, POTRACE_COLOR), ("panel-glyph-tracer", "glyph-tracer", glyph_tracer, GLYPH_TRACER_COLOR)];
    for (i, (id, name, t, color)) in traced.iter().enumerate() {
        let x = xs[i + 1];
        let _ = write!(s, "<g id=\"{id}\">\n");
        label(&mut s, x, name);
        let to_figure = place(x, PANEL_Y, scale);
        if opts.fill {
            let _ = write!(s, "<path fill=\"{TEXT}\" fill-rule=\"nonzero\" d=\"{}\"/>\n", path_data(&(to_figure * (*t.path).clone()), 2));
        } else {
            s += &scan_use(x, PANEL_Y, scale, UNDERLAY);
            outline(&mut s, t.path, to_figure, color, 1.1, 1.0);
        }
        caption(&mut s, x, ph, 1, &format!("{} points", t.points));
        caption(&mut s, x, ph, 2, &format!("scan error {:.4}", t.scan_error));
        s += "</g>\n";
    }

    // Panel 4: both outlines over the enlarged scan.
    if let (Some(d), Some(z)) = (detail, zoom) {
        let _ = write!(s, "<g id=\"panel-detail\">\n");
        label(&mut s, detail_x, &format!("Detail, {} \u{00d7} {} px", n(d.width()), n(d.height())));
        let (ox, oy) = (detail_x - d.x0 * z, PANEL_Y - d.y0 * z);
        s += "<g clip-path=\"url(#detail-clip)\">\n";
        s += &scan_use(ox, oy, z, UNDERLAY_DETAIL);
        for (_, _, t, color) in &traced {
            if opts.fill {
                let _ = write!(
                    s,
                    "<path fill=\"none\" stroke=\"{color}\" stroke-width=\"1.4\" stroke-linejoin=\"round\" d=\"{}\"/>\n",
                    path_data(&(place(ox, oy, z) * (*t.path).clone()), 2)
                );
            } else {
                outline(&mut s, t.path, place(ox, oy, z), color, 1.4, 1.25);
            }
        }
        s += "</g>\n";
        for (line, (_, name, _, color)) in traced.iter().enumerate() {
            let y = PANEL_Y + dh + if line == 0 { CAPTION_1 } else { CAPTION_2 };
            let _ = write!(
                s,
                "<path d=\"M{} {}h18\" stroke=\"{color}\" stroke-width=\"1.6\"/>\n<text x=\"{}\" y=\"{}\" font-size=\"12\" fill=\"{QUIET}\">{name}</text>\n",
                n(detail_x),
                n(y - 4.0),
                n(detail_x + 25.0),
                n(y)
            );
        }
        s += "</g>\n";
    }

    s += "</g>\n</svg>\n";
    s
}

fn label(s: &mut String, x: f64, text: &str) {
    let _ = write!(s, "<text x=\"{}\" y=\"{}\" font-weight=\"600\">{}</text>\n", n(x), n(LABEL_Y), escape(text));
}

fn caption(s: &mut String, x: f64, panel_height: f64, line: usize, text: &str) {
    let y = PANEL_Y + panel_height + if line == 1 { CAPTION_1 } else { CAPTION_2 };
    let _ = write!(s, "<text x=\"{}\" y=\"{}\" font-size=\"12\" fill=\"{QUIET}\">{}</text>\n", n(x), n(y), escape(text));
}

/// How a font editor would mark an on-curve point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointKind {
    /// The outline turns here, or two straight lines meet.
    Corner,
    /// The outline passes through without a break in direction.
    Smooth,
}

/// The points of an outline as a font editor shows them.
#[derive(Clone, Debug, Default)]
pub struct Points {
    pub on_curve: Vec<(Point, PointKind)>,
    /// Each handle: the on-curve point it belongs to, then the off-curve point.
    pub handles: Vec<(Point, Point)>,
}

/// One segment as a cubic's four points, or a line's two.
#[derive(Clone, Copy)]
struct Seg {
    from: Point,
    controls: Option<(Point, Point)>,
    to: Point,
}

impl Seg {
    fn leaving(&self) -> Vec2 {
        let (a, b) = self.controls.unwrap_or((self.to, self.to));
        [a, b, self.to].iter().map(|p| *p - self.from).find(|v| v.hypot() > 1e-6).unwrap_or(Vec2::ZERO)
    }
    fn arriving(&self) -> Vec2 {
        let (a, b) = self.controls.unwrap_or((self.from, self.from));
        [b, a, self.from].iter().map(|p| self.to - *p).find(|v| v.hypot() > 1e-6).unwrap_or(Vec2::ZERO)
    }
}

/// Read the on-curve points and handles off a path of closed subpaths.
pub fn points(path: &BezPath) -> Points {
    let mut out = Points::default();
    let mut segs: Vec<Seg> = Vec::new();
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut flush = |segs: &mut Vec<Seg>, start: Point, at: Point| {
        if !segs.is_empty() && (at - start).hypot() > 1e-6 {
            segs.push(Seg { from: at, controls: None, to: start });
        }
        for (i, seg) in segs.iter().enumerate() {
            let before = &segs[(i + segs.len() - 1) % segs.len()];
            let (a, b) = (before.arriving(), seg.leaving());
            let turn = a.cross(b).atan2(a.dot(b)).to_degrees().abs();
            let curved = before.controls.is_some() || seg.controls.is_some();
            let kind = if curved && turn <= SMOOTH_DEGREES { PointKind::Smooth } else { PointKind::Corner };
            out.on_curve.push((seg.from, kind));
            if let Some((c1, c2)) = seg.controls {
                for (on, off) in [(seg.from, c1), (seg.to, c2)] {
                    if (off - on).hypot() > 1e-6 {
                        out.handles.push((on, off));
                    }
                }
            }
        }
        segs.clear();
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                flush(&mut segs, start, at);
                (start, at) = (p, p);
            }
            PathEl::LineTo(p) => {
                segs.push(Seg { from: at, controls: None, to: p });
                at = p;
            }
            PathEl::QuadTo(c, p) => {
                let (c1, c2) = (at + (c - at) * (2.0 / 3.0), p + (c - p) * (2.0 / 3.0));
                segs.push(Seg { from: at, controls: Some((c1, c2)), to: p });
                at = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                segs.push(Seg { from: at, controls: Some((c1, c2)), to: p });
                at = p;
            }
            PathEl::ClosePath => {
                flush(&mut segs, start, at);
                at = start;
            }
        }
    }
    flush(&mut segs, start, at);
    out
}

/// Draw `path` (scan pixels) through `to_figure` as a font editor would:
/// stroke, handles, off-curve rings, on-curve squares and discs. `size`
/// scales the markers, which are otherwise fixed in figure units.
fn outline(s: &mut String, path: &BezPath, to_figure: Affine, color: &str, stroke: f64, size: f64) {
    let pts = points(path);
    let _ = write!(
        s,
        "<path fill=\"none\" stroke=\"{color}\" stroke-width=\"{}\" stroke-linejoin=\"round\" d=\"{}\"/>\n",
        n(stroke),
        path_data(&(to_figure * path.clone()), 2)
    );
    if !pts.handles.is_empty() {
        let mut d = String::new();
        for (on, off) in &pts.handles {
            let (a, b) = (to_figure * *on, to_figure * *off);
            let _ = write!(d, "M{} {}L{} {}", n(a.x), n(a.y), n(b.x), n(b.y));
        }
        let _ = write!(s, "<path fill=\"none\" stroke=\"{color}\" stroke-width=\"0.6\" stroke-opacity=\"0.75\" d=\"{d}\"/>\n");
        let _ = write!(s, "<g fill=\"{BACKGROUND}\" stroke=\"{color}\" stroke-width=\"0.8\">\n");
        for (_, off) in &pts.handles {
            let p = to_figure * *off;
            let _ = write!(s, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>", n(p.x), n(p.y), n(1.5 * size));
        }
        s.push_str("\n</g>\n");
    }
    let _ = write!(s, "<g fill=\"{color}\">\n");
    let half = 2.1 * size;
    for (p, kind) in &pts.on_curve {
        let p = to_figure * *p;
        match kind {
            PointKind::Corner => {
                let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/>", n(p.x - half), n(p.y - half), n(half * 2.0), n(half * 2.0));
            }
            PointKind::Smooth => {
                let _ = write!(s, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>", n(p.x), n(p.y), n(half * 1.12));
            }
        }
    }
    s.push_str("\n</g>\n");
}

/// A number with at most two decimals and no trailing zeros.
fn n(v: f64) -> String {
    trim(format!("{v:.2}"))
}

/// As [`n`], with four decimals: scales need them over hundreds of pixels.
fn n4(v: f64) -> String {
    trim(format!("{v:.4}"))
}

fn trim(s: String) -> String {
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".to_string() } else { s }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The scan as an 8-bit grayscale PNG in a `data:` URI. The pixels are the
/// ones that were read: nothing is resampled or recoloured.
fn png_data_uri(scan: &Gray) -> String {
    let raw: Vec<u8> = scan.ink.iter().map(|&v| (255.0 * (1.0 - v.clamp(0.0, 1.0))).round() as u8).collect();
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Best, FilterType::Adaptive)
        .write_image(&raw, scan.width as u32, scan.height as u32, image::ExtendedColorType::L8)
        .expect("encoding a PNG into memory");
    format!("data:image/png;base64,{}", base64(&png))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let v = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    fn scan() -> Gray {
        let mut g = Gray::new(40, 50);
        for y in 10..40 {
            for x in 10..30 {
                g.ink[y * 40 + x] = 1.0;
            }
        }
        g
    }

    fn figure(opts: &FigureOptions) -> String {
        let square = Rect::new(10.0, 10.0, 30.0, 40.0).to_path(0.1);
        let round = kurbo::Ellipse::new((20.0, 25.0), (10.0, 15.0), 0.0).to_path(0.01);
        let a = Traced { path: &square, points: 4, scan_error: 0.01 };
        let b = Traced { path: &round, points: 4, scan_error: 0.2 };
        compare(&scan(), &a, &b, opts)
    }

    /// Every tag closes, in order, and attribute values hold no raw `<`.
    fn assert_well_formed(svg: &str) {
        let mut open: Vec<&str> = Vec::new();
        let mut rest = svg;
        while let Some(at) = rest.find('<') {
            let end = at + rest[at..].find('>').expect("unterminated tag");
            let tag = &rest[at + 1..end];
            assert!(!tag.contains('<'), "nested < in {tag:.40}");
            assert_eq!(tag.matches('"').count() % 2, 0, "unbalanced quotes in {tag:.40}");
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(open.pop(), Some(name), "mismatched </{name}>");
            } else if !tag.ends_with('/') {
                open.push(tag.split_whitespace().next().unwrap());
            }
            rest = &rest[end + 1..];
        }
        assert!(open.is_empty(), "unclosed: {open:?}");
        assert!(!rest.contains('&') || rest.trim().is_empty());
    }

    #[test]
    fn three_panels_one_image() {
        let svg = figure(&FigureOptions::default());
        assert_well_formed(&svg);
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        for id in ["panel-scan", "panel-potrace", "panel-glyph-tracer"] {
            assert_eq!(svg.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
        }
        assert!(!svg.contains("panel-detail"));
        // The scan is embedded once and shown three times.
        assert_eq!(svg.matches("<image ").count(), 1);
        assert_eq!(svg.matches("<use href=\"#scan\"").count(), 3);
        assert!(svg.contains("40 \u{00d7} 50 px"));
        assert!(svg.contains("scan error 0.0100"));
        // Nothing an <img> would refuse to load.
        assert!(!svg.contains("<script") && !svg.contains("http://fonts") && !svg.contains("@import"));
    }

    #[test]
    fn detail_adds_a_fourth_panel_and_fill_drops_the_points() {
        let svg = figure(&FigureOptions { fill: false, detail: Some(Rect::new(5.0, 5.0, 17.0, 17.0)) });
        assert_well_formed(&svg);
        assert_eq!(svg.matches("id=\"panel-detail\"").count(), 1);
        assert_eq!(svg.matches("<image ").count(), 1);
        assert_eq!(svg.matches("<use href=\"#scan\"").count(), 4);
        assert!(svg.contains("<circle"));

        let filled = figure(&FigureOptions { fill: true, detail: None });
        assert_well_formed(&filled);
        assert!(!filled.contains("<circle"));
        // Only the scan panel shows the scan.
        assert_eq!(filled.matches("<use href=\"#scan\"").count(), 1);
    }

    #[test]
    fn the_embedded_scan_is_the_scan() {
        let svg = figure(&FigureOptions::default());
        let b64 = svg.split("base64,").nth(1).unwrap().split('"').next().unwrap();
        let mut bytes = Vec::new();
        let mut acc = (0u32, 0u32);
        for c in b64.bytes().filter(|c| *c != b'=') {
            let v = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|a| *a == c).unwrap() as u32;
            acc = (acc.0 << 6 | v, acc.1 + 6);
            if acc.1 >= 8 {
                acc.1 -= 8;
                bytes.push((acc.0 >> acc.1) as u8);
            }
        }
        let back = Gray::from_bytes(&bytes).unwrap();
        assert_eq!((back.width, back.height), (40, 50));
        assert_eq!(back.ink, scan().ink);
    }

    #[test]
    fn points_tell_corners_from_smooth_points() {
        let square = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        let p = points(&square);
        assert_eq!(p.on_curve.len(), 4);
        assert!(p.on_curve.iter().all(|(_, k)| *k == PointKind::Corner));
        assert!(p.handles.is_empty());

        let circle = kurbo::Circle::new((0.0, 0.0), 10.0).to_path(0.01);
        let p = points(&circle);
        assert!(p.on_curve.len() >= 4);
        assert!(p.on_curve.iter().all(|(_, k)| *k == PointKind::Smooth));
        assert_eq!(p.handles.len(), p.on_curve.len() * 2);
    }
}
