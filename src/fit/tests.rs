use super::geom::{cumulative, point_at};
use super::*;
use kurbo::{ParamCurve, ParamCurveExtrema, ParamCurveNearest, PathEl, PathSeg, Shape, Vec2};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

// --- building test outlines -------------------------------------------

/// One stretch of an ideal outline, starting where the last one ended.
enum Prim {
    /// Straight to this point.
    L(f64, f64),
    /// Circular arc about (cx, cy) with radius r, from angle a0 to a1 (radians).
    A(f64, f64, f64, f64, f64),
}
use Prim::{A, L};

/// The ideal outline as a very fine closed polyline (0.02 px steps).
fn outline(start: (f64, f64), prims: &[Prim]) -> Vec<Point> {
    let mut out = vec![Point::new(start.0, start.1)];
    for prim in prims {
        let from = *out.last().unwrap();
        match *prim {
            L(x, y) => {
                let to = Point::new(x, y);
                let steps = (from.distance(to) / 0.02).ceil().max(1.0) as usize;
                for k in 1..=steps {
                    out.push(from.lerp(to, k as f64 / steps as f64));
                }
            }
            A(cx, cy, r, a0, a1) => {
                let steps = ((a1 - a0).abs() * r / 0.02).ceil().max(1.0) as usize;
                let first = Point::new(cx + r * a0.cos(), cy + r * a0.sin());
                assert!(first.distance(from) < 1e-6, "arc does not start at {from:?}");
                for k in 1..=steps {
                    let a = a0 + (a1 - a0) * k as f64 / steps as f64;
                    out.push(Point::new(cx + r * a.cos(), cy + r * a.sin()));
                }
            }
        }
    }
    let last = out.pop().unwrap();
    assert!(last.distance(out[0]) < 1e-6, "outline is not closed");
    out
}

fn rotate(pts: &[Point], degrees: f64, about: (f64, f64)) -> Vec<Point> {
    let (s, c) = degrees.to_radians().sin_cos();
    pts.iter()
        .map(|p| {
            let (x, y) = (p.x - about.0, p.y - about.1);
            Point::new(about.0 + c * x - s * y, about.1 + s * x + c * y)
        })
        .collect()
}

/// Deterministic pseudo-random numbers in [0, 1).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What a contour tracer would hand over: the fine outline resampled at
/// uneven steps of 0.4 to 1.2 px, each vertex moved by up to `noise` in x and y.
fn sample(fine: &[Point], noise: f64, seed: u64) -> Vec<Point> {
    let mut rng = Lcg(seed.wrapping_mul(2654435761).wrapping_add(12345));
    let mut closed = fine.to_vec();
    closed.push(fine[0]);
    let cum = cumulative(&closed);
    let total = cum[cum.len() - 1];
    let mut out = Vec::new();
    let mut s = 0.3 * rng.next();
    while s < total - 0.3 {
        let p = point_at(&closed, &cum, s);
        let (dx, dy) = ((2.0 * rng.next() - 1.0) * noise, (2.0 * rng.next() - 1.0) * noise);
        out.push(Point::new(p.x + dx, p.y + dy));
        s += 0.4 + 0.8 * rng.next();
    }
    out
}

/// Round the polyline's corners the way a blurred scan does: a few passes
/// of a short moving average along the arc.
fn soften(pts: &[Point], passes: usize) -> Vec<Point> {
    let n = pts.len();
    let mut cur = pts.to_vec();
    for _ in 0..passes {
        cur = (0..n)
            .map(|i| {
                let (a, b, c) = (cur[(i + n - 1) % n], cur[i], cur[(i + 1) % n]);
                Point::new((a.x + 2.0 * b.x + c.x) / 4.0, (a.y + 2.0 * b.y + c.y) / 4.0)
            })
            .collect();
    }
    cur
}

fn circle(cx: f64, cy: f64, r: f64) -> Vec<Point> {
    outline((cx + r, cy), &[A(cx, cy, r, 0.0, TAU)])
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    outline((x0, y0), &[L(x1, y0), L(x1, y1), L(x0, y1), L(x0, y0)])
}

/// Two horizontal lines joined by half circles.
fn stadium() -> Vec<Point> {
    outline(
        (60.0, 20.0),
        &[
            L(240.0, 20.0),
            A(240.0, 60.0, 40.0, -FRAC_PI_2, FRAC_PI_2),
            L(60.0, 100.0),
            A(60.0, 60.0, 40.0, FRAC_PI_2, 3.0 * FRAC_PI_2),
        ],
    )
}

fn rounded_rect() -> Vec<Point> {
    let r = 30.0;
    outline(
        (40.0, 10.0),
        &[
            L(210.0, 10.0),
            A(210.0, 40.0, r, -FRAC_PI_2, 0.0),
            L(240.0, 300.0),
            A(210.0, 300.0, r, 0.0, FRAC_PI_2),
            L(40.0, 330.0),
            A(40.0, 300.0, r, FRAC_PI_2, PI),
            L(10.0, 40.0),
            A(40.0, 40.0, r, PI, 3.0 * FRAC_PI_2),
        ],
    )
}

/// A slab L: stem and foot, with a quarter-circle bracket in the crook.
fn slab_l() -> Vec<Point> {
    outline(
        (20.0, 20.0),
        &[
            L(70.0, 20.0),
            L(70.0, 230.0),
            // bracket: concave quarter circle, centre (100, 230), radius 30
            A(100.0, 230.0, 30.0, PI, FRAC_PI_2),
            L(200.0, 260.0),
            L(200.0, 300.0),
            L(20.0, 300.0),
            L(20.0, 20.0),
        ],
    )
}

/// A serifed I: a stem with four bracketed slab serifs.
fn serif_i() -> Vec<Point> {
    let r = 16.0;
    outline(
        (0.0, 20.0),
        &[
            L(160.0, 20.0),
            L(160.0, 32.0),
            L(100.0 + r, 32.0),
            A(100.0 + r, 32.0 + r, r, -FRAC_PI_2, -PI),
            L(100.0, 300.0 - r),
            A(100.0 + r, 300.0 - r, r, PI, FRAC_PI_2),
            L(160.0, 300.0),
            L(160.0, 312.0),
            L(0.0, 312.0),
            L(0.0, 300.0),
            L(60.0 - r, 300.0),
            A(60.0 - r, 300.0 - r, r, FRAC_PI_2, 0.0),
            L(60.0, 32.0 + r),
            A(60.0 - r, 32.0 + r, r, 0.0, -FRAC_PI_2),
            L(0.0, 32.0),
            L(0.0, 20.0),
        ],
    )
}

/// A D: straight stem with hard corners, bars flowing into a round bowl.
fn letter_d() -> Vec<Point> {
    outline(
        (20.0, 20.0),
        &[L(80.0, 20.0), A(80.0, 120.0, 100.0, -FRAC_PI_2, FRAC_PI_2), L(20.0, 220.0), L(20.0, 20.0)],
    )
}

/// The synthetic shapes are clean, so they are fitted to a tight, fixed
/// tolerance: the automatic one is sized for scans.
fn tight() -> FitOptions {
    FitOptions { tolerance: Some(0.35), line_tolerance: Some(0.3), ..FitOptions::default() }
}

// --- measuring results --------------------------------------------------

fn segs(path: &BezPath) -> Vec<PathSeg> {
    path.segments().collect()
}

fn counts(path: &BezPath) -> (usize, usize) {
    let s = segs(path);
    let lines = s.iter().filter(|x| matches!(x, PathSeg::Line(_))).count();
    (lines, s.len() - lines)
}

/// Largest distance from a polyline vertex to the fitted path.
fn max_deviation(poly: &[Point], path: &BezPath) -> f64 {
    let s = segs(path);
    poly.iter()
        .map(|&p| {
            s.iter().map(|seg| seg.nearest(p, 1e-6).distance_sq).fold(f64::MAX, f64::min).sqrt()
        })
        .fold(0.0, f64::max)
}

/// Largest distance from a polyline vertex to the fitted path, leaving
/// out vertices within `skip` px of the given points (softened corners).
fn max_deviation_away_from(poly: &[Point], path: &BezPath, at: &[Point], skip: f64) -> f64 {
    let kept: Vec<Point> =
        poly.iter().copied().filter(|p| at.iter().all(|c| c.distance(*p) > skip)).collect();
    max_deviation(&kept, path)
}

fn tangents(seg: &PathSeg) -> (Vec2, Vec2) {
    match *seg {
        PathSeg::Line(l) => (l.p1 - l.p0, l.p1 - l.p0),
        PathSeg::Cubic(c) => (c.p1 - c.p0, c.p3 - c.p2),
        PathSeg::Quad(q) => (q.p1 - q.p0, q.p2 - q.p1),
    }
}

/// Turn, in degrees, at every join of the path (join k is the start of segment k).
fn join_turns(path: &BezPath) -> Vec<(Point, f64)> {
    let s = segs(path);
    (0..s.len())
        .map(|k| {
            let before = tangents(&s[(k + s.len() - 1) % s.len()]).1;
            let after = tangents(&s[k]).0;
            (s[k].start(), before.cross(after).atan2(before.dot(after)).abs().to_degrees())
        })
        .collect()
}

/// Joins that turn by more than 20 degrees.
fn corners(path: &BezPath) -> Vec<Point> {
    join_turns(path).into_iter().filter(|j| j.1 > 20.0).map(|j| j.0).collect()
}

fn polygon_area(poly: &[Point]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| poly[i].to_vec2().cross(poly[(i + 1) % n].to_vec2())).sum::<f64>() / 2.0
}

/// Checks every result must pass: one closed subpath, nothing degenerate.
fn assert_valid(path: &BezPath) {
    let els = path.elements();
    assert!(els.len() >= 3, "too few elements: {els:?}");
    assert!(matches!(els[0], PathEl::MoveTo(_)));
    assert!(matches!(els[els.len() - 1], PathEl::ClosePath));
    for el in &els[1..els.len() - 1] {
        assert!(matches!(el, PathEl::LineTo(_) | PathEl::CurveTo(..)), "unexpected {el:?}");
    }
    assert!(path.is_finite());
    let s = segs(path);
    assert!(s.len() >= 2);
    for seg in &s {
        match *seg {
            PathSeg::Line(l) => assert!(l.p0.distance(l.p1) > 1e-3, "zero-length line"),
            PathSeg::Cubic(c) => {
                let (h1, h2) = (c.p0.distance(c.p1), c.p3.distance(c.p2));
                let chord = c.p0.distance(c.p3);
                assert!(chord > 1e-3, "zero-length curve {c:?}");
                assert!(h1 > 1e-3 && h2 > 1e-3, "zero-length handle {c:?}");
                assert!(h1 < 2.0 * chord && h2 < 2.0 * chord, "runaway handle {c:?}");
            }
            PathSeg::Quad(_) => panic!("quad in output"),
        }
    }
    // The path ends where it started.
    assert!(s[s.len() - 1].end().distance(s[0].start()) < 1e-9);
}

/// Every smooth join really is tangent-continuous.
fn assert_smooth_joins(path: &BezPath) {
    for (p, turn) in join_turns(path) {
        assert!(turn < 0.01 || turn > 20.0, "join at {p:?} turns by {turn:.3} degrees");
    }
}

/// No curve bulges past its end points: all x/y extrema are on-curve points.
fn assert_extrema_on_curve(path: &BezPath) {
    for seg in segs(path) {
        if let PathSeg::Cubic(c) = seg {
            let tight = kurbo::Rect::from_points(c.p0, c.p3);
            let actual = ParamCurveExtrema::bounding_box(&c);
            let over = (tight.x0 - actual.x0)
                .max(actual.x1 - tight.x1)
                .max(tight.y0 - actual.y0)
                .max(actual.y1 - tight.y1);
            assert!(over < 0.02, "curve {c:?} passes its end points by {over:.3} (extrema at {:?})", c.extrema());
        }
    }
}

/// An on-curve point within `within` px of `at`, with handles that are
/// exactly horizontal (`horizontal`) or exactly vertical on both sides.
fn assert_extremum_at(path: &BezPath, at: (f64, f64), horizontal: bool, within: f64) {
    let s = segs(path);
    let at = Point::new(at.0, at.1);
    let k = (0..s.len())
        .min_by(|&a, &b| s[a].start().distance(at).total_cmp(&s[b].start().distance(at)))
        .unwrap();
    let p = s[k].start();
    assert!(p.distance(at) <= within, "nearest on-curve point to {at:?} is {p:?}");
    let (PathSeg::Cubic(out), PathSeg::Cubic(inc)) = (s[k], s[(k + s.len() - 1) % s.len()]) else {
        panic!("extremum at {p:?} is not between two curves");
    };
    if horizontal {
        assert!(out.p1.y == p.y && inc.p2.y == p.y, "handles at {p:?} are not horizontal");
    } else {
        assert!(out.p1.x == p.x && inc.p2.x == p.x, "handles at {p:?} are not vertical");
    }
}

fn report(name: &str, poly: &[Point], path: &BezPath) -> (usize, usize, f64) {
    let (lines, cubics) = counts(path);
    let dev = max_deviation(poly, path);
    eprintln!(
        "{name:<28} {:>5} vertices -> {lines} lines, {cubics} cubics, {} corners, max deviation {dev:.3} px",
        poly.len(),
        corners(path).len()
    );
    (lines, cubics, dev)
}

fn run(name: &str, poly: &[Point]) -> (BezPath, usize, usize, f64) {
    let path = fit(poly, &tight());
    assert_valid(&path);
    let (lines, cubics, dev) = report(name, poly, &path);
    // Same winding, nearly the same area.
    let (a, b) = (polygon_area(poly), path.area());
    assert!(a * b > 0.0, "{name}: winding flipped ({a} vs {b})");
    assert!((a - b).abs() < 0.01 * a.abs() + 2.0, "{name}: area {b} against {a}");
    // The invariant, measured from outside the fitter.
    let (forward, backward) = deviation(poly, &path);
    let limit = 0.35 + super::outline::SHARPEN_MAX + 1e-6;
    assert!(forward <= limit && backward <= limit, "{name}: outline and polyline are {forward:.3} / {backward:.3} px apart");
    (path, lines, cubics, dev)
}

// --- the tests ----------------------------------------------------------

#[test]
fn circle_clean_and_noisy() {
    for (noise, within) in [(0.0, 0.1), (0.1, 0.5)] {
        let poly = sample(&circle(100.0, 100.0, 80.0), noise, 1);
        let (path, lines, cubics, dev) = run(&format!("circle r=80 noise {noise}"), &poly);
        assert_eq!((lines, cubics), (0, 4));
        assert!(dev <= 0.35, "deviation {dev}");
        assert!(corners(&path).is_empty());
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
        assert_extremum_at(&path, (180.0, 100.0), false, within);
        assert_extremum_at(&path, (20.0, 100.0), false, within);
        assert_extremum_at(&path, (100.0, 180.0), true, within);
        assert_extremum_at(&path, (100.0, 20.0), true, within);
        // The extreme coordinate itself is pinned down much better than
        // the position along the flat of the curve.
        let b = path.bounding_box();
        for (got, want) in [(b.x0, 20.0), (b.x1, 180.0), (b.y0, 20.0), (b.y1, 180.0)] {
            assert!((got - want).abs() < 0.15, "extreme {got} against {want}");
        }
    }
}

#[test]
fn small_circle() {
    let poly = sample(&circle(30.0, 30.0, 9.0), 0.1, 3);
    let (path, lines, cubics, dev) = run("circle r=9 noise 0.1", &poly);
    assert_eq!((lines, cubics), (0, 4));
    assert!(dev <= 0.35);
    assert!(corners(&path).is_empty());
    assert_smooth_joins(&path);
}

#[test]
fn circle_without_extrema() {
    let poly = sample(&circle(100.0, 100.0, 80.0), 0.1, 1);
    let opts = FitOptions { extrema: false, ..tight() };
    let path = fit(&poly, &opts);
    assert_valid(&path);
    let (lines, cubics, dev) = report("circle r=80, extrema off", &poly, &path);
    assert_eq!(lines, 0);
    assert!((3..=8).contains(&cubics), "{cubics} cubics");
    assert!(dev <= 0.35);
    assert!(corners(&path).is_empty());
    assert_smooth_joins(&path);
}

#[test]
fn rotated_ellipse() {
    // Semi-axes 110 and 60, rotated 20 degrees about its centre.
    let fine: Vec<Point> = (0..40000)
        .map(|k| {
            let a = TAU * k as f64 / 40000.0;
            Point::new(150.0 + 110.0 * a.cos(), 120.0 + 60.0 * a.sin())
        })
        .collect();
    let fine = rotate(&fine, 20.0, (150.0, 120.0));
    // The true extreme points of the rotated ellipse.
    let (s, c) = 20f64.to_radians().sin_cos();
    let hx = (110.0f64 * c).hypot(60.0 * s);
    let hy = (110.0f64 * s).hypot(60.0 * c);
    let x_ext = Point::new(hx, (110.0 * 110.0 - 60.0 * 60.0) * s * c / hx);
    let y_ext = Point::new((110.0 * 110.0 - 60.0 * 60.0) * s * c / hy, hy);
    for noise in [0.0, 0.1] {
        let poly = sample(&fine, noise, 7);
        let (path, lines, cubics, dev) = run(&format!("ellipse 20deg noise {noise}"), &poly);
        // The quarter that goes round the pointed end is too lopsided
        // for one cubic with a horizontal and a vertical handle.
        assert_eq!(lines, 0);
        assert!((4..=6).contains(&cubics), "{cubics} cubics");
        assert!(dev <= 0.35, "deviation {dev}");
        assert!(corners(&path).is_empty());
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
        let within = if noise == 0.0 { 0.5 } else { 1.0 };
        assert_extremum_at(&path, (150.0 + x_ext.x, 120.0 + x_ext.y), false, within);
        assert_extremum_at(&path, (150.0 - x_ext.x, 120.0 - x_ext.y), false, within);
        assert_extremum_at(&path, (150.0 + y_ext.x, 120.0 + y_ext.y), true, within);
        assert_extremum_at(&path, (150.0 - y_ext.x, 120.0 - y_ext.y), true, within);
    }
}

#[test]
fn rectangles() {
    let ideal = [(30.0, 40.0), (230.0, 40.0), (230.0, 130.0), (30.0, 130.0)];
    for (name, degrees, noise) in
        [("rectangle", 0.0, 0.0), ("rectangle noisy", 0.0, 0.1), ("rectangle 3deg noisy", 3.0, 0.1)]
    {
        let fine = rotate(&rect(30.0, 40.0, 230.0, 130.0), degrees, (130.0, 85.0));
        let want: Vec<Point> =
            rotate(&ideal.map(|(x, y)| Point::new(x, y)), degrees, (130.0, 85.0));
        let poly = sample(&fine, noise, 11);
        let (path, lines, cubics, dev) = run(name, &poly);
        assert_eq!((lines, cubics), (4, 0));
        assert!(dev <= 0.35, "deviation {dev}");
        let got = corners(&path);
        assert_eq!(got.len(), 4);
        for w in &want {
            let d = got.iter().map(|g| g.distance(*w)).fold(f64::MAX, f64::min);
            assert!(d < 0.25, "{name}: corner {w:?} is {d:.3} px off");
        }
        // Not snapped: the rotated rectangle's sides keep their 3 degrees.
        if degrees != 0.0 {
            for seg in segs(&path) {
                let t = tangents(&seg).0;
                let off = t.y.atan2(t.x).to_degrees().rem_euclid(90.0);
                assert!((off - 3.0).abs() < 0.3, "side at {off} degrees");
            }
        }
    }
}

#[test]
fn rectangle_with_scan_rounded_corners() {
    let fine = rect(30.0, 40.0, 230.0, 130.0);
    let poly = soften(&sample(&fine, 0.1, 5), 6);
    let (path, lines, cubics, _) = run("rectangle, soft corners", &poly);
    assert_eq!((lines, cubics), (4, 0));
    let want = [(30.0, 40.0), (230.0, 40.0), (230.0, 130.0), (30.0, 130.0)].map(|(x, y)| Point::new(x, y));
    let got = corners(&path);
    assert_eq!(got.len(), 4);
    // The corners are put back where the straight sides meet.
    for w in &want {
        let d = got.iter().map(|g| g.distance(*w)).fold(f64::MAX, f64::min);
        assert!(d < 0.3, "corner {w:?} is {d:.3} px off");
    }
    assert!(max_deviation_away_from(&poly, &path, &want, 4.0) <= 0.35);
}

#[test]
fn sparse_polygons_pass_through() {
    // Not the dense input this is built for, but it must behave.
    let poly = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)].map(|(x, y)| Point::new(x, y));
    let (path, lines, cubics, dev) = run("4-vertex rectangle", &poly);
    assert_eq!((lines, cubics), (4, 0));
    assert!(dev < 1e-9);
    assert_eq!(corners(&path).len(), 4);
}

#[test]
fn stadium_and_rounded_rectangle() {
    for noise in [0.0, 0.1] {
        let poly = sample(&stadium(), noise, 21);
        let (path, lines, cubics, dev) = run(&format!("stadium noise {noise}"), &poly);
        assert_eq!((lines, cubics), (2, 4));
        assert!(dev <= 0.35, "deviation {dev}");
        assert!(corners(&path).is_empty());
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
        assert_extremum_at(&path, (280.0, 60.0), false, 0.6);
        assert_extremum_at(&path, (20.0, 60.0), false, 0.6);

        let poly = sample(&rounded_rect(), noise, 22);
        let (path, lines, cubics, dev) = run(&format!("rounded rect noise {noise}"), &poly);
        // Noise can end a line a pixel or two early, and the corner then
        // takes two cubics.
        assert_eq!(lines, 4);
        assert!((4..=5).contains(&cubics), "{cubics} cubics");
        assert!(dev <= 0.35, "deviation {dev}");
        assert!(corners(&path).is_empty());
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
    }
}

#[test]
fn slab_l_with_bracket() {
    for noise in [0.0, 0.1] {
        let poly = sample(&slab_l(), noise, 31);
        let (path, lines, cubics, dev) = run(&format!("slab L noise {noise}"), &poly);
        assert_eq!((lines, cubics), (6, 1));
        assert!(dev <= 0.35, "deviation {dev}");
        assert_eq!(corners(&path).len(), 5);
        assert_smooth_joins(&path);
    }
}

#[test]
fn serifed_i() {
    for noise in [0.0, 0.1] {
        let poly = sample(&serif_i(), noise, 41);
        let (path, lines, cubics, dev) = run(&format!("serifed I noise {noise}"), &poly);
        assert_eq!((lines, cubics), (12, 4));
        assert!(dev <= 0.35, "deviation {dev}");
        assert_eq!(corners(&path).len(), 8);
        assert_smooth_joins(&path);
    }
}

#[test]
fn letter_d_stem_and_bowl() {
    for noise in [0.0, 0.1] {
        let poly = sample(&letter_d(), noise, 51);
        let (path, lines, cubics, dev) = run(&format!("D noise {noise}"), &poly);
        assert_eq!((lines, cubics), (3, 2));
        assert!(dev <= 0.35, "deviation {dev}");
        let got = corners(&path);
        assert_eq!(got.len(), 2);
        for w in [Point::new(20.0, 20.0), Point::new(20.0, 220.0)] {
            assert!(got.iter().any(|g| g.distance(w) < 0.3), "no corner at {w:?}: {got:?}");
        }
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
        assert_extremum_at(&path, (180.0, 120.0), false, 0.6);
    }
}

#[test]
fn winding_is_kept() {
    for fine in [circle(100.0, 100.0, 60.0), letter_d(), serif_i()] {
        let poly = sample(&fine, 0.1, 61);
        let mut back = poly.clone();
        back.reverse();
        let (fwd, rev) = (fit(&poly, &tight()), fit(&back, &tight()));
        assert_valid(&fwd);
        assert_valid(&rev);
        let (a, b) = (fwd.area(), rev.area());
        assert!(a * polygon_area(&poly) > 0.0 && b * polygon_area(&back) > 0.0);
        assert!(a * b < 0.0, "both windings gave the same sign");
        assert!((a + b).abs() < 0.002 * a.abs(), "areas differ: {a} and {b}");
        assert_eq!(counts(&fwd), counts(&rev));
    }
}

#[test]
fn noise_on_flat_stretches_spawns_no_extrema() {
    // A lens of two very flat arcs (radius 2000): each has one real
    // extremum in y and a long stretch where noise tilts the tangent
    // either way.
    let half = (150.0f64 / 2000.0).asin();
    let dy = 2000.0 * half.cos();
    let fine = outline(
        (50.0, 100.0),
        &[
            A(200.0, 100.0 + dy, 2000.0, -FRAC_PI_2 - half, -FRAC_PI_2 + half),
            A(200.0, 100.0 - dy, 2000.0, FRAC_PI_2 - half, FRAC_PI_2 + half),
        ],
    );
    let poly = sample(&fine, 0.15, 71);
    let (path, lines, cubics, dev) = run("flat lens noise 0.15", &poly);
    assert!(dev <= 0.35, "deviation {dev}");
    assert!(lines + cubics <= 8, "{lines} lines and {cubics} cubics on a two-arc lens");
    assert_eq!(corners(&path).len(), 2);
}

#[test]
fn degenerate_inputs() {
    let opts = tight();
    assert!(fit(&[], &opts).elements().is_empty());
    assert_eq!(fit(&[Point::new(1.0, 1.0)], &opts).elements().len(), 2);

    let tri = [Point::new(10.0, 10.0), Point::new(11.5, 10.2), Point::new(10.6, 11.4)];
    let path = fit(&tri, &opts);
    assert_valid(&path);
    assert_eq!(counts(&path), (3, 0));
    assert!((path.area() - polygon_area(&tri)).abs() < 1e-9);

    // A six-vertex speck, as marching squares leaves around one dark pixel.
    let speck = [(5.5, 5.0), (6.0, 5.3), (6.2, 5.8), (5.7, 6.3), (5.1, 6.1), (5.0, 5.5)]
        .map(|(x, y)| Point::new(x, y));
    let path = fit(&speck, &opts);
    assert_valid(&path);
    assert!(path.area() * polygon_area(&speck) > 0.0);
    assert!(max_deviation(&speck, &path) <= 0.35);

    // Repeated and non-finite points are ignored.
    let messy = [
        Point::new(0.0, 0.0),
        Point::new(0.0, 0.0),
        Point::new(f64::NAN, 3.0),
        Point::new(40.0, 0.0),
        Point::new(40.0, 30.0),
        Point::new(0.0, 30.0),
        Point::new(0.0, 0.0),
    ];
    let path = fit(&messy, &opts);
    assert_valid(&path);
    assert_eq!(counts(&path), (4, 0));

    // All points on one line: nothing to enclose, but still a valid path.
    let flat: Vec<Point> = (0..20).map(|k| Point::new(k as f64, 5.0)).collect();
    let path = fit(&flat, &opts);
    assert!(path.is_finite());
    assert!(matches!(path.elements().last(), Some(PathEl::ClosePath)));
}

#[test]
fn deterministic() {
    let poly = sample(&serif_i(), 0.1, 81);
    let (a, b) = (fit(&poly, &tight()), fit(&poly, &tight()));
    assert_eq!(a.elements(), b.elements());
}

#[test]
fn three_thousand_vertices_are_quick() {
    // Timing is only reported: a debug build is far slower than release.
    let fine = rotate(&serif_i(), 7.0, (80.0, 160.0));
    let fine: Vec<Point> = fine.iter().map(|p| Point::new(p.x * 2.6, p.y * 2.6)).collect();
    let poly = sample(&fine, 0.1, 91);
    let t = std::time::Instant::now();
    let rounds = 20;
    for _ in 0..rounds {
        std::hint::black_box(fit(std::hint::black_box(&poly), &tight()));
    }
    let each = t.elapsed().as_secs_f64() * 1e3 / rounds as f64;
    eprintln!("{} vertices: {each:.2} ms per fit", poly.len());
    let path = fit(&poly, &tight());
    assert_valid(&path);
    report("serifed I x2.6, 7deg", &poly, &path);
    // Turned 7 degrees, each bracket passes through an extremum.
    assert_eq!(counts(&path), (12, 8));
}

#[test]
fn holds_up_across_seeds_rotations_and_noise() {
    // Every shape, at eight angles, with fresh noise each time, both
    // windings, with and without scan-like softening of the corners. The
    // segment count may vary a little (a rotated arc gains an extremum);
    // the lines and the corners may not.
    let shapes: [(&str, Vec<Point>, usize, usize, usize); 8] = [
        ("circle r=80", circle(100.0, 100.0, 80.0), 0, 0, 4),
        ("circle r=20", circle(100.0, 100.0, 20.0), 0, 0, 4),
        ("stadium", stadium(), 2, 0, 7),
        ("rounded rect", rounded_rect(), 4, 0, 9),
        ("slab L", slab_l(), 6, 5, 2),
        ("serifed I", serif_i(), 12, 8, 8),
        ("D", letter_d(), 3, 2, 3),
        ("rectangle", rect(30.0, 40.0, 230.0, 130.0), 4, 4, 0),
    ];
    for (name, fine, want_lines, want_corners, max_cubics) in &shapes {
        for soft in [0usize, 4] {
            let (mut worst, mut most) = (0.0f64, 0usize);
            let mut few = 0;
            for seed in 0..12u64 {
                for degrees in [0.0, 2.0, 7.0, 18.0, 33.0, 45.0, 90.0, 137.0] {
                    let mut poly = sample(&rotate(fine, degrees, (120.0, 150.0)), 0.1, seed * 13 + 1);
                    if soft > 0 {
                        poly = soften(&poly, soft);
                    }
                    if seed % 2 == 1 {
                        poly.reverse();
                    }
                    let path = fit(&poly, &tight());
                    let at = format!("{name}, seed {seed}, {degrees} degrees, softened {soft}");
                    assert_valid(&path);
                    assert_smooth_joins(&path);
                    assert!(polygon_area(&poly) * path.area() > 0.0, "{at}: winding");
                    let (lines, cubics) = counts(&path);
                    // A line is a line only if every vertex is within
                    // tolerance of it. Now and then the noise puts one a
                    // hair outside, and that edge is drawn as a curve.
                    assert!(lines + 1 >= *want_lines && lines <= *want_lines, "{at}: {lines} lines");
                    few += usize::from(lines < *want_lines);
                    assert_eq!(corners(&path).len(), *want_corners, "{at}: corners");
                    let spare = 2 * (*want_lines - lines);
                    assert!(cubics <= *max_cubics + spare, "{at}: {cubics} cubics");
                    most = most.max(cubics);
                    // Softened corners are put back sharp, so measure away from them.
                    let dev = max_deviation_away_from(&poly, &path, &corners(&path), 4.0);
                    assert!(dev <= 0.36, "{at}: deviation {dev}");
                    worst = worst.max(dev);
                }
            }
            // With the corners worn round, a short serif end between two
            // of them is sometimes not straight anywhere within tolerance.
            let limit = if soft == 0 { 3 } else { 24 };
            assert!(few <= limit, "{name}, softened {soft}: a line was lost in {few} of 96 fits");
            eprintln!("{name:<13} softened {soft}: 96 fits, at most {most} cubics, worst deviation {worst:.3} px");
        }
    }
}

#[test]
fn heavy_noise_degrades_gently() {
    // Twice the noise the tool is built for, unsmoothed: more segments
    // are allowed, nonsense is not.
    for (name, fine) in [("serifed I", serif_i()), ("D", letter_d()), ("stadium", stadium())] {
        let mut most = 0;
        for seed in 0..12u64 {
            let poly = sample(&rotate(&fine, 7.0 * seed as f64, (120.0, 150.0)), 0.2, seed + 5);
            let path = fit(&poly, &tight());
            assert_valid(&path);
            assert_smooth_joins(&path);
            assert!(polygon_area(&poly) * path.area() > 0.0);
            let (lines, cubics) = counts(&path);
            assert!(lines + cubics <= 26, "{name}: {lines} lines, {cubics} cubics");
            assert!(max_deviation(&poly, &path) <= 0.7);
            most = most.max(lines + cubics);
        }
        eprintln!("{name:<13} noise 0.2: at most {most} segments");
    }
}

#[test]
fn sharp_and_blunt_triangles() {
    // 37 degree tips: a serif tip or the apex of an A.
    let fine = outline((40.0, 200.0), &[L(160.0, 20.0), L(280.0, 200.0), L(40.0, 200.0)]);
    let tips = [Point::new(40.0, 200.0), Point::new(160.0, 20.0), Point::new(280.0, 200.0)];
    let poly = sample(&fine, 0.1, 3);
    let (path, lines, cubics, dev) = run("triangle", &poly);
    assert_eq!((lines, cubics), (3, 0));
    assert!(dev <= 0.35);
    for t in &tips {
        assert!(corners(&path).iter().any(|c| c.distance(*t) < 0.5), "no corner at {t:?}");
    }
    // The same with the tips worn round, as ink and a scanner leave them.
    let poly = soften(&poly, 12);
    let (path, lines, cubics, _) = run("triangle, worn tips", &poly);
    assert_eq!(lines, 3);
    assert!(cubics <= 6, "{cubics} cubics");
    assert!(max_deviation(&poly, &path) <= 1.0);
}

#[test]
fn teardrop_has_one_corner() {
    // A round bottom, two straight sides tangent to it, meeting at a tip.
    let third = PI / 3.0;
    let (sx, sy) = (100.0 + 50.0 * (-third / 2.0).cos(), 100.0 + 50.0 * (-third / 2.0).sin());
    let fine = outline(
        (sx, sy),
        &[A(100.0, 100.0, 50.0, -third / 2.0, PI + third / 2.0), L(100.0, 0.0), L(sx, sy)],
    );
    for noise in [0.0, 0.1] {
        let poly = sample(&fine, noise, 17);
        let (path, lines, cubics, dev) = run(&format!("teardrop noise {noise}"), &poly);
        assert_eq!((lines, cubics), (2, 4));
        assert!(dev <= 0.35, "deviation {dev}");
        let got = corners(&path);
        assert_eq!(got.len(), 1);
        assert!(got[0].distance(Point::new(100.0, 0.0)) < 0.5, "tip at {:?}", got[0]);
        assert_smooth_joins(&path);
        assert_extrema_on_curve(&path);
        assert_extremum_at(&path, (150.0, 100.0), false, 0.6);
        assert_extremum_at(&path, (100.0, 150.0), true, 0.6);
        assert_extremum_at(&path, (50.0, 100.0), false, 0.6);
    }
}

#[test]
fn a_bump_on_a_straight_edge_keeps_the_edge_straight() {
    // A rectangle with a 1 px blob of ink on its top edge. The edge stays
    // two lines on one common line; the blob is drawn, not smoothed away.
    let (a0, a1) = ((-7.5f64).atan2(-4.0), (-7.5f64).atan2(4.0));
    let fine = outline(
        (30.0, 40.0),
        &[
            L(126.0, 40.0),
            A(130.0, 47.5, 8.5, a0, a1),
            L(230.0, 40.0),
            L(230.0, 130.0),
            L(30.0, 130.0),
            L(30.0, 40.0),
        ],
    );
    for noise in [0.0, 0.1] {
        let poly = sample(&fine, noise, 23);
        let (path, lines, cubics, dev) = run(&format!("bump on edge noise {noise}"), &poly);
        assert_eq!(lines, 5);
        // The blob itself, and no sliver of curve left where a line ends a
        // few pixels short of it (`merge` takes those into the line).
        assert!((1..=3).contains(&cubics), "{cubics} cubics");
        assert!(dev <= 0.35, "deviation {dev}");
        let top: Vec<kurbo::Line> = segs(&path)
            .into_iter()
            .filter_map(|s| match s {
                PathSeg::Line(l) if (l.p0.y - 40.0).abs() < 1.0 && (l.p1.y - 40.0).abs() < 1.0 => Some(l),
                _ => None,
            })
            .collect();
        assert_eq!(top.len(), 2);
        for l in top {
            assert!((l.p0.y - 40.0).abs() < 0.15 && (l.p1.y - 40.0).abs() < 0.15, "top edge moved: {l:?}");
        }
    }
}

// --- the invariant, measured independently of the fitter -------------------

/// How far the outline and the polyline are from each other, measured with
/// none of the fitter's own bookkeeping: the largest distance from a polyline
/// vertex to the path, and from a point of the path (sampled every half
/// pixel) to the polyline.
fn deviation(poly: &[Point], path: &BezPath) -> (f64, f64) {
    let s = segs(path);
    let boxes: Vec<kurbo::Rect> = s.iter().map(|seg| ParamCurveExtrema::bounding_box(seg)).collect();
    let mut forward = 0.0f64;
    for &p in poly {
        let mut best = f64::MAX;
        for (seg, bb) in s.iter().zip(&boxes) {
            let dx = (bb.x0 - p.x).max(p.x - bb.x1).max(0.0);
            let dy = (bb.y0 - p.y).max(p.y - bb.y1).max(0.0);
            if dx * dx + dy * dy < best {
                best = best.min(seg.nearest(p, 1e-6).distance_sq);
            }
        }
        forward = forward.max(best.sqrt());
    }
    // Polyline edges by the grid cell of their first vertex.
    let n = poly.len();
    let cell = 2.0;
    let key = |p: Point| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64);
    let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    let mut longest = 0.0f64;
    for (i, &p) in poly.iter().enumerate() {
        grid.entry(key(p)).or_default().push(i);
        longest = longest.max(p.distance(poly[(i + 1) % n]));
    }
    let to_edge = |p: Point, i: usize| {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let ab = b - a;
        let t = if ab.hypot2() > 0.0 { ((p - a).dot(ab) / ab.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
        (a + ab * t).distance(p)
    };
    let mut backward = 0.0f64;
    for seg in &s {
        let steps = (kurbo::ParamCurveArclen::arclen(seg, 0.1) / 0.5).ceil().max(2.0) as usize;
        for k in 0..=steps {
            let p = seg.eval(k as f64 / steps as f64);
            let (cx, cy) = key(p);
            let mut best = f64::MAX;
            // Widen the search until the best found is certainly the nearest.
            let mut ring = 1i64;
            loop {
                for gy in cy - ring..=cy + ring {
                    for gx in cx - ring..=cx + ring {
                        if (gx - cx).abs().max((gy - cy).abs()) == ring || ring == 1 {
                            for &i in grid.get(&(gx, gy)).map_or(&[][..], |v| v) {
                                best = best.min(to_edge(p, i));
                            }
                        }
                    }
                }
                if best <= (ring as f64 - 1.0) * cell - longest || ring > 64 {
                    break;
                }
                ring += 1;
            }
            backward = backward.max(best);
        }
    }
    (forward, backward)
}

/// Run the whole pipeline over a corpus and measure the invariant on every
/// contour. Not part of `cargo test`:
/// `GLYPH_TRACER_CORPUS=corpus cargo test --release corpus_invariant -- --ignored --nocapture`
#[test]
#[ignore]
fn corpus_invariant() {
    let Ok(root) = std::env::var("GLYPH_TRACER_CORPUS") else { return };
    let root = std::path::Path::new(&root);
    let only = std::env::var("GLYPH_TRACER_FACES").unwrap_or_default();
    let skip = std::env::var("GLYPH_TRACER_SKIP_FACES").unwrap_or_default();
    let index = std::fs::read_to_string(root.join("index.csv")).expect("index.csv");
    let opts = crate::TraceOptions::default();
    let (mut glyphs, mut contours, mut soft, mut hard) = (0, 0, 0, 0);
    let (mut worst_f, mut worst_b) = ((0.0f64, String::new()), (0.0f64, String::new()));
    for line in index.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let (face, dir) = (cols[0], cols[2]);
        if !only.is_empty() && !only.split(',').any(|f| f == face) {
            continue;
        }
        if skip.split(',').any(|f| f == face) {
            continue;
        }
        let Ok(gray) = crate::gray::Gray::load(&root.join(dir).join("gray.png")) else { continue };
        let Ok(mask) = crate::gray::Gray::load(&root.join(dir).join("mask.png")) else { continue };
        let found = crate::contour::trace(&gray, &opts.contour);
        let kept: Vec<Vec<Point>> =
            found.polylines.into_iter().filter(|p| crate::mostly_inside(p, &mask)).collect();
        let tol = opts.fit.scale(glyph_size(&kept)).tolerance;
        glyphs += 1;
        for (poly, path) in kept.iter().zip(fit_glyph(&kept, &opts.fit)) {
            contours += 1;
            let (f, b) = deviation(poly, &path);
            // Past the tolerance is only allowed beside a sharpened corner,
            // and never by more than the sharpening limit.
            soft += usize::from(f.max(b) > tol + 1e-6);
            hard += usize::from(f.max(b) > tol + super::outline::SHARPEN_MAX + 1e-6);
            if f - tol > worst_f.0 {
                worst_f = (f - tol, format!("{dir} (tolerance {tol:.2})"));
            }
            if b - tol > worst_b.0 {
                worst_b = (b - tol, format!("{dir} (tolerance {tol:.2})"));
            }
        }
    }
    eprintln!("{glyphs} glyphs, {contours} contours");
    eprintln!("past the tolerance (sharpened corners): {soft} contours");
    eprintln!("past the tolerance plus the sharpening limit (violations): {hard} contours");
    eprintln!("worst polyline-to-outline excess: {:.3} px in {}", worst_f.0, worst_f.1);
    eprintln!("worst outline-to-polyline excess: {:.3} px in {}", worst_b.0, worst_b.1);
    assert_eq!(hard, 0, "the invariant is broken");
}

// --- the invariant, size scaling, extrema -----------------------------------

/// An I with hairline serifs 3 px thick, as a 36 pt modern face scans.
fn hairline_i() -> Vec<Point> {
    outline(
        (30.0, 20.0),
        &[
            L(120.0, 20.0),
            L(120.0, 23.0),
            L(90.0, 23.0),
            L(90.0, 177.0),
            L(120.0, 177.0),
            L(120.0, 180.0),
            L(30.0, 180.0),
            L(30.0, 177.0),
            L(60.0, 177.0),
            L(60.0, 23.0),
            L(30.0, 23.0),
            L(30.0, 20.0),
        ],
    )
}

#[test]
fn hairline_serifs_keep_their_thickness() {
    // However loose the tolerance asked for, a 3 px serif stays a 3 px
    // serif: ink along its middle, paper a pixel and a half outside it.
    for (name, opts) in [
        ("automatic", FitOptions::default()),
        ("loose", FitOptions { tolerance: Some(1.5), line_tolerance: Some(1.2), ..FitOptions::default() }),
    ] {
        for seed in 0..8u64 {
            for degrees in [0.0, 3.0, 90.0] {
                let fine = rotate(&hairline_i(), degrees, (75.0, 100.0));
                let poly = soften(&sample(&fine, 0.1, seed + 1), 3);
                let path = fit(&poly, &opts);
                assert_valid(&path);
                let at = format!("{name}, seed {seed}, {degrees} degrees");
                let turn = |x: f64, y: f64| rotate(&[Point::new(x, y)], degrees, (75.0, 100.0))[0];
                for y0 in [20.0, 177.0] {
                    for k in 0..12 {
                        let x = if k < 6 { 34.0 + 4.0 * k as f64 } else { 94.0 + 4.0 * (k - 6) as f64 };
                        assert!(path.winding(turn(x, y0 + 1.5)) != 0, "{at}: no ink in the serif at x = {x}");
                        assert!(path.winding(turn(x, y0 - 1.5)) == 0, "{at}: the serif is too thick at x = {x}");
                        assert!(path.winding(turn(x, y0 + 4.5)) == 0, "{at}: the serif is too thick at x = {x}");
                    }
                }
                // And the invariant holds, at no more than the tolerance
                // allowed for a stroke this thin.
                let tol = opts.scale(glyph_size(std::slice::from_ref(&poly))).tolerance;
                let (forward, backward) = deviation(&poly, &path);
                let limit = tol + super::outline::SHARPEN_MAX + 1e-6;
                assert!(forward <= limit && backward <= limit, "{at}: {forward:.3} / {backward:.3} px apart");
            }
        }
    }
}

#[test]
fn tolerance_follows_the_size_of_the_glyph() {
    let auto = FitOptions::default();
    // Small letters get a tolerance in proportion; from 100 px up it is the
    // ceiling, which is as close as the scan pins the edge down.
    assert_eq!(auto.scale(40.0).tolerance, TOLERANCE_MIN);
    assert!((auto.scale(75.0).tolerance - 0.6).abs() < 1e-12);
    assert_eq!(auto.scale(100.0).tolerance, TOLERANCE_MAX);
    assert_eq!(auto.scale(600.0).tolerance, TOLERANCE_MAX);
    for size in [40.0, 75.0, 300.0] {
        let s = auto.scale(size);
        assert!((s.line_tolerance - LINE_TOLERANCE_RATIO * s.tolerance).abs() < 1e-12);
    }
    assert!(auto.scale(150.0).min_line_length < auto.scale(400.0).min_line_length);
    // An explicit value wins, and the line tolerance follows it unless it is given too.
    let fixed = FitOptions { tolerance: Some(0.2), ..FitOptions::default() };
    assert_eq!(fixed.scale(500.0).tolerance, 0.2);
    assert!((fixed.scale(500.0).line_tolerance - LINE_TOLERANCE_RATIO * 0.2).abs() < 1e-12);
    let both = FitOptions { tolerance: Some(0.2), line_tolerance: Some(0.5), ..FitOptions::default() };
    assert_eq!(both.scale(500.0).line_tolerance, 0.5);

    // The glyph sets the size, not the contour: the dot of an i is fitted
    // to the tolerance of the whole letter.
    let stem = sample(&rect(40.0, 60.0, 58.0, 160.0), 0.05, 1);
    let dot = sample(&circle(49.0, 30.0, 9.0), 0.05, 2);
    assert!((glyph_size(&[stem.clone(), dot.clone()]) - 139.0).abs() < 1.5);
    assert!(glyph_size(std::slice::from_ref(&dot)) < 19.0);
    let paths = fit_glyph(&[stem, dot.clone()], &auto);
    assert_eq!(paths.len(), 2);
    assert_valid(&paths[1]);
    let (forward, backward) = deviation(&dot, &paths[1]);
    assert!(forward <= TOLERANCE_MAX && backward <= TOLERANCE_MAX);
}

/// Extrema inside cubics, counted the way `eval` counts them.
fn extrema_inside(path: &BezPath) -> usize {
    segs(path)
        .iter()
        .map(|seg| match seg {
            PathSeg::Cubic(c) => {
                let chord = c.p3 - c.p0;
                let bulge = (1..16)
                    .map(|i| (chord.cross(c.eval(i as f64 / 16.0) - c.p0) / chord.hypot().max(1e-9)).abs())
                    .fold(0.0, f64::max);
                if bulge < 0.5 { 0 } else { c.extrema().iter().filter(|&&t| t > 0.02 && t < 0.98).count() }
            }
            _ => 0,
        })
        .sum()
}

#[test]
fn every_extremum_is_an_on_curve_point() {
    // Smooth blobs at every angle, noisy, at the automatic tolerance: no
    // cubic is left with an extremum inside it, and the points that mark
    // them have exactly horizontal or vertical handles.
    for (a3, a5) in [(0.0, 0.0), (8.0, 0.0), (6.0, 4.0)] {
        for seed in 0..6u64 {
            for degrees in [0.0, 11.0, 23.0, 45.0, 67.0, 90.0] {
                let fine: Vec<Point> = (0..30000)
                    .map(|k| {
                        let t = TAU * k as f64 / 30000.0;
                        let r = 70.0 + a3 * (3.0 * t + 0.4).cos() + a5 * (5.0 * t).sin();
                        Point::new(150.0 + 1.5 * r * t.cos(), 120.0 + r * t.sin())
                    })
                    .collect();
                let poly = sample(&rotate(&fine, degrees, (150.0, 120.0)), 0.1, seed + 3);
                let path = fit(&poly, &FitOptions::default());
                let at = format!("blob {a3}/{a5}, seed {seed}, {degrees} degrees");
                assert_valid(&path);
                assert_smooth_joins(&path);
                assert_eq!(extrema_inside(&path), 0, "{at}");
                let s = segs(&path);
                let marked = (0..s.len())
                    .filter(|&k| {
                        let (PathSeg::Cubic(out), PathSeg::Cubic(inc)) = (s[k], s[(k + s.len() - 1) % s.len()]) else {
                            return false;
                        };
                        (out.p1.x == out.p0.x && inc.p2.x == out.p0.x) || (out.p1.y == out.p0.y && inc.p2.y == out.p0.y)
                    })
                    .count();
                // (One may lie on a stretch too flat to need a point.)
                assert!(marked >= 3, "{at}: {marked} extrema marked");
            }
        }
    }
    // The same guarantee where lines and corners come into it.
    for (name, fine) in [("D", letter_d()), ("stadium", stadium()), ("serifed I", serif_i())] {
        for degrees in [0.0, 5.0, 30.0] {
            let poly = sample(&rotate(&fine, degrees, (120.0, 150.0)), 0.1, 9);
            let path = fit(&poly, &FitOptions::default());
            assert_eq!(extrema_inside(&path), 0, "{name}, {degrees} degrees");
        }
    }
}

/// Print the knots of one corpus glyph, for reading while tuning:
/// `GLYPH_TRACER_CORPUS=corpus GLYPH_TRACER_DUMP=face/dir cargo test --release dump_knots -- --ignored --nocapture`
#[test]
#[ignore]
fn dump_knots() {
    let (Ok(root), Ok(dir)) = (std::env::var("GLYPH_TRACER_CORPUS"), std::env::var("GLYPH_TRACER_DUMP")) else { return };
    let dir = std::path::Path::new(&root).join(dir);
    let gray = crate::gray::Gray::load(&dir.join("gray.png")).expect("gray.png");
    let mask = crate::gray::Gray::load(&dir.join("mask.png")).expect("mask.png");
    let opts = crate::TraceOptions::default();
    let found = crate::contour::trace(&gray, &opts.contour);
    let kept: Vec<Vec<Point>> = found.polylines.into_iter().filter(|p| crate::mostly_inside(p, &mask)).collect();
    let scale = opts.fit.scale(glyph_size(&kept));
    let cleaned: Vec<Vec<Point>> = kept.iter().map(|c| clean(c)).collect();
    let near = geom::Neighbours::new(&cleaned);
    eprintln!("tolerance {:.3}, line tolerance {:.3}", scale.tolerance, scale.line_tolerance);
    for (id, pts) in cleaned.iter().enumerate() {
        if pts.len() < 3 {
            continue;
        }
        let fitter = Fitter::new(pts, &scale, &near, id);
        let Some(nodes) = fitter.run() else { continue };
        eprintln!("contour {id}: {} vertices, {} knots", pts.len(), nodes.len());
        for (k, x) in nodes.iter().enumerate() {
            let next = nodes[(k + 1) % nodes.len()].knot.pos;
            let shape = match x.shape {
                outline::Shape::Line => "line ".to_string(),
                outline::Shape::Cubic(a, b) => format!("cubic ({:.1} {:.1}) ({:.1} {:.1})", a.x, a.y, b.x, b.y),
            };
            eprintln!(
                "  {k:3} {:9} v{:5} ({:7.2} {:7.2}) bonus {:.2} len {:6.1} vtol {:.2} {shape}",
                format!("{:?}", x.knot.kind),
                x.knot.i,
                x.knot.pos.x,
                x.knot.pos.y,
                x.knot.bonus,
                x.knot.pos.distance(next),
                fitter.vtol[x.knot.i % fitter.ring.n],
            );
        }
    }
}

#[test]
fn a_sharpened_corner_has_its_room_as_far_as_the_apex() {
    // A square whose corner at (0, 0) is rounded, traced from the corner's
    // apex along the bottom side. The vertex after the apex is 1.5 px from
    // the point where the sides meet and 1.2 px from the bottom side. With the corner
    // put back at that point (0.7 px past the 0.8 px tolerance), the side
    // must still count as holding: the extra room is there in full out to
    // the apex, and only fades beyond it.
    use super::outline::{Knot, KnotKind, Shape};
    let mut pts =
        vec![Point::new(0.45, 1.45), Point::new(0.9, 1.2), Point::new(1.9, 0.55), Point::new(3.0, 0.2), Point::new(4.2, 0.03)];
    pts.extend((5..=100).map(|x| Point::new(x as f64, 0.0)));
    pts.extend((1..=100).map(|y| Point::new(100.0, y as f64)));
    pts.extend((0..100).rev().map(|x| Point::new(x as f64, 100.0)));
    pts.extend((3..100).rev().map(|y| Point::new(0.0, y as f64)));
    pts.push(Point::new(0.25, 2.1));
    let scale = FitOptions { tolerance: Some(0.8), ..FitOptions::default() }.scale(100.0);
    let near = geom::Neighbours::new(std::slice::from_ref(&pts));
    let fitter = Fitter::new(&pts, &scale, &near, 0);
    let corner = Point::new(0.0, 0.0);
    let moved = pts[0].distance(corner);
    let ka = Knot { i: 0, on: true, pos: corner, tan: None, kind: KnotKind::Corner, bonus: moved - 0.8 };
    let kb = Knot { i: 100, on: true, pos: pts[100], tan: None, kind: KnotKind::Corner, bonus: 0.0 };
    assert!(fitter.holds(&Shape::Line, &ka, &kb, 100));
    // Without the allowance the same line does not hold.
    assert!(!fitter.holds(&Shape::Line, &Knot { bonus: 0.0, ..ka }, &kb, 100));
}

/// A tool for reading the corpus: one line per segment shorter than 2 px on
/// the faces that are not held out (`hillclimb/split.txt`), with the kinds of
/// the knots at its ends and the shapes around it.
/// `GLYPH_TRACER_CORPUS=corpus cargo test --release survey_short -- --ignored --nocapture`
#[test]
#[ignore]
fn survey_short() {
    let Ok(root) = std::env::var("GLYPH_TRACER_CORPUS") else { return };
    let root = std::path::Path::new(&root);
    let split = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/hillclimb/split.txt")).expect("split.txt");
    let held: Vec<&str> = split.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    let index = std::fs::read_to_string(root.join("index.csv")).expect("index.csv");
    let opts = crate::TraceOptions::default();
    for line in index.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let (face, dir) = (cols[0], cols[2]);
        if held.contains(&face) {
            continue;
        }
        let Ok(gray) = crate::gray::Gray::load(&root.join(dir).join("gray.png")) else { continue };
        let Ok(mask) = crate::gray::Gray::load(&root.join(dir).join("mask.png")) else { continue };
        let found = crate::contour::trace(&gray, &opts.contour);
        let kept: Vec<Vec<Point>> = found.polylines.into_iter().filter(|p| crate::mostly_inside(p, &mask)).collect();
        let scale = opts.fit.scale(glyph_size(&kept));
        let cleaned: Vec<Vec<Point>> = kept.iter().map(|c| clean(c)).collect();
        let near = geom::Neighbours::new(&cleaned);
        for (id, pts) in cleaned.iter().enumerate() {
            if pts.len() < 3 {
                continue;
            }
            let fitter = Fitter::new(pts, &scale, &near, id);
            let Some(nodes) = fitter.run() else { continue };
            let len = nodes.len();
            let name = |s: &outline::Shape| if matches!(s, outline::Shape::Line) { "L" } else { "C" };
            for k in 0..len {
                let (a, b) = (&nodes[k], &nodes[(k + 1) % len]);
                let d = a.knot.pos.distance(b.knot.pos);
                if d >= 2.0 {
                    continue;
                }
                let prev = &nodes[(k + len - 1) % len];
                eprintln!(
                    "SHORT\t{dir}\t{id}\t{:?}\t{:?}\t{}{}{}\t{d:.2}\t{:.1},{:.1}\tthin {:.2}",
                    a.knot.kind,
                    b.knot.kind,
                    name(&prev.shape),
                    name(&a.shape),
                    name(&b.shape),
                    a.knot.pos.x,
                    a.knot.pos.y,
                    fitter.vtol[a.knot.i % fitter.ring.n],
                );
                // The extremum's overshoot past the other knot, along its axis.
                let (e, o) = if a.knot.kind == outline::KnotKind::Extremum { (a, b) } else { (b, a) };
                if let (outline::KnotKind::Extremum, Some(t)) = (e.knot.kind, e.knot.tan) {
                    let over = if t.x.abs() > 0.5 { (e.knot.pos.y - o.knot.pos.y).abs() } else { (e.knot.pos.x - o.knot.pos.x).abs() };
                    let apex = fitter.ring.p[o.knot.i % fitter.ring.n];
                    eprintln!("OVER\t{dir}\t{:?}\t{d:.2}\t{over:.3}\tbonus {:.2}\tmoved {:.2}", o.knot.kind, o.knot.bonus, o.knot.pos.distance(apex));
                }
            }
        }
    }
}

#[test]
fn a_corner_between_a_line_and_a_curve_goes_where_they_would_meet() {
    // A half disc: the arc leaves the straight side at right angles, level
    // at both corners, and the scan has rounded both. The corner belongs
    // where the arc, read beyond the rounding, meets the side, not on the
    // rounded polyline; and a curve fitted without the rounding leaves the
    // corner level, so no extra point is needed a pixel further on to mark
    // the top and the bottom of the arc.
    let fine = outline((50.0, 20.0), &[A(50.0, 120.0, 100.0, -FRAC_PI_2, FRAC_PI_2), L(50.0, 20.0)]);
    for seed in [3, 4, 5] {
        let poly = soften(&sample(&fine, 0.05, seed), 6);
        let path = fit(&poly, &FitOptions { tolerance: Some(0.8), ..FitOptions::default() });
        assert_valid(&path);
        let found = corners(&path);
        assert_eq!(found.len(), 2, "{found:?}");
        for truth in [Point::new(50.0, 20.0), Point::new(50.0, 220.0)] {
            let apex = poly.iter().map(|p| p.distance(truth)).fold(f64::MAX, f64::min);
            let got = found.iter().map(|p| p.distance(truth)).fold(f64::MAX, f64::min);
            assert!(apex > 0.7 && got < 0.35, "the polyline comes within {apex:.2} px of the corner, the outline's corner {got:.2}");
        }
        let short = segs(&path).iter().filter(|s| s.start().distance(s.end()) < 2.0).count();
        assert_eq!((counts(&path), short), ((1, 2), 0), "{path:?}");
    }
}
