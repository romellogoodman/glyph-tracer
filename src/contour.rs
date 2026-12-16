//! Sub-pixel iso-contours of the ink field.

use crate::Polyline;
use crate::gray::Gray;
use kurbo::Point;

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
///
/// Method: marching squares over the pixel-center samples of the (blurred)
/// ink field, padded with one ring of paper samples, with vertices placed by
/// linear interpolation along the cell edges. A sample is "ink" when its value
/// is strictly above the level. Saddle cells are resolved by the average of
/// the four corners (the bilinear value at the cell center), so two contours
/// can meet a cell but never cross in it.
///
/// Level: `opts.level` when given, else the midpoint of the paper and ink
/// levels of the UNBLURRED image (`Gray::levels`). The midpoint is where the
/// true edge of a blurred step sits, independent of the blur width. Caveat: a
/// hairline thinner than the scanner's blur never reaches full ink, so a
/// single global midpoint erodes it (or loses it). A locally adaptive level
/// would fix that; for now the level is global.
///
/// Output order: descending |signed area|; ties keep scan order (top to
/// bottom, left to right, of each contour's first crossed grid edge). Each
/// polyline starts at that first crossed edge. Vertices are only deduplicated
/// (consecutive points closer than 1e-6), never simplified or smoothed.
pub fn trace(img: &Gray, opts: &ContourOptions) -> Contours {
    let level = match opts.level {
        Some(l) => l,
        None => {
            let (paper, ink) = img.levels();
            0.5 * (paper + ink)
        }
    };
    // Padding is 0, so the level must be >= 0 for the padding to be paper.
    let level = if level.is_finite() { level.max(0.0) } else { 0.5 };
    if img.width == 0 || img.height == 0 {
        return Contours { level, polylines: Vec::new() };
    }

    let blurred;
    let field = if opts.blur_sigma > 0.0 {
        blurred = img.blur(opts.blur_sigma);
        &blurred
    } else {
        img
    };

    // Padded sample grid: padded (x, y) is image pixel (x - 1, y - 1), whose
    // sample sits at image position (x - 0.5, y - 0.5).
    let (w, h) = (field.width, field.height);
    let (pw, ph) = (w + 2, h + 2);
    let mut p = vec![0.0f32; pw * ph];
    for y in 0..h {
        p[(y + 1) * pw + 1..(y + 1) * pw + 1 + w].copy_from_slice(&field.ink[y * w..(y + 1) * w]);
    }

    // Every grid edge has an id: 2 * (y * pw + x) for the horizontal edge from
    // sample (x, y) to (x + 1, y), and that plus 1 for the vertical edge from
    // (x, y) to (x, y + 1). Segments are directed with ink on the right hand
    // (seen on screen, y down), which makes outer boundaries wind with
    // positive shoelace area in image coordinates. Each crossed edge is then
    // the start of exactly one segment, so the whole contour set is the
    // permutation `next` over crossed edges.
    const NONE: u32 = u32::MAX;
    assert!(2 * pw * ph < NONE as usize, "image too large to contour");
    let mut next = vec![NONE; 2 * pw * ph];
    for y in 0..ph - 1 {
        let (r0, r1) = (y * pw, (y + 1) * pw);
        let mut left = (p[r0] > level) as u8 | ((p[r1] > level) as u8) << 3;
        for x in 0..pw - 1 {
            let (tr, br) = (p[r0 + x + 1] > level, p[r1 + x + 1] > level);
            // bits: 1 = top-left, 2 = top-right, 4 = bottom-right, 8 = bottom-left
            let case = left | (tr as u8) << 1 | (br as u8) << 2;
            left = (tr as u8) | (br as u8) << 3;
            if case == 0 || case == 15 {
                continue;
            }
            let t = (2 * (r0 + x)) as u32;
            let b = (2 * (r1 + x)) as u32;
            let l = t + 1;
            let r = t + 3;
            let mut link = |from: u32, to: u32| next[from as usize] = to;
            match case {
                1 => link(t, l),
                2 => link(r, t),
                4 => link(b, r),
                8 => link(l, b),
                3 => link(r, l),
                6 => link(b, t),
                12 => link(l, r),
                9 => link(t, b),
                14 => link(l, t),
                13 => link(t, r),
                11 => link(r, b),
                7 => link(b, l),
                5 | 10 => {
                    let center = 0.25 * (p[r0 + x] + p[r0 + x + 1] + p[r1 + x] + p[r1 + x + 1]);
                    match (case, center > level) {
                        // ink corners joined through the center
                        (5, true) => {
                            link(t, r);
                            link(b, l);
                        }
                        (5, false) => {
                            link(t, l);
                            link(b, r);
                        }
                        (_, true) => {
                            link(l, t);
                            link(r, b);
                        }
                        (_, false) => {
                            link(r, t);
                            link(l, b);
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
    }

    let vertex = |e: u32| -> Point {
        let idx = (e / 2) as usize;
        let (x, y) = ((idx % pw) as f64, (idx / pw) as f64);
        let a = p[idx];
        let b = if e % 2 == 0 { p[idx + 1] } else { p[idx + pw] };
        let t = ((level - a) as f64 / (b - a) as f64).clamp(0.0, 1.0);
        if e % 2 == 0 { Point::new(x - 0.5 + t, y - 0.5) } else { Point::new(x - 0.5, y - 0.5 + t) }
    };

    const EPS2: f64 = 1e-12; // (1e-6)^2
    let mut found: Vec<(f64, Polyline)> = Vec::new();
    for start in 0..next.len() {
        if next[start] == NONE {
            continue;
        }
        let mut poly: Polyline = Vec::new();
        let mut e = start as u32;
        loop {
            let n = next[e as usize];
            debug_assert!(n != NONE, "open contour");
            if n == NONE {
                break;
            }
            next[e as usize] = NONE;
            let v = vertex(e);
            if poly.last().is_none_or(|q: &Point| (*q - v).hypot2() >= EPS2) {
                poly.push(v);
            }
            e = n;
            if e as usize == start {
                break;
            }
        }
        while poly.len() > 1 && (poly[0] - poly[poly.len() - 1]).hypot2() < EPS2 {
            poly.pop();
        }
        if poly.len() < 3 {
            continue;
        }
        let area = signed_area(&poly);
        if area.abs() < opts.min_area {
            continue;
        }
        found.push((area, poly));
    }
    // Stable sort: equal areas keep scan order.
    found.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    Contours { level, polylines: found.into_iter().map(|(_, poly)| poly).collect() }
}

/// Shoelace signed area of a closed polyline. In image coordinates (y down)
/// this is positive for a contour that runs clockwise on screen.
fn signed_area(poly: &[Point]) -> f64 {
    let n = poly.len();
    let mut acc = 0.0;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        acc += a.x * b.y - b.x * a.y;
    }
    0.5 * acc
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn opts(level: Option<f32>, blur: f32, min_area: f64) -> ContourOptions {
        ContourOptions { level, blur_sigma: blur, min_area }
    }

    /// Ink field whose pixel values are the box-filtered coverage of `inside`,
    /// estimated with n x n supersampling.
    fn coverage(w: usize, h: usize, n: usize, inside: impl Fn(f64, f64) -> bool) -> Gray {
        let mut g = Gray::new(w, h);
        for j in 0..h {
            for i in 0..w {
                let mut hits = 0;
                for sy in 0..n {
                    for sx in 0..n {
                        let x = i as f64 + (sx as f64 + 0.5) / n as f64;
                        let y = j as f64 + (sy as f64 + 0.5) / n as f64;
                        hits += inside(x, y) as usize;
                    }
                }
                g.ink[j * w + i] = hits as f32 / (n * n) as f32;
            }
        }
        g
    }

    fn disc(r: f64) -> (Gray, f64, f64) {
        let (cx, cy) = (32.37, 30.81);
        (coverage(64, 64, 16, |x, y| (x - cx).hypot(y - cy) < r), cx, cy)
    }

    /// (max radial error, rms radial error, relative area error)
    fn disc_errors(level: Option<f32>, blur: f32) -> (f64, f64, f64) {
        let r = 20.3;
        let (g, cx, cy) = disc(r);
        let c = trace(&g, &opts(level, blur, 4.0));
        assert_eq!(c.polylines.len(), 1);
        let poly = &c.polylines[0];
        let errs: Vec<f64> = poly.iter().map(|p| (p.x - cx).hypot(p.y - cy) - r).collect();
        let max = errs.iter().fold(0.0f64, |m, e| m.max(e.abs()));
        let rms = (errs.iter().map(|e| e * e).sum::<f64>() / errs.len() as f64).sqrt();
        let area = signed_area(poly);
        assert!(area > 0.0, "outer boundary must have positive area");
        (max, rms, (area - PI * r * r) / (PI * r * r))
    }

    #[test]
    fn disc_is_subpixel_accurate() {
        // Unblurred box coverage is not linear in edge distance on oblique
        // edges, so linear interpolation is off by up to ~0.1 px there even at
        // level exactly 0.5 (measured 0.101). That is the test signal's
        // limit, not a tracing error: the area is right to a few ppm.
        let (max, rms, area) = disc_errors(None, 0.0);
        println!("disc blur 0:   max {max:.4} px, rms {rms:.4} px, area {:+.4}%", area * 100.0);
        assert!(max < 0.12, "max radial error {max}");
        assert!(rms < 0.06, "rms radial error {rms}");
        assert!(area.abs() < 0.005, "area error {area}");
        let (max, rms, area) = disc_errors(Some(0.5), 0.0);
        println!("disc L=0.5:    max {max:.4} px, rms {rms:.4} px, area {:+.4}%", area * 100.0);
        assert!(max < 0.12 && area.abs() < 0.0005, "max {max}, area {area}");
        // The default blur smooths the coverage ramp and improves the fit.
        let (max, rms, area) = disc_errors(None, 0.6);
        println!("disc blur 0.6: max {max:.4} px, rms {rms:.4} px, area {:+.4}%", area * 100.0);
        assert!(max < 0.08, "max radial error {max} with blur");
        assert!(area.abs() < 0.005, "area error {area} with blur");
    }

    #[test]
    fn default_level_is_midpoint_of_paper_and_ink() {
        // Gray paper at 0.1, weak ink at 0.7: the edge belongs at 0.4.
        let mut g = coverage(64, 64, 8, |x, y| (x - 32.0).hypot(y - 32.0) < 20.0);
        g.ink.iter_mut().for_each(|v| *v = 0.1 + 0.6 * *v);
        let c = trace(&g, &opts(None, 0.0, 4.0));
        assert!((c.level - 0.4).abs() < 0.02, "level {}", c.level);
        let area = signed_area(&c.polylines[0]);
        assert!((area / (PI * 400.0) - 1.0).abs() < 0.01, "area {area}");
    }

    #[test]
    fn ring_has_positive_outer_and_negative_hole() {
        let (cx, cy) = (40.4, 39.7);
        let g = coverage(80, 80, 8, |x, y| {
            let d = (x - cx).hypot(y - cy);
            d < 25.0 && d > 12.0
        });
        let c = trace(&g, &ContourOptions::default());
        assert_eq!(c.polylines.len(), 2);
        let (outer, hole) = (signed_area(&c.polylines[0]), signed_area(&c.polylines[1]));
        assert!((outer / (PI * 625.0) - 1.0).abs() < 0.01, "outer {outer}");
        assert!((hole / (-PI * 144.0) - 1.0).abs() < 0.01, "hole {hole}");
    }

    #[test]
    fn rectangle_touching_border_closes() {
        let mut g = Gray::new(30, 30);
        for y in 5..15 {
            for x in 0..10 {
                g.ink[y * 30 + x] = 1.0;
            }
        }
        let c = trace(&g, &opts(None, 0.0, 4.0));
        assert_eq!(c.polylines.len(), 1);
        let poly = &c.polylines[0];
        // The 10 x 10 square with its four corners chamfered by marching squares.
        assert!((signed_area(poly) - 99.5).abs() < 1e-6, "area {}", signed_area(poly));
        let min_x = poly.iter().fold(f64::MAX, |m, p| m.min(p.x));
        assert!(min_x.abs() < 1e-6, "left side sits on the image border, got {min_x}");
        // Fully inked image: one contour around the whole image.
        let full = Gray { width: 8, height: 6, ink: vec![1.0; 48] };
        let c = trace(&full, &opts(Some(0.5), 0.0, 4.0));
        assert_eq!(c.polylines.len(), 1);
        assert!((signed_area(&c.polylines[0]) - 47.5).abs() < 1e-6);
    }

    #[test]
    fn speck_is_dropped_by_min_area() {
        let mut g = Gray::new(20, 20);
        g.ink[10 * 20 + 10] = 1.0;
        assert!(trace(&g, &opts(Some(0.5), 0.0, 4.0)).polylines.is_empty());
        let kept = trace(&g, &opts(Some(0.5), 0.0, 0.0));
        assert_eq!(kept.polylines.len(), 1);
        assert!((signed_area(&kept.polylines[0]) - 0.5).abs() < 1e-9);
    }

    fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
        let o = |p: Point, q: Point, r: Point| (q - p).cross(r - p);
        let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
        let e = 1e-9;
        ((d1 > e && d2 < -e) || (d1 < -e && d2 > e)) && ((d3 > e && d4 < -e) || (d3 < -e && d4 > e))
    }

    /// Number of grid edges (padded grid) whose ends straddle the level.
    fn crossed_edges(g: &Gray, level: f32) -> usize {
        let (w, h) = (g.width as i64, g.height as i64);
        let mut n = 0;
        for y in -1..=h {
            for x in -1..=w {
                let a = g.get(x, y) > level;
                n += (x < w && a != (g.get(x + 1, y) > level)) as usize;
                n += (y < h && a != (g.get(x, y + 1) > level)) as usize;
            }
        }
        n
    }

    #[test]
    fn saddles_give_closed_non_crossing_contours() {
        // Deterministic noisy checkerboard: nearly every cell is a saddle.
        let (w, h) = (17, 13);
        let mut g = Gray::new(w, h);
        let mut state = 0x2545f491u32;
        for j in 0..h {
            for i in 0..w {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32;
                let base = if (i + j) % 2 == 0 { 0.75 } else { 0.05 };
                g.ink[j * w + i] = base + 0.2 * noise;
            }
        }
        // 0.3: mostly separate blobs; 0.45: mixed; 0.6: mostly joined through centers.
        for level in [0.3f32, 0.45, 0.6] {
            let c = trace(&g, &opts(Some(level), 0.0, 0.0));
            assert!(!c.polylines.is_empty());
            // Every crossed edge is on exactly one contour: nothing open, nothing reused.
            let total: usize = c.polylines.iter().map(|p| p.len()).sum();
            assert_eq!(total, crossed_edges(&g, level), "level {level}");
            let mut segs = Vec::new();
            for poly in &c.polylines {
                assert!(poly.len() >= 3);
                for i in 0..poly.len() {
                    segs.push((poly[i], poly[(i + 1) % poly.len()]));
                }
            }
            for i in 0..segs.len() {
                for j in i + 1..segs.len() {
                    assert!(
                        !segments_cross(segs[i].0, segs[i].1, segs[j].0, segs[j].1),
                        "crossing at level {level}: {:?} x {:?}",
                        segs[i],
                        segs[j]
                    );
                }
            }
            // Ink area from the contours must be positive and sorted by |area|.
            let areas: Vec<f64> = c.polylines.iter().map(|p| signed_area(p)).collect();
            assert!(areas.iter().sum::<f64>() > 0.0);
            assert!(areas.windows(2).all(|a| a[0].abs() >= a[1].abs()));
        }
    }

    #[test]
    fn output_is_deterministic() {
        let (g, _, _) = disc(11.7);
        let (a, b) = (trace(&g, &ContourOptions::default()), trace(&g, &ContourOptions::default()));
        assert_eq!(a.polylines, b.polylines);
    }

    #[test]
    fn empty_and_blank_images() {
        assert!(trace(&Gray::new(0, 0), &ContourOptions::default()).polylines.is_empty());
        assert!(trace(&Gray::new(16, 16), &ContourOptions::default()).polylines.is_empty());
    }

    /// `cargo test --release contour::tests::timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn timing() {
        let g = coverage(600, 600, 4, |x, y| {
            let d = (x - 300.3).hypot(y - 299.6);
            (d < 280.0 && d > 150.0) || d < 60.0 || ((x / 7.0).sin() * (y / 9.0).cos() > 0.8)
        });
        for o in [ContourOptions::default(), opts(Some(0.5), 0.0, 4.0)] {
            let t = std::time::Instant::now();
            let mut verts = 0;
            for _ in 0..20 {
                verts = trace(&g, &o).polylines.iter().map(|p| p.len()).sum();
            }
            println!("600x600 blur {}: {:?} per trace, {verts} vertices", o.blur_sigma, t.elapsed() / 20);
        }
    }
}
