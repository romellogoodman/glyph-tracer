use super::target::Target;
use super::*;
use crate::raster;
use kurbo::{BezPath, CubicBez, ParamCurve, PathEl, PathSeg, Point, Rect, Shape, Vec2};

const PAPER: f32 = 0.08;
const INK: f32 = 0.9;

/// A scan of `shape`: exact coverage, paper and ink levels, a Gaussian blur
/// of `sigma` pixels, and `noise` of uniform texture (deterministic).
fn scan(shape: &BezPath, w: usize, h: usize, sigma: f32, noise: f32) -> Gray {
    let cov = raster::coverage(shape, w, h);
    let mut img = Gray::new(w, h);
    for (v, c) in img.ink.iter_mut().zip(&cov) {
        *v = PAPER + (INK - PAPER) * c;
    }
    let mut img = img.blur(sigma);
    let mut state = 0x2545f491u32;
    for v in img.ink.iter_mut() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *v = (*v + noise * ((state >> 8) as f32 / (1u32 << 24) as f32 - 0.5)).clamp(0.0, 1.0);
    }
    img
}

/// The level half-way between the paper and ink the scans are made with.
/// (The automatic level comes from the image's histogram, which on a small
/// synthetic crop is not quite half-way; these tests are about `refine`.)
const LEVEL: f32 = 0.5 * (PAPER + INK);

fn level(_: &Gray) -> f32 {
    LEVEL
}

/// A circle of four cubics with points at the compass points.
fn circle(c: Point, r: f64, clockwise: bool) -> BezPath {
    let k = 0.5522847498 * r;
    let s = if clockwise { 1.0 } else { -1.0 };
    let p = |x: f64, y: f64| Point::new(c.x + x, c.y + s * y);
    let mut path = BezPath::new();
    path.move_to(p(r, 0.0));
    path.curve_to(p(r, k), p(k, r), p(0.0, r));
    path.curve_to(p(-k, r), p(-r, k), p(-r, 0.0));
    path.curve_to(p(-r, -k), p(-k, -r), p(0.0, -r));
    path.curve_to(p(k, -r), p(r, -k), p(r, 0.0));
    path.close_path();
    path
}

fn polygon(pts: &[(f64, f64)]) -> BezPath {
    let mut path = BezPath::new();
    path.move_to(pts[0]);
    pts[1..].iter().for_each(|&p| path.line_to(p));
    path.close_path();
    path
}

fn mean_radius(path: &BezPath, c: Point) -> f64 {
    let mut sum = 0.0;
    let mut n = 0;
    for seg in path.segments() {
        for i in 0..32 {
            sum += seg.eval(i as f64 / 32.0).distance(c);
            n += 1;
        }
    }
    sum / n as f64
}

/// The on-curve points of a path, one per segment.
fn points(path: &BezPath) -> Vec<Point> {
    path.segments().map(|s| s.start()).collect()
}

fn kinds(path: &BezPath) -> Vec<u8> {
    path.elements()
        .iter()
        .map(|el| match el {
            PathEl::MoveTo(_) => b'M',
            PathEl::LineTo(_) => b'L',
            PathEl::QuadTo(..) => b'Q',
            PathEl::CurveTo(..) => b'C',
            PathEl::ClosePath => b'Z',
        })
        .collect()
}

/// The refine objective of `path`, computed with the scoring rasteriser.
fn objective(path: &BezPath, img: &Gray, mask: Option<&Gray>, opts: &RefineOptions, sigma: f32) -> f64 {
    let cov = raster::coverage(path, img.width, img.height);
    let mut target = Target::new(&crate::gray::Counted::new(img), mask, level(img), Some(opts.ramp_sigma.unwrap_or(sigma)), &[]);
    (0..cov.len()).filter_map(|i| target.at(i).map(|t| ((cov[i] - t) as f64).powi(2))).sum()
}

/// A letter-like test shape: a bowl with a counter beside a stem with a
/// slanted top, so there are lines, corners, extrema and smooth joins.
fn letter() -> BezPath {
    let mut path = polygon(&[(12.3, 9.6), (21.8, 6.2), (21.8, 70.4), (12.3, 70.4)]);
    for el in circle(Point::new(40.2, 50.7), 19.6, true).elements() {
        path.push(*el);
    }
    for el in circle(Point::new(40.2, 50.7), 11.3, false).elements() {
        path.push(*el);
    }
    path
}

fn fitted(img: &Gray, tolerance: Option<f64>) -> crate::Trace {
    let mut opts = crate::TraceOptions::default();
    opts.refine.enabled = false;
    opts.fit.tolerance = tolerance;
    opts.contour.level = Some(LEVEL);
    crate::trace_glyph(img, None, &opts)
}

#[test]
fn a_disc_drawn_too_large_comes_back_to_its_radius() {
    let (c, r) = (Point::new(30.3, 29.6), 20.0);
    let img = scan(&circle(c, r, true), 60, 60, 1.0, 0.0);
    let start = circle(c, r + 0.3, true);
    let (out, stats) = refine_with_stats(&start, &img, None, level(&img), &RefineOptions::default());
    let got = mean_radius(&out, c);
    assert!((got - r).abs() < 0.04, "radius {got:.3}, want {r}");
    assert!((stats.sigma - 1.0).abs() < 0.2, "measured ramp width {}", stats.sigma);
    assert!(stats.gain > 0.0);
}

#[test]
fn a_displaced_edge_of_a_rectangle_returns() {
    // Edges at different places on the pixel grid, on purpose.
    let truth = Rect::new(10.3, 8.75, 40.6, 30.2);
    let img = scan(&truth.to_path(0.1), 52, 40, 1.0, 0.0);
    let start = polygon(&[(10.7, 8.75), (40.6, 8.75), (40.6, 30.2), (10.7, 30.2)]);
    let out = refine(&start, &img, None, level(&img), &RefineOptions::default());
    let p = points(&out);
    assert_eq!(kinds(&out), kinds(&start));
    for (edge, want) in [(0.5 * (p[0].x + p[3].x), truth.x0), (0.5 * (p[1].x + p[2].x), truth.x1)] {
        assert!((edge - want).abs() < 0.06, "vertical edge at {edge:.3}, want {want}");
    }
    for (edge, want) in [(0.5 * (p[0].y + p[1].y), truth.y0), (0.5 * (p[2].y + p[3].y), truth.y1)] {
        assert!((edge - want).abs() < 0.06, "horizontal edge at {edge:.3}, want {want}");
    }
}

/// Why the scan is put through the ramp curve before it is compared: against
/// the raw scan, an edge a quarter of a pixel off a pixel centre is drawn
/// toward the centre.
#[test]
fn the_raw_scan_pulls_edges_toward_pixel_centres_and_the_target_does_not() {
    let truth = Rect::new(10.25, 8.75, 40.75, 30.25);
    let img = scan(&truth.to_path(0.1), 52, 40, 1.0, 0.0);
    let start = truth.to_path(0.1);
    let worst = |opts: &RefineOptions| {
        let p = points(&refine(&start, &img, None, level(&img), opts));
        let got = [0.5 * (p[0].x + p[3].x), 0.5 * (p[1].x + p[2].x), 0.5 * (p[0].y + p[1].y), 0.5 * (p[2].y + p[3].y)];
        let mut want = [truth.x0, truth.x1, truth.y0, truth.y1];
        // kurbo's rectangle path may start at another corner; match by value.
        let mut got = got;
        got.sort_by(|a, b| a.total_cmp(b));
        want.sort_by(|a, b| a.total_cmp(b));
        got.iter().zip(want).map(|(g, w)| (g - w).abs()).fold(0.0, f64::max)
    };
    let honest = worst(&RefineOptions::default());
    let raw = worst(&RefineOptions { ramp_sigma: Some(0.0), ..RefineOptions::default() });
    assert!(honest < 0.05, "against the target the edges are {honest:.3} px off");
    assert!(raw > 0.1, "against the raw scan the edges are only {raw:.3} px off");
}

#[test]
fn a_three_pixel_bar_keeps_its_thickness() {
    let truth = Rect::new(8.2, 20.4, 60.7, 23.4);
    let img = scan(&truth.to_path(0.1), 70, 44, 1.0, 0.02);
    let fit = fitted(&img, None);
    let out = refine(&fit.path, &img, None, fit.level, &RefineOptions::default());
    // Thickness: area over length, away from the round ends.
    let thickness = |path: &BezPath| {
        let cov = raster::coverage(path, 70, 44);
        (0..44).map(|y| (20..50).map(|x| cov[y * 70 + x] as f64).sum::<f64>()).sum::<f64>() / 30.0
    };
    let (before, after) = (thickness(&fit.path), thickness(&out));
    assert!((after - before).abs() < 0.15, "thickness went from {before:.3} to {after:.3}");
    assert!((after - 3.0).abs() < 0.3, "thickness {after:.3}, the bar is 3 px");
}

#[test]
fn refinement_never_raises_the_objective() {
    for (sigma, noise, tolerance) in [(0.8, 0.0, None), (1.0, 0.06, None), (1.3, 0.1, Some(1.5)), (0.6, 0.15, Some(2.5))] {
        let img = scan(&letter(), 70, 80, sigma, noise);
        let fit = fitted(&img, tolerance);
        for ramp_sigma in [None, Some(0.0)] {
            let opts = RefineOptions { ramp_sigma, ..RefineOptions::default() };
            let (out, stats) = refine_with_stats(&fit.path, &img, None, fit.level, &opts);
            let before = objective(&fit.path, &img, None, &opts, stats.sigma);
            let after = objective(&out, &img, None, &opts, stats.sigma);
            assert!(after <= before + 1e-3, "objective rose from {before:.4} to {after:.4} (scan blur {sigma}, ramp {ramp_sigma:?})");
            // An independent rendering finds at least the gain the solver
            // claims (its own figure is net of the pull back to the fit).
            let found = before - after;
            assert!(found >= 0.98 * stats.gain - 0.02 && found <= 1.5 * stats.gain + 0.05, "gain {} vs {found}", stats.gain);
        }
    }
}

#[test]
fn a_loose_fit_is_brought_closer_to_the_shape() {
    let shape = letter();
    let img = scan(&shape, 70, 80, 1.0, 0.04);
    let fit = fitted(&img, Some(2.0));
    let out = refine(&fit.path, &img, None, fit.level, &RefineOptions::default());
    let truth = raster::coverage(&shape, 70, 80);
    let miss = |path: &BezPath| -> f64 {
        raster::coverage(path, 70, 80).iter().zip(&truth).map(|(a, b)| (a - b).abs() as f64).sum()
    };
    let (before, after) = (miss(&fit.path), miss(&out));
    // (The fit itself starts closer since curve corners are put where the
    // curve meets the other side: 20.0 px, from 26.1; refine ends at 16.3, from 20.7.)
    assert!(after < 0.85 * before, "area between outline and shape: {before:.2} px before, {after:.2} px after");
}

fn handles(path: &BezPath) -> Vec<(Option<Vec2>, Option<Vec2>)> {
    let segs: Vec<PathSeg> = path.segments().collect();
    // Subpaths are told apart by where a segment does not start at the last one's end.
    let mut out = Vec::new();
    let mut first = 0;
    for i in 0..segs.len() {
        let last = i + 1 == segs.len() || segs[i + 1].start().distance(segs[i].end()) > 1e-9;
        if last {
            for k in first..=i {
                let prev = if k == first { i } else { k - 1 };
                let inh = match segs[prev] {
                    PathSeg::Cubic(CubicBez { p2, p3, .. }) => Some(p2 - p3),
                    _ => None,
                };
                let outh = match segs[k] {
                    PathSeg::Cubic(CubicBez { p0, p1, .. }) => Some(p1 - p0),
                    _ => None,
                };
                out.push((inh, outh));
            }
            first = i + 1;
        }
    }
    out
}

#[test]
fn structure_is_untouched() {
    for (sigma, noise, tolerance) in [(1.0, 0.05, None), (1.2, 0.1, Some(1.5))] {
        let img = scan(&letter(), 70, 80, sigma, noise);
        let fit = fitted(&img, tolerance);
        let out = refine(&fit.path, &img, None, fit.level, &RefineOptions::default());
        assert_ne!(out.elements(), fit.path.elements(), "refine did something");
        assert_eq!(kinds(&out), kinds(&fit.path), "same elements in the same order");
        let (before, after) = (handles(&fit.path), handles(&out));
        assert_eq!(before.len(), after.len());
        let (mut extrema, mut smooth) = (0, 0);
        for (b, a) in before.iter().zip(&after) {
            for (hb, ha) in [(b.0, a.0), (b.1, a.1)] {
                let (Some(hb), Some(ha)) = (hb, ha) else { continue };
                // Exactly horizontal or vertical stays exactly so, pointing the same way.
                if hb.y == 0.0 {
                    assert!(ha.y.abs() < 1e-9 && ha.x * hb.x > 0.0, "horizontal handle became {ha:?}");
                    extrema += 1;
                }
                if hb.x == 0.0 {
                    assert!(ha.x.abs() < 1e-9 && ha.y * hb.y > 0.0, "vertical handle became {ha:?}");
                    extrema += 1;
                }
                assert!(ha.hypot() >= 0.49 * hb.hypot() && ha.hypot() <= 1.61 * hb.hypot());
            }
            if let ((Some(ib), Some(ob)), (Some(ia), Some(oa))) = (*b, *a) {
                let bend = |i: Vec2, o: Vec2| (i.cross(o) / (i.hypot() * o.hypot())).abs();
                if bend(ib, ob) < 1e-9 && ib.dot(ob) < 0.0 {
                    assert!(bend(ia, oa) < 1e-9 && ia.dot(oa) < 0.0, "a smooth join is no longer collinear");
                    smooth += 1;
                }
            }
        }
        assert!(extrema >= 8 && smooth >= 4, "the test shape has extrema ({extrema}) and smooth joins ({smooth})");
        // Winding and contour count: the signed area of each subpath keeps its sign.
        let areas = |p: &BezPath| -> Vec<bool> {
            let mut out = Vec::new();
            let mut cur = BezPath::new();
            for el in p.elements() {
                cur.push(*el);
                if matches!(el, PathEl::ClosePath) {
                    out.push(cur.area() > 0.0);
                    cur = BezPath::new();
                }
            }
            out
        };
        assert_eq!(areas(&out), areas(&fit.path));
        // No point strays further than the cap.
        for (a, b) in points(&out).iter().zip(points(&fit.path)) {
            assert!(a.distance(b) <= RefineOptions::default().max_move + 1e-9);
        }
    }
}

#[test]
fn a_line_into_a_curve_stays_tangent() {
    // A stadium: two straight sides joined by half circles.
    let (r, k) = (12.0, 0.5522847498 * 12.0);
    let (x0, x1, cy) = (20.4, 52.7, 24.3);
    let mut shape = BezPath::new();
    shape.move_to((x0, cy - r));
    shape.line_to((x1, cy - r));
    shape.curve_to((x1 + k, cy - r), (x1 + r, cy - k), (x1 + r, cy));
    shape.curve_to((x1 + r, cy + k), (x1 + k, cy + r), (x1, cy + r));
    shape.line_to((x0, cy + r));
    shape.curve_to((x0 - k, cy + r), (x0 - r, cy + k), (x0 - r, cy));
    shape.curve_to((x0 - r, cy - k), (x0 - k, cy - r), (x0, cy - r));
    shape.close_path();
    let img = scan(&shape, 76, 50, 1.0, 0.03);
    // Start from the shape turned a little, so no handle is exactly
    // horizontal and the handles beside the lines have to follow them.
    let mut start = shape.clone();
    start.apply_affine(kurbo::Affine::rotate_about(0.02, Point::new(36.0, cy)));
    let out = refine(&start, &img, None, level(&img), &RefineOptions::default());
    let segs: Vec<PathSeg> = out.segments().collect();
    let mut joins = 0;
    for i in 0..segs.len() {
        let (a, b) = (segs[i], segs[(i + 1) % segs.len()]);
        let (da, db) = match (a, b) {
            (PathSeg::Line(l), PathSeg::Cubic(c)) => (l.p1 - l.p0, c.p1 - c.p0),
            (PathSeg::Cubic(c), PathSeg::Line(l)) => (c.p3 - c.p2, l.p1 - l.p0),
            _ => continue,
        };
        assert!((da.cross(db) / (da.hypot() * db.hypot())).abs() < 1e-9 && da.dot(db) > 0.0);
        joins += 1;
    }
    assert_eq!(joins, 4);
    // And it came back: the straight sides are level again.
    let top = segs.iter().find_map(|s| if let PathSeg::Line(l) = s { Some(*l) } else { None }).unwrap();
    assert!((top.p0.y - top.p1.y).abs() < 0.1, "the side still slopes: {top:?}");
}

#[test]
fn ink_outside_the_mask_pulls_nothing() {
    // Two bars; the mask knows only the upper one. Both are drawn 0.4 px too tall.
    let (upper, lower) = (Rect::new(10.3, 8.6, 50.4, 16.3), Rect::new(10.3, 30.6, 50.4, 38.3));
    let mut shape = upper.to_path(0.1);
    lower.to_path(0.1).elements().iter().for_each(|el| shape.push(*el));
    let img = scan(&shape, 60, 48, 1.0, 0.0);
    let mut mask = Gray::new(60, 48);
    for (m, c) in mask.ink.iter_mut().zip(raster::coverage(&upper.to_path(0.1), 60, 48)) {
        *m = if c > 0.5 { 1.0 } else { 0.0 };
    }
    let grow = |r: Rect| polygon(&[(r.x0, r.y0 - 0.4), (r.x1, r.y0 - 0.4), (r.x1, r.y1), (r.x0, r.y1)]);
    let mut start = grow(upper);
    grow(lower).elements().iter().for_each(|el| start.push(*el));
    let out = refine(&start, &img, Some(&mask), level(&img), &RefineOptions::default());
    let (p, q) = (points(&out), points(&start));
    assert!((p[0].y - upper.y0).abs() < 0.12, "the masked bar's top went to {:.3}", p[0].y);
    for k in 4..8 {
        assert!(p[k].distance(q[k]) < 1e-9, "a point of the other bar moved");
    }
    // Without the mask the other bar is refined like the first.
    let free = points(&refine(&start, &img, None, level(&img), &RefineOptions::default()));
    assert!((free[4].y - lower.y0).abs() < 0.12);
}

#[test]
fn a_ring_keeps_its_hole() {
    let c = Point::new(32.4, 31.7);
    let mut shape = circle(c, 22.0, true);
    circle(c, 12.0, false).elements().iter().for_each(|el| shape.push(*el));
    let img = scan(&shape, 64, 64, 0.9, 0.03);
    let mut start = circle(c, 22.4, true);
    circle(c, 11.6, false).elements().iter().for_each(|el| start.push(*el));
    let out = refine(&start, &img, None, level(&img), &RefineOptions::default());
    let els = out.elements();
    let outer = BezPath::from_vec(els[..6].to_vec());
    let inner = BezPath::from_vec(els[6..].to_vec());
    assert!((mean_radius(&outer, c) - 22.0).abs() < 0.06, "outer radius {:.3}", mean_radius(&outer, c));
    assert!((mean_radius(&inner, c) - 12.0).abs() < 0.08, "inner radius {:.3}", mean_radius(&inner, c));
    assert!(outer.area() * inner.area() < 0.0, "the hole still winds the other way");
}

#[test]
fn what_cannot_be_refined_comes_back_as_it_was() {
    let img = scan(&letter(), 70, 80, 1.0, 0.0);
    let lv = level(&img);
    let opts = RefineOptions::default();
    let fit = fitted(&img, None);
    // Switched off.
    let off = RefineOptions { enabled: false, ..opts.clone() };
    assert_eq!(refine(&fit.path, &img, None, lv, &off).elements(), fit.path.elements());
    // Nothing to refine.
    assert!(refine(&BezPath::new(), &img, None, lv, &opts).elements().is_empty());
    // A mask of another size.
    let small = Gray::new(10, 10);
    assert_eq!(refine(&fit.path, &img, Some(&small), lv, &opts).elements(), fit.path.elements());
    // An open subpath and a quadratic are left alone; the rest is still refined.
    let mut mixed = BezPath::new();
    mixed.move_to((3.0, 3.0));
    mixed.line_to((6.0, 3.0));
    mixed.line_to((6.0, 5.0));
    mixed.move_to((60.0, 3.0));
    mixed.quad_to((66.0, 3.0), (66.0, 8.0));
    mixed.line_to((60.0, 8.0));
    mixed.close_path();
    let n = mixed.elements().len();
    fit.path.elements().iter().for_each(|el| mixed.push(*el));
    let out = refine(&mixed, &img, None, lv, &opts);
    assert_eq!(&out.elements()[..n], &mixed.elements()[..n]);
    assert_ne!(&out.elements()[n..], &mixed.elements()[n..]);
    // Not finite.
    let mut bad = fit.path.clone();
    bad.push(PathEl::MoveTo(Point::new(f64::NAN, 0.0)));
    assert_eq!(refine(&bad, &img, None, lv, &opts).elements().len(), bad.elements().len());
    // An empty image.
    assert_eq!(refine(&fit.path, &Gray::new(0, 0), None, lv, &opts).elements(), fit.path.elements());
}

#[test]
fn an_outline_that_leaves_the_image_is_handled() {
    // Ink running off the left and top of the crop.
    let shape = Rect::new(-6.0, -4.0, 20.3, 14.6).to_path(0.1);
    let img = scan(&shape, 40, 30, 1.0, 0.02);
    let start = polygon(&[(-6.0, -4.0), (20.7, -4.0), (20.7, 14.2), (-6.0, 14.2)]);
    let out = refine(&start, &img, None, level(&img), &RefineOptions::default());
    let p = points(&out);
    assert!((p[2].x - 20.3).abs() < 0.1 && (p[2].y - 14.6).abs() < 0.1, "corner at {:?}", p[2]);
    assert!(out.is_finite());
}

/// Train-corpus probe for tuning. Not part of `cargo test`:
/// `GLYPH_CORPUS=corpus cargo test --release refine_probe -- --ignored --nocapture`
///
/// Prints the measured ramp widths, the time the stage takes, how far it
/// moves points and shifts the outline's weight, and the test that settles how the scan
/// should be compared: where on the pixel grid long horizontal and vertical
/// lines end up. `fit` leaves them evenly spread. A target built with too
/// narrow a ramp (the raw scan is the limit) gathers them at pixel centres,
/// too wide a ramp at pixel boundaries; the right one leaves them spread.
#[test]
#[ignore]
fn refine_probe() {
    let Ok(root) = std::env::var("GLYPH_CORPUS") else { return };
    let root = std::path::Path::new(&root);
    let held: Vec<String> = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/hillclimb/split.txt"))
        .expect("hillclimb/split.txt")
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .collect();
    let index = std::fs::read_to_string(root.join("index.csv")).expect("index.csv");
    let mut base = crate::TraceOptions::default();
    base.refine.enabled = false;
    let mut sigmas = Vec::new();
    let mut hist = [[0usize; 10]; 3];
    let mut moves: Vec<f64> = Vec::new();
    let (mut seconds, mut traced, mut shift, mut glyphs) = (0.0, 0.0, 0.0, 0usize);
    let mut times: Vec<(usize, f64, usize)> = Vec::new();
    for line in index.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let (face, dir) = (cols[0], cols[2]);
        if held.iter().any(|f| f == face) {
            continue;
        }
        let Ok(gray) = Gray::load(&root.join(dir).join("gray.png")) else { continue };
        let Ok(mask) = Gray::load(&root.join(dir).join("mask.png")) else { continue };
        // Times are the best of three, so a busy machine does not count.
        let best = |f: &mut dyn FnMut()| {
            (0..3).map(|_| { let c = std::time::Instant::now(); f(); c.elapsed().as_secs_f64() }).fold(f64::INFINITY, f64::min)
        };
        let mut t = crate::trace_glyph(&gray, Some(&mask), &base);
        let before = best(&mut || t = crate::trace_glyph(&gray, Some(&mask), &base));
        let raw = RefineOptions { ramp_sigma: Some(0.0), ..RefineOptions::default() };
        let (p_raw, _) = refine_with_stats(&t.path, &gray, Some(&mask), t.level, &raw);
        let (mut p_lin, mut st) = (BezPath::new(), Stats::default());
        let took = best(&mut || (p_lin, st) = refine_with_stats(&t.path, &gray, Some(&mask), t.level, &RefineOptions::default()));
        seconds += took;
        traced += before;
        times.push((gray.ink.len(), took, points(&t.path).len()));
        sigmas.push(st.sigma);
        shift += (p_lin.area().abs() - t.path.area().abs()) / t.path.perimeter(0.1).max(1.0);
        glyphs += 1;
        moves.extend(points(&p_lin).iter().zip(points(&t.path)).map(|(a, b)| a.distance(b)));
        let fit: Vec<PathSeg> = t.path.segments().collect();
        for (v, path) in [&t.path, &p_raw, &p_lin].into_iter().enumerate() {
            for (seg, was) in path.segments().zip(&fit) {
                let (PathSeg::Line(l), PathSeg::Line(f)) = (seg, was) else { continue };
                let d = f.p1 - f.p0;
                let at = if d.y.abs() > 20.0 && d.x.abs() < 0.1 {
                    0.5 * (l.p0.x + l.p1.x)
                } else if d.x.abs() > 20.0 && d.y.abs() < 0.1 {
                    0.5 * (l.p0.y + l.p1.y)
                } else {
                    continue;
                };
                hist[v][((at - at.floor()) * 10.0) as usize % 10] += 1;
            }
        }
    }
    sigmas.sort_by(|a, b| a.total_cmp(b));
    let q = |f: f64| sigmas[((sigmas.len() - 1) as f64 * f) as usize];
    eprintln!("{glyphs} glyphs; ramp width: 10% {:.2}, median {:.2}, 90% {:.2}", q(0.1), q(0.5), q(0.9));
    let ms = 1000.0 / glyphs as f64;
    eprintln!("refine takes {:.3} ms per glyph; the stages before it {:.3} ms", seconds * ms, traced * ms);
    times.sort_by(|a, b| a.1.total_cmp(&b.1));
    let slow = times[times.len() * 99 / 100];
    eprintln!("99th percentile {:.2} ms ({} px, {} points)", slow.1 * 1000.0, slow.0, slow.2);
    times.sort_by_key(|t| t.0);
    let big = &times[times.len() - times.len() / 20..];
    let mean = |f: &dyn Fn(&(usize, f64, usize)) -> f64| big.iter().map(f).sum::<f64>() / big.len() as f64;
    eprintln!("largest 5% of crops: {:.0} px, {:.0} points, {:.2} ms", mean(&|t| t.0 as f64), mean(&|t| t.2 as f64), mean(&|t| t.1 * 1000.0));
    moves.sort_by(|a, b| a.total_cmp(b));
    let m = |f: f64| moves[((moves.len() - 1) as f64 * f) as usize];
    eprintln!("points moved: median {:.2} px, 90% {:.2}, 99% {:.2}, most {:.2}", m(0.5), m(0.9), m(0.99), m(1.0));
    eprintln!("mean outward shift of the outline: {:+.4} px", shift / glyphs as f64);
    eprintln!("where long axis-aligned lines sit in their pixel (tenths; 0 = boundary, 5 = centre):");
    for (name, h) in ["fit", "raw scan", "target"].iter().zip(hist) {
        eprintln!("  {name:9} {h:?}");
    }
}
