//! Fit cubic Beziers to a closed polyline, following type conventions:
//! on-curve points at x/y extrema with horizontal/vertical handles there,
//! straight lines where the edge is straight, hard corners kept hard.
//!
//! # The algorithm
//!
//! The input is a dense, slightly noisy closed polyline (about one vertex per
//! pixel). Nothing below trusts a single vertex: every decision is made over
//! a stretch of arc length.
//!
//! 1. **Corners** (`find_corners`). For every vertex, the turn between the
//!    chord arriving over the last `w` pixels of arc and the chord leaving
//!    over the next `w` (`w = corner_window`). A corner is a local maximum of
//!    that turn that is above `corner_angle` and that *stands out*: the turn
//!    measured `w` before and `w` after it must be much smaller. The second
//!    test is what tells a corner from a tight round end, where the turn is
//!    high everywhere. The corner is then moved to the vertex that sticks out
//!    furthest from the chord across it, which is the tip.
//!
//! 2. **Lines** (`classify_run`, `find_lines`). The corners cut the outline
//!    into runs. A run that stays within `line_tolerance` of its
//!    least-squares line is one line. Inside the other runs (and around a
//!    contour with no corners) straight stretches are searched for: a seed
//!    window that fits a line is grown as far as it still fits. Then:
//!    - stretches parted only by a bump or ripple are one line again;
//!    - stretches that are pieces of one flat curve (which fits a line
//!      piecewise over a surprising length) are thrown out: they follow one
//!      another at nearly the same angle, and one parabola fits them all;
//!    - a free end is cut back to where the edge leaves the line (`trim_end`),
//!      so that the curve that follows starts on the line, tangent to it, at
//!      the point where the bend begins.
//!
//!    A stretch must be `min_line_length` long (and an eighth of the contour's
//!    size, unless it starts at a corner), and must not be bowed: an arc
//!    stays within tolerance of a line too, but its offsets are all to one
//!    side in the middle. Only an arc of very large radius is let through.
//!
//! 3. **Knots** (`run`). Lines and curves meet at knots. A corner between two
//!    lines is put at the lines' intersection, and a line's end is put on its
//!    least-squares line, as long as that moves the point by no more than
//!    `corner_snap`: a scan rounds every corner a little, and the lines either
//!    side know better where it was. Lines are *not* snapped to horizontal or
//!    vertical.
//!
//! 4. **Extrema** (`find_extrema`). In every curved stretch the tangent
//!    direction, smoothed over the same window, is followed along the arc.
//!    Where it passes through horizontal or vertical *by a margin on both
//!    sides* (`extrema_margin`), and the outline falls away from that point
//!    by more than twice the tolerance on both sides, there is an extremum;
//!    noise on a flat stretch passes neither test. The point itself is where
//!    a polynomial fitted to the vertices around the crossing has zero slope.
//!    The stretch is split there and the tangent is fixed to exactly
//!    horizontal or vertical. No extremum is ever looked for inside a line.
//!
//! 5. **Curves** (`fit_rec`, `fit_one`). Each piece between knots is fitted by
//!    least squares (Schneider, "An Algorithm for Automatically Fitting
//!    Digitized Curves", Graphics Gems, 1990): chord-length parameters, solve
//!    for the handles, reparameterise with Newton steps, repeat. Where an end
//!    tangent is known (a line, an extremum, an earlier split) only the
//!    handle's length is solved for; at a corner the whole handle is free.
//!    When the error stays above `tolerance` the piece is split, at its
//!    worst point or in the middle, whichever leaves the better halves; the
//!    new on-curve point is smoothed from its neighbours, and both halves
//!    take the tangent measured there.
//!
//! # What the result guarantees
//!
//! - One closed subpath, same winding as the input. The first on-curve point
//!   is the first knot. When the last segment is a line back to it, that line
//!   is left to `ClosePath`.
//! - Every curve is within `tolerance` of every vertex it was fitted to.
//!   Lines are within `line_tolerance`, except that a lone vertex may stray
//!   to twice that, and except near a corner that was put back sharp, where
//!   the outline leaves the (rounded) polyline by up to `corner_snap`.
//! - Joins are either hard corners or exactly tangent-continuous.
//! - Too little to work with (fewer than three distinct points, or a result
//!   that does not close) comes back as the polygon itself.

// `!(x > 0.0)` is written on purpose throughout: unlike `x <= 0.0` it is also
// true of NaN, which is exactly what those guards are for.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use kurbo::{BezPath, PathEl, Point, Vec2};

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
    /// Arc length, in pixels, either side of a vertex over which directions
    /// are measured: for the turn at a corner and for the smoothed tangent.
    pub corner_window: f64,
    /// A corner or a line's end may be moved this many pixels off the
    /// polyline, onto the straight edges that meet there. 0 turns this off.
    pub corner_snap: f64,
    /// Shortest straight stretch, in pixels, that becomes a line when it is
    /// part of a longer smooth run. Runs between two corners are not held to it.
    pub min_line_length: f64,
    /// The tangent must pass this many degrees beyond horizontal/vertical on
    /// both sides before an extremum is marked.
    pub extrema_margin: f64,
}

impl Default for FitOptions {
    fn default() -> Self {
        FitOptions {
            tolerance: 0.35,
            corner_angle: 35.0,
            line_tolerance: 0.3,
            extrema: true,
            corner_window: 3.5,
            corner_snap: 2.0,
            min_line_length: 16.0,
            extrema_margin: 6.0,
        }
    }
}

/// Fit one closed polyline. Returns a single closed subpath (MoveTo, then
/// LineTo/CurveTo elements, then ClosePath) that keeps the polyline's winding.
pub fn fit(polyline: &[Point], opts: &FitOptions) -> BezPath {
    let pts = clean(polyline);
    if pts.len() < 3 {
        return polygon(&pts);
    }
    let fitter = Fitter::new(&pts, opts);
    fitter.run().and_then(|(start, segs)| assemble(start, &segs)).unwrap_or_else(|| polygon(&pts))
}

// ---------------------------------------------------------------------------
// Constants that are not worth an option.

/// A straight stretch inside a smooth run must be at least this fraction of
/// the contour's larger dimension (and at least `min_line_length`).
const LINE_MIN_FRACTION: f64 = 0.12;
/// Largest bow (sagitta of the residuals), as a fraction of `line_tolerance`,
/// a straight stretch may have.
const BOW_FRACTION: f64 = 0.6;
/// Bows are only held against a stretch when they mean a radius of less than
/// this many times the contour's larger dimension.
const FLAT_RADIUS: f64 = 3.0;
/// Seed lengths tried for a straight stretch starting at a corner, in units
/// of the minimum length.
const CORNER_SEEDS: [f64; 3] = [1.0, 1.4, 2.0];
/// A free line end is certainly on the line where the mean offset over a
/// window is below this fraction of `line_tolerance`.
const TRIM_FRACTION: f64 = 0.35;
/// Straight stretches that follow one another within this many degrees are a
/// chain: pieces of a flat curve, not lines.
const FLAT_CURVE_ANGLE: f64 = 12.0;
/// A stretch in a chain is dropped when a neighbour in the chain is at least
/// this fraction of its length.
const CHAIN_RIVAL: f64 = 0.4;
/// A corner must exceed the mean turn one window before and after it by this
/// fraction of its own turn.
const CORNER_PROMINENCE: f64 = 0.5;
/// Vertices whose tangent is within this many degrees of horizontal/vertical
/// are used to locate an extremum.
const EXTREMUM_FIT_ANGLE: f64 = 15.0;
/// An extremum must stand this many tolerances clear of the outline either
/// side of it; less is a bump, not a feature.
const EXTREMUM_DEPTH: f64 = 2.0;
/// Newton reparameterisation rounds per fit.
const REPARAM_ROUNDS: usize = 16;
/// Do not bother reparameterising a fit whose error is this many times the
/// tolerance (or, for a long stretch, this many hundredths of its length).
const HOPELESS: f64 = 8.0;
/// Handle length limits, as fractions of the fitted stretch's arc length.
const MIN_HANDLE: f64 = 0.05;
const MAX_HANDLE: f64 = 1.0;

// ---------------------------------------------------------------------------
// Small helpers.

/// Drop non-finite points and consecutive duplicates (including last == first).
fn clean(polyline: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(polyline.len());
    for &p in polyline {
        if !(p.x.is_finite() && p.y.is_finite()) {
            continue;
        }
        if out.last().is_some_and(|q| q.distance(p) < 1e-9) {
            continue;
        }
        out.push(p);
    }
    while out.len() > 1 && out[0].distance(out[out.len() - 1]) < 1e-9 {
        out.pop();
    }
    out
}

/// The polyline itself as a closed path: what is returned when there is too
/// little to fit.
fn polygon(pts: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    let Some(&first) = pts.first() else { return path };
    path.push(PathEl::MoveTo(first));
    for &p in &pts[1..] {
        path.push(PathEl::LineTo(p));
    }
    path.push(PathEl::ClosePath);
    path
}

fn unit(v: Vec2) -> Option<Vec2> {
    let l = v.hypot();
    (l > 1e-12 && l.is_finite()).then(|| v / l)
}

/// Cumulative arc length of an open polyline; `out[i]` is the length up to `pts[i]`.
fn cumulative(pts: &[Point]) -> Vec<f64> {
    let mut out = Vec::with_capacity(pts.len());
    let mut s = 0.0;
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            s += p.distance(pts[i - 1]);
        }
        out.push(s);
    }
    out
}

/// The point at arc length `s` along an open polyline (clamped to its ends).
fn point_at(pts: &[Point], cum: &[f64], s: f64) -> Point {
    let last = pts.len() - 1;
    if s <= 0.0 {
        return pts[0];
    }
    if s >= cum[last] {
        return pts[last];
    }
    let i = cum.partition_point(|&v| v <= s).clamp(1, last);
    let span = cum[i] - cum[i - 1];
    if span <= 0.0 {
        return pts[i];
    }
    pts[i - 1].lerp(pts[i], (s - cum[i - 1]) / span)
}

/// Solve a small dense linear system in place (Gaussian elimination with
/// partial pivoting). `None` when it is singular.
fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N], k: usize) -> Option<[f64; N]> {
    let scale = (0..k).map(|i| a[i][i].abs()).fold(0.0, f64::max);
    if !(scale > 0.0) {
        return None;
    }
    for col in 0..k {
        let piv = (col..k).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[piv][col].abs() < 1e-10 * scale {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for row in col + 1..k {
            let f = a[row][col] / a[col][col];
            for c in col..k {
                a[row][c] -= f * a[col][c];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..k).rev() {
        let mut v = b[row];
        for c in row + 1..k {
            v -= a[row][c] * x[c];
        }
        x[row] = v / a[row][row];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

// ---------------------------------------------------------------------------
// The polyline as a ring.

/// The closed polyline laid out three times in a row, so that any stretch up
/// to a full lap is a plain index range with no wrap-around: vertex `i` of the
/// input is at `i`, `i + n` and `i + 2n`.
struct Ring {
    n: usize,
    /// Perimeter.
    len: f64,
    p: Vec<Point>,
    /// Arc length up to each entry of `p`.
    s: Vec<f64>,
    /// Prefix sums of x, y, xx, xy, yy (relative to `origin`), for O(1) line fits.
    origin: Point,
    sums: Vec<[f64; 5]>,
}

impl Ring {
    fn new(pts: &[Point]) -> Ring {
        let n = pts.len();
        let p: Vec<Point> = (0..3 * n + 1).map(|i| pts[i % n]).collect();
        let s = cumulative(&p);
        let len = s[n];
        let origin = pts[0];
        let mut sums = Vec::with_capacity(p.len() + 1);
        let mut acc = [0.0; 5];
        sums.push(acc);
        for q in &p {
            let (x, y) = (q.x - origin.x, q.y - origin.y);
            acc = [acc[0] + x, acc[1] + y, acc[2] + x * x, acc[3] + x * y, acc[4] + y * y];
            sums.push(acc);
        }
        Ring { n, len, p, s, origin, sums }
    }

    fn at(&self, s: f64) -> Point {
        point_at(&self.p, &self.s, s)
    }

    /// First index whose arc length is >= `s`.
    fn idx_ge(&self, s: f64) -> usize {
        self.s.partition_point(|&v| v < s).min(self.s.len() - 1)
    }

    /// Last index whose arc length is <= `s`.
    fn idx_le(&self, s: f64) -> usize {
        self.s.partition_point(|&v| v <= s).saturating_sub(1)
    }

    /// Turn, in degrees, between the chord over the `w` of arc before `s` and
    /// the chord over the `w` after it.
    fn turn_at(&self, s: f64, w: f64) -> f64 {
        let (a, b, c) = (self.at(s - w), self.at(s), self.at(s + w));
        let (u, v) = (b - a, c - b);
        if u.hypot2() < 1e-18 || v.hypot2() < 1e-18 {
            return 0.0;
        }
        u.cross(v).atan2(u.dot(v)).abs().to_degrees()
    }

    /// Total-least-squares line through vertices `i..=j`, pointing the way the
    /// polyline travels.
    fn tls(&self, i: usize, j: usize) -> Option<LineFit> {
        self.tls_skipping(i, j, None)
    }

    /// The same, leaving out the vertices `skip.0..=skip.1` (which must lie
    /// strictly inside the range).
    fn tls_skipping(&self, i: usize, j: usize, skip: Option<(usize, usize)>) -> Option<LineFit> {
        if j <= i {
            return None;
        }
        let (a, mut b) = (self.sums[i], self.sums[j + 1]);
        let mut m = (j + 1 - i) as f64;
        if let Some((s0, s1)) = skip {
            for c in 0..5 {
                b[c] -= self.sums[s1 + 1][c] - self.sums[s0][c];
            }
            m -= (s1 + 1 - s0) as f64;
        }
        let (mx, my) = ((b[0] - a[0]) / m, (b[1] - a[1]) / m);
        let cxx = (b[2] - a[2]) / m - mx * mx;
        let cxy = (b[3] - a[3]) / m - mx * my;
        let cyy = (b[4] - a[4]) / m - my * my;
        if !(cxx + cyy > 1e-12) {
            return None;
        }
        let th = 0.5 * (2.0 * cxy).atan2(cxx - cyy);
        let mut d = Vec2::new(th.cos(), th.sin());
        if d.dot(self.p[j] - self.p[i]) < 0.0 {
            d = -d;
        }
        Some(LineFit { c: Point::new(self.origin.x + mx, self.origin.y + my), d })
    }
}

/// An infinite line: a point on it and a unit direction.
#[derive(Clone, Copy, Debug)]
struct LineFit {
    c: Point,
    d: Vec2,
}

impl LineFit {
    /// Signed distance of `p` from the line.
    fn offset(&self, p: Point) -> f64 {
        self.d.cross(p - self.c)
    }

    fn project(&self, p: Point) -> Point {
        self.c + self.d * self.d.dot(p - self.c)
    }

    fn intersect(&self, other: &LineFit) -> Option<Point> {
        let cross = self.d.cross(other.d);
        // Lines closer than 10 degrees to parallel meet too far away to trust.
        if cross.abs() < 0.17 {
            return None;
        }
        let t = (other.c - self.c).cross(other.d) / cross;
        Some(self.c + self.d * t)
    }
}

// ---------------------------------------------------------------------------
// Segmentation: corners, lines, knots.

#[derive(Clone, Copy, Debug)]
enum Kind {
    Curve,
    Line(LineFit),
}

/// A stretch of the ring between two knots, which sit at vertices `i0` and `i1`.
#[derive(Clone, Copy, Debug)]
struct Piece {
    i0: usize,
    i1: usize,
    kind: Kind,
}

impl Piece {
    fn line(&self) -> Option<LineFit> {
        match self.kind {
            Kind::Line(lf) => Some(lf),
            Kind::Curve => None,
        }
    }
}

/// One output segment; it starts where the previous one ended.
#[derive(Clone, Copy, Debug)]
enum Seg {
    Line(Point),
    Cubic(Point, Point, Point),
}

struct Fitter<'a> {
    ring: Ring,
    opts: &'a FitOptions,
    /// Direction window (arc length either side).
    w: f64,
    /// Arc length next to a corner that is left out of line fits: the scan
    /// rounds the corner there.
    trim: f64,
    /// A straight stretch ending this close to a corner runs into it.
    attach: f64,
    /// Minimum length of a straight stretch inside a smooth run.
    lmin: f64,
    /// Minimum length of a straight stretch that starts at a corner.
    lmin_corner: f64,
    /// Extrema are not marked closer than this to a knot or to each other.
    min_sep: f64,
    /// An arc of at least this radius counts as straight where it stays
    /// within the line tolerance.
    flat_radius: f64,
}

impl<'a> Fitter<'a> {
    fn new(pts: &[Point], opts: &'a FitOptions) -> Fitter<'a> {
        let ring = Ring::new(pts);
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in pts {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        let size = (x1 - x0).max(y1 - y0);
        let w = opts.corner_window.max(0.1).min(ring.len / 12.0);
        let lmin_corner = opts.min_line_length.max(2.0 * w);
        Fitter {
            w,
            trim: 0.5 * w,
            attach: w,
            lmin: lmin_corner.max(LINE_MIN_FRACTION * size),
            lmin_corner,
            min_sep: 4.0_f64.min(ring.len / 16.0),
            flat_radius: FLAT_RADIUS * size.max(1.0),
            ring,
            opts,
        }
    }

    fn run(&self) -> Option<(Point, Vec<Seg>)> {
        let n = self.ring.n;
        let (corners, seam) = self.find_corners();
        let mut is_corner_vertex = vec![false; n];
        for &c in &corners {
            is_corner_vertex[c] = true;
        }

        // Cut the ring into pieces: lines and curves, knots at their ends.
        let mut pieces: Vec<Piece> = Vec::new();
        if corners.is_empty() {
            // A smooth contour. Open it where it turns most (never inside a
            // straight stretch) and look for lines.
            let run = self.classify_run(seam, seam + n, false, false);
            let lines: Vec<Piece> = run.into_iter().filter(|p| p.line().is_some()).collect();
            if lines.is_empty() {
                return self.fit_closed(seam);
            }
            // Start at the first line instead, so no knot is left at the seam.
            for (k, l) in lines.iter().enumerate() {
                pieces.push(*l);
                let next = if k + 1 < lines.len() { lines[k + 1].i0 } else { lines[0].i0 + n };
                if next > l.i1 {
                    pieces.push(Piece { i0: l.i1, i1: next, kind: Kind::Curve });
                }
            }
        } else {
            for (k, &a) in corners.iter().enumerate() {
                let b = if k + 1 < corners.len() { corners[k + 1] } else { corners[0] + n };
                pieces.extend(self.classify_run(a, b, true, true));
            }
        }

        // Knot k is where piece k starts. It is hard when it is a detected
        // corner, or when two lines meet there.
        let k = pieces.len();
        let prev = |i: usize| (i + k - 1) % k;
        let hard: Vec<bool> = (0..k)
            .map(|i| {
                is_corner_vertex[pieces[i].i0 % n]
                    || (pieces[prev(i)].line().is_some() && pieces[i].line().is_some())
            })
            .collect();
        let snap = self.opts.corner_snap.max(0.0);
        let pos: Vec<Point> = (0..k)
            .map(|i| {
                let apex = self.ring.p[pieces[i].i0];
                let near = |q: &Point| q.distance(apex) <= snap;
                match (pieces[prev(i)].line(), pieces[i].line()) {
                    (Some(l1), Some(l2)) => l1.intersect(&l2).filter(near).unwrap_or_else(|| {
                        // Nearly parallel, or meeting far away: stay between them.
                        let (q1, q2) = (l1.project(apex), l2.project(apex));
                        if near(&q1) && near(&q2) { q1.midpoint(q2) } else { apex }
                    }),
                    (Some(l), None) | (None, Some(l)) => {
                        // A line flowing into a curve always ends on the line,
                        // so the join can be tangent.
                        let q = l.project(apex);
                        if !hard[i] || near(&q) { q } else { apex }
                    }
                    (None, None) => apex,
                }
            })
            .collect();

        let mut segs = Vec::new();
        for i in 0..k {
            let pc = &pieces[i];
            let (j, jj) = ((i + 1) % k, (i + 2) % k);
            match pc.kind {
                Kind::Line(_) => segs.push(Seg::Line(pos[j])),
                Kind::Curve => {
                    // At a smooth knot the neighbour is a line: take its
                    // direction as drawn, so the join is exactly tangent.
                    let t1 = match (hard[i], pieces[prev(i)].line()) {
                        (false, Some(lf)) => Some(unit(pos[i] - pos[prev(i)]).unwrap_or(lf.d)),
                        _ => None,
                    };
                    let t2 = match (hard[j], pieces[j].line()) {
                        (false, Some(lf)) => Some(unit(pos[jj] - pos[j]).unwrap_or(lf.d)),
                        _ => None,
                    };
                    let mut q = Vec::with_capacity(pc.i1 - pc.i0 + 1);
                    q.push(pos[i]);
                    q.extend_from_slice(&self.ring.p[pc.i0 + 1..pc.i1]);
                    q.push(pos[j]);
                    self.fit_open(&q, t1, t2, &mut segs);
                }
            }
        }
        Some((pos[0], segs))
    }

    /// Corner vertices (ascending), and the vertex with the largest turn.
    fn find_corners(&self) -> (Vec<usize>, usize) {
        let r = &self.ring;
        let (n, w) = (r.n, self.w);
        let turn: Vec<f64> = (0..n).map(|i| r.turn_at(r.s[n + i], w)).collect();
        let seam = (0..n).max_by(|&i, &j| turn[i].total_cmp(&turn[j]).then(j.cmp(&i))).unwrap_or(0);
        // Two corners closer than this are one.
        let sep = 0.75 * w;
        let mut corners = Vec::new();
        for i in 0..n {
            let t = turn[i];
            if t < self.opts.corner_angle {
                continue;
            }
            let si = r.s[n + i];
            // A local maximum of the turn. Ties go to the earliest vertex.
            let mut is_max = true;
            let mut j = n + i + 1;
            while j < r.s.len() && r.s[j] - si <= sep {
                if turn[j % n] > t {
                    is_max = false;
                    break;
                }
                j += 1;
            }
            let mut j = n + i - 1;
            while is_max && si - r.s[j] <= sep {
                if turn[j % n] >= t {
                    is_max = false;
                }
                if j == 0 {
                    break;
                }
                j -= 1;
            }
            if !is_max {
                continue;
            }
            // The turn is high all around a sharp tip. The corner itself is
            // the vertex that sticks out furthest from the chord across it.
            let base = LineFit { c: r.at(si - w), d: unit(r.at(si + w) - r.at(si - w)).unwrap_or(Vec2::new(1.0, 0.0)) };
            let far = |j: usize| (r.p[j] - base.c).hypot2() - base.d.dot(r.p[j] - base.c).powi(2);
            let apex = (r.idx_ge(si - w)..=r.idx_le(si + w))
                .max_by(|&a, &b| far(a).total_cmp(&far(b)).then(b.cmp(&a)))
                .unwrap_or(n + i);
            // It must stand out from its surroundings; on a tight round end
            // the turn is as high one window further along.
            let sa = r.s[apex];
            let t = r.turn_at(sa, w);
            let around = 0.5 * (r.turn_at(sa - w, w) + r.turn_at(sa + w, w));
            if t >= self.opts.corner_angle && t - around >= CORNER_PROMINENCE * t {
                corners.push(apex % n);
            }
        }
        corners.sort_unstable();
        corners.dedup();
        (corners, seam)
    }

    /// Cut the run from vertex `a` to vertex `b` into lines and curves.
    /// `ca`/`cb` say whether the run's ends are corners.
    fn classify_run(&self, a: usize, b: usize, ca: bool, cb: bool) -> Vec<Piece> {
        let r = &self.ring;
        let curve = Piece { i0: a, i1: b, kind: Kind::Curve };
        // The part of the run that line fits may use.
        let lo = if ca { r.idx_ge(r.s[a] + self.trim).min(b) } else { a };
        let hi = if cb { r.idx_le(r.s[b] - self.trim).max(a) } else { b };
        if ca && cb {
            if hi < lo + 3 || r.s[hi] - r.s[lo] < 3.0 * self.w {
                let kind = self.short_line(a, b).map_or(Kind::Curve, Kind::Line);
                return vec![Piece { i0: a, i1: b, kind }];
            }
            if let Some(lf) = self.check_line(lo, hi, None, f64::INFINITY) {
                return vec![Piece { i0: a, i1: b, kind: Kind::Line(lf) }];
            }
        }
        if hi <= lo {
            return vec![curve];
        }
        let lines = self.find_lines(a, b, lo, hi, ca, cb);
        let mut out = Vec::with_capacity(2 * lines.len() + 1);
        let mut cur = a;
        for l in lines {
            if l.i0 > cur {
                out.push(Piece { i0: cur, i1: l.i0, kind: Kind::Curve });
            }
            cur = l.i1;
            out.push(l);
        }
        if cur < b {
            out.push(Piece { i0: cur, i1: b, kind: Kind::Curve });
        }
        out
    }

    /// A run between two corners too short for a least-squares direction: is
    /// it a line? The corners are rounded by about the same amount, so the
    /// chord between them has the right direction; the vertices in the middle
    /// of the run say where the line lies.
    fn short_line(&self, a: usize, b: usize) -> Option<LineFit> {
        let r = &self.ring;
        let (pa, pb) = (r.p[a], r.p[b]);
        let d = unit(pb - pa)?;
        if b <= a + 1 {
            return Some(LineFit { c: pa.midpoint(pb), d });
        }
        let quarter = 0.25 * (r.s[b] - r.s[a]);
        let middle = |i: &usize| r.s[*i] - r.s[a] >= quarter && r.s[b] - r.s[*i] >= quarter;
        let mut mid: Vec<usize> = (a + 1..b).filter(middle).collect();
        if mid.is_empty() {
            mid = (a + 1..b).collect();
        }
        let m = mid.len() as f64;
        let c = Point::new(
            mid.iter().map(|&i| r.p[i].x).sum::<f64>() / m,
            mid.iter().map(|&i| r.p[i].y).sum::<f64>() / m,
        );
        let lf = LineFit { c, d };
        let tol = self.opts.line_tolerance;
        let ok = mid.iter().all(|&i| lf.offset(r.p[i]).abs() <= tol)
            && (a + 1..b).all(|i| lf.offset(r.p[i]).abs() <= 2.0 * tol);
        ok.then_some(lf)
    }

    /// The least-squares line through vertices `i..=j`, if they stay within
    /// `line_tolerance` of it and are bowed by less than `bow_limit`. The
    /// vertices `skip.0..=skip.1` are left out of both the fit and the test.
    fn check_line(&self, i: usize, j: usize, skip: Option<(usize, usize)>, bow_limit: f64) -> Option<LineFit> {
        let r = &self.ring;
        let lf = r.tls_skipping(i, j, skip)?;
        let tol = self.opts.line_tolerance;
        // Bow: mean offset of the middle third against the outer thirds. For
        // an arc with sagitta h that difference is 4h/9.
        let t0 = lf.d.dot(r.p[i] - lf.c);
        let t1 = lf.d.dot(r.p[j] - lf.c);
        let (ta, tb) = (t0 + (t1 - t0) / 3.0, t0 + 2.0 * (t1 - t0) / 3.0);
        let (mut mid, mut nmid, mut out, mut nout) = (0.0, 0usize, 0.0, 0usize);
        // A lone vertex may stray up to twice the tolerance (a speck of ink,
        // a noisy pixel); two in a row, or more than a few in all, may not.
        let (mut strays, mut last_strayed, mut sq) = (0usize, false, 0.0);
        let (mut count, mut m) = (0usize, i);
        while m <= j {
            if let Some((s0, s1)) = skip
                && m == s0
            {
                m = s1 + 1;
                last_strayed = false;
                continue;
            }
            let v = r.p[m] - lf.c;
            m += 1;
            count += 1;
            let e = lf.d.cross(v);
            let strayed = e.abs() > tol;
            if strayed && (last_strayed || e.abs() > 2.0 * tol) {
                return None;
            }
            strays += usize::from(strayed);
            sq += e * e;
            last_strayed = strayed;
            let t = lf.d.dot(v);
            if t >= ta && t <= tb {
                mid += e;
                nmid += 1;
            } else {
                out += e;
                nout += 1;
            }
        }
        if strays * 25 > count {
            return None;
        }
        if nmid >= 3 && nout >= 6 {
            let bow = 2.25 * (mid / nmid as f64 - out / nout as f64).abs();
            // On a short stretch the noise alone can look like a bow: allow
            // for what the scatter of the offsets could produce by chance.
            let scatter = (sq / (nmid + nout) as f64).sqrt();
            let chance = 2.5 * 2.25 * scatter * (1.0 / nmid as f64 + 1.0 / nout as f64).sqrt();
            // And an arc of very large radius is, for our purposes, a line:
            // on a long stretch only a bow that means a tighter arc counts.
            let flat = (t1 - t0).powi(2) / (8.0 * self.flat_radius);
            if bow > bow_limit.max(chance).max(flat) {
                return None;
            }
        }
        Some(lf)
    }

    /// Do vertices `i..=j` all lie within `limit` of one parabola drawn on
    /// their chord? True of a stretch of flat curve, however long.
    fn one_flat_arc(&self, i: usize, j: usize, limit: f64) -> bool {
        let r = &self.ring;
        let Some(d) = unit(r.p[j] - r.p[i]) else { return false };
        let half = 0.5 * r.p[i].distance(r.p[j]);
        let mid = r.p[i].midpoint(r.p[j]);
        // Offsets across the chord as a quadratic in the position along it
        // (scaled to -1..1 to keep the sums tame).
        let coords = |q: &Point| (d.dot(*q - mid) / half, d.cross(*q - mid));
        let mut a = [[0.0; 3]; 3];
        let mut b = [0.0; 3];
        for q in &r.p[i..=j] {
            let (t, e) = coords(q);
            let pow = [1.0, t, t * t];
            for row in 0..3 {
                for col in 0..3 {
                    a[row][col] += pow[row] * pow[col];
                }
                b[row] += pow[row] * e;
            }
        }
        let Some(c) = solve(a, b, 3) else { return false };
        r.p[i..=j].iter().all(|q| {
            let (t, e) = coords(q);
            (e - (c[0] + c[1] * t + c[2] * t * t)).abs() <= limit
        })
    }

    fn straight(&self, i: usize, j: usize) -> bool {
        self.check_line(i, j, None, BOW_FRACTION * self.opts.line_tolerance).is_some()
    }

    /// Extend a straight stretch `i..=j` to the right, no further than `limit`.
    fn grow_right(&self, i: usize, j: usize, limit: usize) -> usize {
        let (mut good, mut step) = (j, 4usize);
        loop {
            let cand = (good + step).min(limit);
            if cand == good {
                return good;
            }
            if self.straight(i, cand) {
                good = cand;
                step *= 2;
                continue;
            }
            let (mut ok, mut bad) = (good, cand);
            while bad - ok > 1 {
                let m = (ok + bad) / 2;
                if self.straight(i, m) { ok = m } else { bad = m }
            }
            return ok;
        }
    }

    /// Extend a straight stretch `i..=j` to the left, no further than `limit`.
    fn grow_left(&self, i: usize, j: usize, limit: usize) -> usize {
        let (mut good, mut step) = (i, 4usize);
        loop {
            let cand = good.saturating_sub(step).max(limit);
            if cand == good {
                return good;
            }
            if self.straight(cand, j) {
                good = cand;
                step *= 2;
                continue;
            }
            let (mut ok, mut bad) = (good, cand);
            while ok - bad > 1 {
                let m = (ok + bad) / 2;
                if self.straight(m, j) { ok = m } else { bad = m }
            }
            return ok;
        }
    }

    /// Grow the straight stretch `i..=j` both ways, within `floor..=ceil`.
    ///
    /// A seed can start on the last few pixels of a curve; the fit is then
    /// tilted, and growing stops early at the far end. So after growing, pull
    /// both ends in by a window and grow again from the cleaner middle, for as
    /// long as that makes the stretch longer.
    fn grow(&self, i: usize, j: usize, floor: usize, ceil: usize) -> (usize, usize) {
        let r = &self.ring;
        let j0 = self.grow_right(i, j, ceil);
        let mut best = (self.grow_left(i, j0, floor), j0);
        for _ in 0..4 {
            let (i0, j0) = best;
            let i1 = r.idx_ge(r.s[i0] + self.w);
            let j1 = r.idx_le(r.s[j0] - self.w);
            if j1 <= i1 + 2 || !self.straight(i1, j1) {
                break;
            }
            let j2 = self.grow_right(i1, j1, ceil);
            let i2 = self.grow_left(i1, j2, floor);
            if r.s[j2] - r.s[i2] <= r.s[j0] - r.s[i0] + 0.5 * self.w {
                break;
            }
            best = (i2, j2);
        }
        best
    }

    /// Where the free end of a line should be, given a stretch `i..=j` that
    /// was grown until it no longer fitted, and so runs some way into the
    /// curve beyond the line. `front` settles the start, otherwise the end;
    /// `bound` is the last vertex beyond that end that may be looked at. At
    /// most 30% of the stretch is given up.
    ///
    /// Two steps. First walk in from the end until the mean offset from `lf`
    /// over a window of arc is small: the line is certainly still straight
    /// there. Then look at how the edge leaves the line around that point. An
    /// edge that bends away with radius r is offset by x^2 / 2r at a distance
    /// x past the point of tangency and by nothing before it; that hinge
    /// shape is fitted to the offsets for every candidate point of tangency,
    /// and the best one is where the line ends. Getting this right matters: a
    /// curve told to start tangent to the line a few pixels early or late
    /// cannot follow the bend.
    fn trim_end(&self, i: usize, j: usize, lf: &LineFit, front: bool, bound: usize) -> usize {
        let r = &self.ring;
        let tol = self.opts.line_tolerance;
        let span = r.s[j] - r.s[i];
        // Depth: arc length inwards from the end being settled.
        let depth = |k: usize| if front { r.s[k] - r.s[i] } else { r.s[j] - r.s[k] };
        let at_depth = |d: f64| {
            if front { r.idx_ge(r.s[i] + d).min(j) } else { r.idx_le(r.s[j] - d).max(i) }
        };
        let max_depth = 0.3 * span;

        let mut k = if front { i } else { j };
        while depth(k) < max_depth {
            let inner = at_depth(depth(k) + self.w);
            let (from, to) = if front { (k, inner) } else { (inner, k) };
            let sum: f64 = r.p[from..=to].iter().map(|q| lf.offset(*q)).sum();
            if (sum / (to + 1 - from) as f64).abs() <= TRIM_FRACTION * tol {
                break;
            }
            k = if front { k + 1 } else { k - 1 };
        }

        // Outwards from k, as far as the edge stays within 5 tolerances.
        let step = |m: usize| if front { m - 1 } else { m + 1 };
        let mut far = k;
        while far != bound && lf.offset(r.p[step(far)]).abs() <= 5.0 * tol {
            far = step(far);
        }
        // Offsets, by depth, from `far` to three windows inside k. Depth is
        // negative beyond the stretch's end.
        let side = lf.offset(r.p[far]).signum();
        let deepest = at_depth(depth(k) + 3.0 * self.w);
        let mut samples: Vec<(f64, f64)> = Vec::new();
        let mut m = deepest;
        loop {
            let x = if front { r.s[m] - r.s[i] } else { r.s[j] - r.s[m] };
            samples.push((x, lf.offset(r.p[m]) * side));
            if m == far {
                break;
            }
            m = step(m);
        }
        // Try every point of tangency, a quarter pixel apart.
        let mut best: Option<(f64, f64)> = None;
        let (first, last) = (depth(k) - self.w, depth(k) + 3.0 * self.w);
        let mut x0 = first;
        while x0 <= last {
            let hinge = |x: f64| (x0 - x).max(0.0).powi(2);
            let (mut eh, mut hh) = (0.0, 0.0);
            for &(x, e) in &samples {
                eh += e * hinge(x);
                hh += hinge(x) * hinge(x);
            }
            if hh > 1e-12 && eh > 0.0 {
                let c = eh / hh;
                let sse: f64 = samples.iter().map(|&(x, e)| (e - c * hinge(x)).powi(2)).sum();
                if best.is_none_or(|b| sse < b.0) {
                    best = Some((sse, x0));
                }
            }
            x0 += 0.25;
        }
        // With nothing to go by, stay a window inside.
        let target = best.map_or(depth(k) + self.w, |b| b.1);
        at_depth(target.clamp(0.0, max_depth.max(depth(k))))
    }

    /// Straight stretches inside the run `a..=b`, in order. `lo..=hi` is the
    /// part of the run line fits may use.
    fn find_lines(&self, a: usize, b: usize, lo: usize, hi: usize, ca: bool, cb: bool) -> Vec<Piece> {
        let r = &self.ring;
        // (first vertex, last vertex, minimum length)
        let mut raw: Vec<(usize, usize, f64)> = Vec::new();
        let (mut scan_lo, mut scan_hi) = (lo, hi);

        // A stretch that starts at a corner need not be as long: there is no
        // doubt about where it begins. Seeds of a few lengths are tried, so
        // that a patch of noise under one of them does not lose the line.
        if ca {
            for scale in CORNER_SEEDS {
                let reach = scale * self.lmin_corner;
                let j = r.idx_ge(r.s[lo] + reach);
                if j <= hi && r.s[hi] - r.s[lo] >= reach && self.straight(lo, j) {
                    let (_, j2) = self.grow(lo, j, lo, hi);
                    raw.push((lo, j2, self.lmin_corner));
                    scan_lo = j2 + 1;
                    break;
                }
            }
        }
        if cb && scan_lo < hi {
            for scale in CORNER_SEEDS {
                let reach = scale * self.lmin_corner;
                let i = r.idx_le(r.s[hi] - reach);
                if i >= scan_lo && r.s[hi] - r.s[scan_lo] >= reach && self.straight(i, hi) {
                    let (i2, _) = self.grow(i, hi, scan_lo, hi);
                    raw.push((i2, hi, self.lmin_corner));
                    scan_hi = i2.saturating_sub(1);
                    break;
                }
            }
        }
        // Everything in between: slide a seed window, grow what fits.
        let mut i = scan_lo;
        let mut floor = scan_lo;
        while i < scan_hi && r.s[scan_hi] - r.s[i] >= self.lmin {
            let j = r.idx_ge(r.s[i] + self.lmin);
            if j > scan_hi {
                break;
            }
            if self.straight(i, j) {
                let (i2, j2) = self.grow(i, j, floor, scan_hi);
                raw.push((i2, j2, self.lmin));
                i = j2 + 1;
                floor = i;
            } else {
                i = r.idx_ge(r.s[i] + 0.25 * self.lmin).max(i + 1);
            }
        }
        raw.sort_by_key(|t| t.0);

        // The part of two neighbouring stretches that can be trusted: the
        // far third of each is left out, unless it ends at a corner, because
        // a stretch runs on into whatever lies beyond its line.
        let trusted = |p: &(usize, usize, f64), q: &(usize, usize, f64)| {
            let from = if ca && p.0 == lo {
                p.0
            } else {
                r.idx_ge(r.s[p.0] + 0.3 * (r.s[p.1] - r.s[p.0])).min(p.1 - 1)
            };
            let to = if cb && q.1 == hi {
                q.1
            } else {
                r.idx_le(r.s[q.1] - 0.3 * (r.s[q.1] - r.s[q.0])).max(q.0 + 1)
            };
            (from, to)
        };
        let limit = self.opts.tolerance.max(self.opts.line_tolerance);

        // A bump or a ripple on a straight edge stops a stretch, and the next
        // one starts beyond it. Two stretches are one line when they fit a
        // common line once the vertices around their meeting are left out.
        // Pieces of a flat curve never pass: together they are bowed four
        // times as much as apart. The two are joined into one when the
        // vertices between them are within the fitting tolerance, and
        // otherwise kept as two lines, with the bump fitted as a curve
        // between them.
        let bow = BOW_FRACTION * self.opts.line_tolerance;
        let mut raw2: Vec<(usize, usize, f64)> = Vec::with_capacity(raw.len());
        let mut same_line: Vec<bool> = Vec::new();
        for t in raw {
            if let Some(&last) = raw2.last() {
                let (from, to) = trusted(&last, &t);
                let z0 = r.idx_le(r.s[last.1] - 2.0 * self.w).max(from + 1);
                let z1 = r.idx_ge(r.s[t.0] + 2.0 * self.w).min(to - 1);
                let common = if z0 <= z1 { self.check_line(from, to, Some((z0, z1)), bow) } else { None };
                if let Some(lf) = common
                    && (z0..=z1).all(|m| lf.offset(r.p[m]).abs() <= limit)
                {
                    let k = raw2.len() - 1;
                    raw2[k] = (last.0, t.1, last.2.min(t.2));
                    continue;
                }
                same_line.push(common.is_some());
            }
            raw2.push(t);
        }
        let raw = raw2;

        // A flat curve fits a line piecewise: the search above then returns
        // several stretches along it, each at nearly the angle of the one
        // before, and one parabola fits the lot. A real line next to a curve
        // has no such neighbour, or one much shorter than itself.
        let cos_limit = FLAT_CURVE_ANGLE.to_radians().cos();
        let dirs: Vec<Option<LineFit>> = raw.iter().map(|t| r.tls(t.0, t.1)).collect();
        let length = |t: &(usize, usize, f64)| r.s[t.1] - r.s[t.0];
        let chained = |k: usize| {
            let (from, to) = trusted(&raw[k], &raw[k + 1]);
            !same_line[k]
                && matches!((dirs[k], dirs[k + 1]), (Some(l1), Some(l2)) if l1.d.dot(l2.d) > cos_limit)
                && self.one_flat_arc(from, to, limit)
        };
        let mut kept: Vec<(usize, usize, f64)> = Vec::with_capacity(raw.len());
        let mut k = 0;
        while k < raw.len() {
            let mut end = k;
            while end + 1 < raw.len() && chained(end) {
                end += 1;
            }
            for m in k..=end {
                let rival = |o: usize| length(&raw[o]) >= CHAIN_RIVAL * length(&raw[m]);
                if !(m > k && rival(m - 1) || m < end && rival(m + 1)) {
                    kept.push(raw[m]);
                }
            }
            k = end + 1;
        }

        // Settle each stretch's ends.
        let mut lines: Vec<Piece> = Vec::new();
        for (i, j, min_len) in kept {
            let at_a = ca && r.s[i] - r.s[a] <= self.trim + self.attach;
            let at_b = cb && r.s[b] - r.s[j] <= self.trim + self.attach;
            // The fitted line decides where the ends are, and the ends decide
            // which vertices the line is fitted to: go round a few times.
            let (mut fi, mut fj) = (i, j);
            for _ in 0..3 {
                let Some(lf) = r.tls(fi, fj) else { break };
                if !at_a {
                    fi = self.trim_end(i, j, &lf, true, a);
                }
                if !at_b {
                    fj = self.trim_end(i, j, &lf, false, b);
                }
                if fj <= fi {
                    break;
                }
            }
            if fj <= fi || r.s[fj] - r.s[fi] < 0.7 * min_len {
                continue;
            }
            let Some(lf) = r.tls(fi, fj) else { continue };
            let i0 = if at_a { a } else { fi };
            let i1 = if at_b { b } else { fj };
            lines.push(Piece { i0, i1, kind: Kind::Line(lf) });
        }

        // Lines that almost touch meet at one vertex instead of leaving a
        // sliver of curve between them.
        for k in 1..lines.len() {
            let (e, s) = (lines[k - 1].i1, lines[k].i0);
            if s > e && r.s[s] - r.s[e] < self.attach {
                let m = (e + s) / 2;
                lines[k - 1].i1 = m;
                lines[k].i0 = m;
            }
        }
        lines
    }

    // -----------------------------------------------------------------------
    // Curves.

    /// Fit the open point sequence `q` (first and last are knots). `t1`/`t2`
    /// are the travel directions at the ends, where they are fixed.
    fn fit_open(&self, q: &[Point], t1: Option<Vec2>, t2: Option<Vec2>, out: &mut Vec<Seg>) {
        if q.len() < 2 {
            return;
        }
        let exts = if self.opts.extrema { self.find_extrema(q, None) } else { Vec::new() };
        let (mut pos, mut after, mut tan) = (q[0], 1usize, t1);
        let mut pts = Vec::new();
        for e in &exts {
            pts.clear();
            pts.push(pos);
            if e.before >= after {
                pts.extend_from_slice(&q[after..=e.before]);
            }
            pts.push(e.pos);
            self.fit_points(&pts, tan, Some(e.dir), out);
            (pos, after, tan) = (e.pos, e.after, Some(e.dir));
        }
        pts.clear();
        pts.push(pos);
        if q.len() - 1 > after {
            pts.extend_from_slice(&q[after..q.len() - 1]);
        }
        pts.push(q[q.len() - 1]);
        self.fit_points(&pts, tan, t2, out);
    }

    /// Fit a contour with no corners and no lines, opened at vertex `seam`.
    fn fit_closed(&self, seam: usize) -> Option<(Point, Vec<Seg>)> {
        let n = self.ring.n;
        // Three laps, so the middle one can be worked on without wrap-around.
        let q: Vec<Point> = (0..3 * n + 1).map(|i| self.ring.p[seam + i % n]).collect();
        let exts = if self.opts.extrema { self.find_extrema(&q, Some(n)) } else { Vec::new() };
        let mut segs = Vec::new();
        let mut pts = Vec::new();
        if exts.is_empty() {
            // No knot at all: start at the seam, with the tangent measured there.
            let cum = cumulative(&q);
            let t = unit(point_at(&q, &cum, cum[n] + self.w) - point_at(&q, &cum, cum[n] - self.w));
            self.fit_points(&q[n..=2 * n], t, t, &mut segs);
            return Some((q[n], segs));
        }
        for (k, e) in exts.iter().enumerate() {
            // The next extremum, one lap on for the last.
            let (nb, npos, ndir) = match exts.get(k + 1) {
                Some(x) => (x.before, x.pos, x.dir),
                None => (exts[0].before + n, exts[0].pos, exts[0].dir),
            };
            pts.clear();
            pts.push(e.pos);
            if nb >= e.after {
                pts.extend_from_slice(&q[e.after..=nb]);
            }
            pts.push(npos);
            self.fit_points(&pts, Some(e.dir), Some(ndir), &mut segs);
        }
        Some((exts[0].pos, segs))
    }

    /// Smooth extrema of the point sequence `q`, in order. With `period` the
    /// sequence is a closed loop laid out three times and only the extrema of
    /// the middle lap are returned.
    fn find_extrema(&self, q: &[Point], period: Option<usize>) -> Vec<Extremum> {
        let m = q.len();
        if m < 6 {
            return Vec::new();
        }
        let cum = cumulative(q);
        let total = cum[m - 1];
        let lap = if period.is_some() { total / 3.0 } else { total };
        let wt = self.w.min(lap / 8.0);
        if !(wt > 0.0) {
            return Vec::new();
        }

        // Tangent direction at each vertex, in quarter turns, unwrapped so it
        // is continuous along the sequence.
        let mut dirs: Vec<f64> = Vec::with_capacity(m);
        let (mut prev_raw, mut acc) = (0.0, 0.0);
        for i in 0..m {
            let chord = point_at(q, &cum, cum[i] + wt) - point_at(q, &cum, cum[i] - wt);
            let raw = if chord.hypot2() > 1e-18 { chord.atan2() } else { prev_raw };
            if i == 0 {
                acc = raw;
            } else {
                let mut d = raw - prev_raw;
                while d > std::f64::consts::PI {
                    d -= std::f64::consts::TAU;
                }
                while d < -std::f64::consts::PI {
                    d += std::f64::consts::TAU;
                }
                acc += d;
            }
            prev_raw = raw;
            dirs.push(acc / std::f64::consts::FRAC_PI_2);
        }

        // A crossing of quarter turn `k`: the direction goes from clearly on
        // one side of it to clearly on the other. `ia` is the last vertex on
        // the first side, `ib` the first on the second.
        let margin = (self.opts.extrema_margin.max(0.1) / 90.0).min(0.45);
        let depth = EXTREMUM_DEPTH * self.opts.tolerance;
        let lowest = dirs.iter().copied().fold(f64::MAX, f64::min).floor() as i64;
        let highest = dirs.iter().copied().fold(f64::MIN, f64::max).ceil() as i64;
        let mut found: Vec<Extremum> = Vec::new();
        for k in lowest..=highest {
            let kf = k as f64;
            let (mut state, mut last) = (0i8, 0usize);
            for i in 0..m {
                let side = if dirs[i] < kf - margin {
                    -1
                } else if dirs[i] > kf + margin {
                    1
                } else {
                    0
                };
                if side == 0 {
                    continue;
                }
                if state != 0 && side != state && sticks_out(q, &dirs, last, i, k, depth) {
                    let e = locate_extremum(q, &dirs, last, i, k);
                    let s = cum[e.before] + q[e.before].distance(e.pos);
                    found.push(Extremum { s, ..e });
                }
                state = side;
                last = i;
            }
        }
        found.sort_by(|a, b| a.s.total_cmp(&b.s));

        // Keep them apart from the ends and from each other.
        let mut kept: Vec<Extremum> = Vec::new();
        for e in found {
            match period {
                Some(n) if e.before < n || e.before >= 2 * n => continue,
                None if e.s < self.min_sep || total - e.s < self.min_sep => continue,
                _ => {}
            }
            if kept.last().is_some_and(|l| e.s - l.s < self.min_sep || e.after <= l.after) {
                continue;
            }
            kept.push(e);
        }
        if period.is_some() && kept.len() > 1 {
            let (first, last) = (kept[0].s, kept[kept.len() - 1].s);
            if first + lap - last < self.min_sep {
                kept.pop();
            }
        }
        kept
    }

    /// Fit a run of cubics through `raw`, whose ends are knots.
    fn fit_points(&self, raw: &[Point], t1: Option<Vec2>, t2: Option<Vec2>, out: &mut Vec<Seg>) {
        // Coincident points carry no information and upset the parameterisation.
        let mut pts: Vec<Point> = Vec::with_capacity(raw.len());
        for &p in raw {
            if pts.last().is_none_or(|q| q.distance(p) > 1e-6) {
                pts.push(p);
            }
        }
        let Some(&end) = raw.last() else { return };
        if pts.len() > 1 && pts[pts.len() - 1] != end {
            // The last distinct point was within a hair of the end knot.
            let k = pts.len() - 1;
            pts[k] = end;
            if pts[k - 1].distance(end) <= 1e-6 {
                pts.remove(k - 1);
            }
        }
        if pts.len() < 2 {
            return;
        }
        self.fit_rec(&mut pts, t1, t2, None, out);
    }

    fn fit_rec(
        &self,
        pts: &mut [Point],
        t1: Option<Vec2>,
        t2: Option<Vec2>,
        first: Option<Trial>,
        out: &mut Vec<Seg>,
    ) {
        let n = pts.len();
        let (p0, p3) = (pts[0], pts[n - 1]);
        if n == 2 {
            if t1.is_none() && t2.is_none() {
                out.push(Seg::Line(p3));
            } else {
                let third = p0.distance(p3) / 3.0;
                let chord = unit(p3 - p0).unwrap_or(Vec2::new(1.0, 0.0));
                let c1 = p0 + t1.unwrap_or(chord) * third;
                let c2 = p3 - t2.unwrap_or(chord) * third;
                out.push(Seg::Cubic(c1, c2, p3));
            }
            return;
        }

        let tol = self.opts.tolerance;
        let (cubic, err, worst) = first.unwrap_or_else(|| self.fit_one(pts, t1, t2));
        if err <= tol {
            out.push(Seg::Cubic(cubic.p[1], cubic.p[2], cubic.p[3]));
            return;
        }

        // Split, and fit the halves. Both share the tangent measured at the
        // split, so the join is smooth. Two places are tried: the worst point
        // (which finds a change of character, such as a flat run meeting a
        // tight one) and the middle (which keeps an even curve's pieces
        // even); the one whose halves fit better wins.
        let cum = cumulative(pts);
        let len = cum[n - 1];
        let middle = cum.partition_point(|&s| s < 0.5 * len);
        struct Split {
            score: f64,
            k: usize,
            knot: Point,
            tangent: Vec2,
            halves: [Option<Trial>; 2],
        }
        let mut choice: Option<Split> = None;
        for k in [worst.clamp(1, n - 2), middle.clamp(1, n - 2)] {
            if choice.as_ref().is_some_and(|c| c.k == k) {
                continue;
            }
            let reach = self.w.min(cum[k]).min(len - cum[k]);
            let tangent = unit(point_at(pts, &cum, cum[k] + reach) - point_at(pts, &cum, cum[k] - reach))
                .or_else(|| unit(pts[k + 1] - pts[k - 1]))
                .or_else(|| unit(p3 - p0))
                .unwrap_or(Vec2::new(1.0, 0.0));
            // The new on-curve point is not the vertex itself, noise and
            // all, but where its neighbours say the edge is.
            let vertex = pts[k];
            let knot = smoothed(pts, &cum, k, reach, tangent, tol);
            pts[k] = knot;
            let left = (k >= 2).then(|| self.fit_one(&pts[..=k], t1, Some(tangent)));
            let right = (n - k >= 3).then(|| self.fit_one(&pts[k..], Some(tangent), t2));
            pts[k] = vertex;
            let score = left.map_or(0.0, |f| f.1).max(right.map_or(0.0, |f| f.1));
            if choice.as_ref().is_none_or(|c| score < c.score) {
                choice = Some(Split { score, k, knot, tangent, halves: [left, right] });
            }
        }
        let Split { k, knot, tangent, halves: [left, right], .. } = choice.expect("a split was tried");
        pts[k] = knot;
        self.fit_rec(&mut pts[..=k], t1, Some(tangent), left, out);
        self.fit_rec(&mut pts[k..], Some(tangent), t2, right, out);
    }

    /// The best single cubic through `pts` (at least three), its largest
    /// error, and the index of the point where that error is.
    fn fit_one(&self, pts: &[Point], t1: Option<Vec2>, t2: Option<Vec2>) -> Trial {
        let n = pts.len();
        let cum = cumulative(pts);
        let len = cum[n - 1];
        let mut u: Vec<f64> = cum.iter().map(|s| s / len).collect();
        let tol = self.opts.tolerance;
        let mut best: Option<Trial> = None;
        let mut stalled = 0;
        for round in 0..=REPARAM_ROUNDS {
            let cubic = solve_handles(pts, &u, t1, t2, len)
                .unwrap_or_else(|| self.guess_handles(pts, &cum, t1, t2));
            let (err, worst) = max_error(pts, &cubic, &u);
            // Carry on past "good enough": a few more rounds make a fit that
            // passes into a fit that is right. Stop when it is hopeless or
            // when reparameterising has stopped paying.
            match &best {
                Some(b) if err >= 0.97 * b.1 => stalled += 1,
                _ => stalled = 0,
            }
            if best.as_ref().is_none_or(|b| err < b.1) {
                best = Some((cubic, err, worst));
            }
            if err > HOPELESS * tol.max(0.01 * len) || stalled >= 2 || round == REPARAM_ROUNDS {
                break;
            }
            reparameterise(pts, &cubic, &mut u);
        }
        best.expect("at least one round ran")
    }

    /// Handles by rule of thumb, for when least squares has no sane answer:
    /// a third of the chord, along the end directions.
    fn guess_handles(&self, pts: &[Point], cum: &[f64], t1: Option<Vec2>, t2: Option<Vec2>) -> Cubic {
        let n = pts.len();
        let (p0, p3) = (pts[0], pts[n - 1]);
        let len = cum[n - 1];
        let reach = self.w.min(len / 3.0);
        let chord = unit(p3 - p0);
        let fallback = chord.unwrap_or(Vec2::new(1.0, 0.0));
        let d1 = t1.or_else(|| unit(point_at(pts, cum, reach) - p0)).unwrap_or(fallback);
        let d2 = t2.or_else(|| unit(p3 - point_at(pts, cum, len - reach))).unwrap_or(fallback);
        // A stretch that comes back near its start has no useful chord.
        let third = (p0.distance(p3).max(0.25 * len)) / 3.0;
        Cubic { p: [p0, p0 + d1 * third, p3 - d2 * third, p3] }
    }
}

/// Where the edge is at `pts[k]`, judged from the points within `reach` of
/// arc either side: their offsets across `tangent` are fitted with a parabola
/// centred on the vertex, and the vertex is moved onto it (by `limit` at most).
fn smoothed(pts: &[Point], cum: &[f64], k: usize, reach: f64, tangent: Vec2, limit: f64) -> Point {
    let normal = Vec2::new(-tangent.y, tangent.x);
    let lo = cum.partition_point(|&s| s < cum[k] - reach);
    let hi = cum.partition_point(|&s| s <= cum[k] + reach);
    if hi - lo < 5 {
        return pts[k];
    }
    let (mut m, mut sx2, mut sx4, mut se, mut sex2) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for q in &pts[lo..hi] {
        let v = *q - pts[k];
        let (x2, e) = (tangent.dot(v).powi(2), normal.dot(v));
        m += 1.0;
        sx2 += x2;
        sx4 += x2 * x2;
        se += e;
        sex2 += e * x2;
    }
    let det = m * sx4 - sx2 * sx2;
    if det.abs() < 1e-9 {
        return pts[k];
    }
    let offset = (se * sx4 - sex2 * sx2) / det;
    pts[k] + normal * offset.clamp(-limit, limit)
}

/// An on-curve point to add where the outline is smoothly extreme in x or y.
#[derive(Clone, Copy, Debug)]
struct Extremum {
    /// Last vertex before the point and first vertex after it.
    before: usize,
    after: usize,
    pos: Point,
    /// Travel direction there: exactly horizontal or vertical.
    dir: Vec2,
    /// Arc length along the sequence.
    s: f64,
}

/// Is the extremum between vertices `ia` and `ib` (where the tangent
/// direction crosses quarter turn `k`) a feature of the outline, or a bump?
/// Follow the outline away from it on both sides for as long as it keeps
/// heading the same way; it must fall away by `depth` on both.
fn sticks_out(q: &[Point], dirs: &[f64], ia: usize, ib: usize, k: i64, depth: f64) -> bool {
    let kf = k as f64;
    let value = |p: Point| if k.rem_euclid(2) == 0 { p.y } else { p.x };
    // "The same way": on the same side of the crossing, and less than a
    // quarter turn from it (beyond that the outline starts coming back).
    let same_way = |i: usize, from: usize| {
        (dirs[i] - kf) * (dirs[from] - kf) > 0.0 && (dirs[i] - kf).abs() < 1.0
    };
    let mut lo = ia;
    while lo > 0 && same_way(lo - 1, ia) {
        lo -= 1;
    }
    let mut hi = ib;
    while hi + 1 < q.len() && same_way(hi + 1, ib) {
        hi += 1;
    }
    let top = 0.5 * (value(q[ia]) + value(q[ib]));
    (top - value(q[lo])).abs() >= depth && (top - value(q[hi])).abs() >= depth
}

/// Place the extremum that lies between vertices `ia` and `ib` of `q`, where
/// the tangent direction `dirs` (in quarter turns) crosses `k`.
fn locate_extremum(q: &[Point], dirs: &[f64], ia: usize, ib: usize, k: i64) -> Extremum {
    let m = q.len();
    let kf = k as f64;
    let dir = match k.rem_euclid(4) {
        0 => Vec2::new(1.0, 0.0),
        1 => Vec2::new(0.0, 1.0),
        2 => Vec2::new(-1.0, 0.0),
        _ => Vec2::new(0.0, -1.0),
    };
    // With a horizontal tangent the outline is a function y(x) nearby;
    // with a vertical one, x(y).
    let horizontal = k.rem_euclid(2) == 0;
    let split = |p: Point| if horizontal { (p.x, p.y) } else { (p.y, p.x) };
    let join = |t: f64, v: f64| if horizontal { Point::new(t, v) } else { Point::new(v, t) };

    // Fallback: the vertex whose tangent is closest to the crossing.
    let at_vertex = || {
        let j = (ia..=ib)
            .min_by(|&a, &b| (dirs[a] - kf).abs().total_cmp(&(dirs[b] - kf).abs()))
            .unwrap_or(ia)
            .clamp(1, m - 2);
        Extremum { before: j - 1, after: j + 1, pos: q[j], dir, s: 0.0 }
    };

    // Fit a polynomial v(t) to the vertices whose tangent is near the
    // crossing; the extremum is where its slope is zero. A parabola when
    // there are few vertices; a cubic when there are enough to afford it,
    // because where the curvature changes along the outline (the shoulder of
    // an oval) a parabola puts the extremum off to one side.
    let near = EXTREMUM_FIT_ANGLE / 90.0;
    let (mut lo, mut hi) = (ia, ib);
    while lo > 0 && (dirs[lo - 1] - kf).abs() <= near {
        lo -= 1;
    }
    while hi + 1 < m && (dirs[hi + 1] - kf).abs() <= near {
        hi += 1;
    }
    let count = hi + 1 - lo;
    if count < 5 {
        return at_vertex();
    }
    let (mut t_min, mut t_max, mut v0) = (f64::MAX, f64::MIN, 0.0);
    for p in &q[lo..=hi] {
        let (t, v) = split(*p);
        t_min = t_min.min(t);
        t_max = t_max.max(t);
        v0 += v / count as f64;
    }
    // Positions scaled to -1..1, so the powers stay comparable.
    let (t0, half) = (0.5 * (t_min + t_max), 0.5 * (t_max - t_min));
    if half < 1e-6 {
        return at_vertex();
    }
    let terms = if count >= 12 { 4 } else { 3 };
    let mut a = [[0.0; 4]; 4];
    let mut b = [0.0; 4];
    for p in &q[lo..=hi] {
        let (t, v) = split(*p);
        let (x, v) = ((t - t0) / half, v - v0);
        let pow = [1.0, x, x * x, x * x * x];
        for r in 0..terms {
            for c in 0..terms {
                a[r][c] += pow[r] * pow[c];
            }
            b[r] += pow[r] * v;
        }
    }
    let Some(c) = solve(a, b, terms) else { return at_vertex() };
    if c[2].abs() < 1e-12 {
        return at_vertex();
    }
    // Slope c1 + 2 c2 x + 3 c3 x^2 = 0. Of a cubic's two roots, the one the
    // parabola would have given, corrected.
    let mut x = -c[1] / (2.0 * c[2]);
    if terms == 4 && c[3].abs() > 1e-12 {
        let disc = 4.0 * c[2] * c[2] - 12.0 * c[3] * c[1];
        if disc < 0.0 {
            return at_vertex();
        }
        let roots = [(-2.0 * c[2] + disc.sqrt()) / (6.0 * c[3]), (-2.0 * c[2] - disc.sqrt()) / (6.0 * c[3])];
        x = if (roots[0] - x).abs() <= (roots[1] - x).abs() { roots[0] } else { roots[1] };
    }
    let t_star = t0 + x * half;
    // The extremum has to fall between two vertices of the crossing itself.
    let Some(j) = (ia..ib).find(|&j| (split(q[j]).0 - t_star) * (split(q[j + 1]).0 - t_star) <= 0.0)
    else {
        return at_vertex();
    };
    let v_star = v0 + c[0] + c[1] * x + c[2] * x * x + c[3] * x * x * x;
    Extremum { before: j, after: j + 1, pos: join(t_star, v_star), dir, s: 0.0 }
}

// ---------------------------------------------------------------------------
// One cubic through a point sequence.

#[derive(Clone, Copy, Debug)]
struct Cubic {
    p: [Point; 4],
}

/// A fitted cubic, its largest error, and the index of the point where that
/// error is.
type Trial = (Cubic, f64, usize);

impl Cubic {
    fn eval(&self, t: f64) -> Point {
        let m = 1.0 - t;
        let [p0, p1, p2, p3] = self.p;
        (p0.to_vec2() * (m * m * m)
            + p1.to_vec2() * (3.0 * m * m * t)
            + p2.to_vec2() * (3.0 * m * t * t)
            + p3.to_vec2() * (t * t * t))
            .to_point()
    }

    fn deriv(&self, t: f64) -> Vec2 {
        let m = 1.0 - t;
        let [p0, p1, p2, p3] = self.p;
        ((p1 - p0) * (m * m) + (p2 - p1) * (2.0 * m * t) + (p3 - p2) * (t * t)) * 3.0
    }

    fn deriv2(&self, t: f64) -> Vec2 {
        let [p0, p1, p2, p3] = self.p;
        (((p2 - p1) - (p1 - p0)) * (1.0 - t) + ((p3 - p2) - (p2 - p1)) * t) * 6.0
    }
}

/// Least-squares handles for a cubic from `pts[0]` to the last point, with
/// `u` the parameter of every point. Where an end direction is given only the
/// handle's length is free; otherwise the whole handle is. `None` when the
/// answer is unusable (singular system, a handle pointing backwards).
fn solve_handles(
    pts: &[Point],
    u: &[f64],
    t1: Option<Vec2>,
    t2: Option<Vec2>,
    len: f64,
) -> Option<Cubic> {
    let n = pts.len();
    let (p0, p3) = (pts[0], pts[n - 1]);
    // Unknowns: first the start handle (1 length or 2 coordinates), then the
    // end handle. Each column is the 2D effect of one unknown on the curve,
    // as a vector times a Bernstein weight (b1 for the start, b2 for the end).
    let ex = Vec2::new(1.0, 0.0);
    let ey = Vec2::new(0.0, 1.0);
    let mut cols: [(Vec2, bool); 4] = [(ex, true); 4];
    let mut k = 0;
    match t1 {
        Some(t) => {
            cols[k] = (t, true);
            k += 1;
        }
        None => {
            cols[k] = (ex, true);
            cols[k + 1] = (ey, true);
            k += 2;
        }
    }
    let start_cols = k;
    match t2 {
        Some(t) => {
            cols[k] = (-t, false);
            k += 1;
        }
        None => {
            cols[k] = (ex, false);
            cols[k + 1] = (ey, false);
            k += 2;
        }
    }
    if n < 2 + k.div_ceil(2) {
        return None; // fewer equations than unknowns
    }
    let mut a = [[0.0; 4]; 4];
    let mut b = [0.0; 4];
    for i in 1..n - 1 {
        let t = u[i];
        let m = 1.0 - t;
        let (b0, b1, b2, b3) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
        let fixed = p0.to_vec2() * (b0 + b1) + p3.to_vec2() * (b2 + b3);
        let resid = pts[i].to_vec2() - fixed;
        let mut v = [Vec2::ZERO; 4];
        for c in 0..k {
            v[c] = cols[c].0 * if cols[c].1 { b1 } else { b2 };
        }
        for r in 0..k {
            for c in 0..k {
                a[r][c] += v[r].dot(v[c]);
            }
            b[r] += v[r].dot(resid);
        }
    }
    let z = solve(a, b, k)?;
    let h1 = match t1 {
        Some(t) => {
            if z[0] <= 0.0 {
                return None;
            }
            t * z[0].clamp(MIN_HANDLE * len, MAX_HANDLE * len)
        }
        None => clamp_free_handle(Vec2::new(z[0], z[1]), p3 - p0, len)?,
    };
    let h2 = match t2 {
        Some(t) => {
            if z[start_cols] <= 0.0 {
                return None;
            }
            -t * z[start_cols].clamp(MIN_HANDLE * len, MAX_HANDLE * len)
        }
        None => clamp_free_handle(Vec2::new(z[start_cols], z[start_cols + 1]), p0 - p3, len)?,
    };
    Some(Cubic { p: [p0, p0 + h1, p3 + h2, p3] })
}

/// A free handle must have a sane length and must not point away from the
/// other end of the segment along the chord (unless the chord is negligible).
fn clamp_free_handle(h: Vec2, toward: Vec2, len: f64) -> Option<Vec2> {
    let l = h.hypot();
    if !(l > 1e-9) {
        return None;
    }
    if toward.hypot() > 0.2 * len && h.dot(toward) < -0.5 * l * toward.hypot() {
        return None;
    }
    Some(h * (l.clamp(MIN_HANDLE * len, MAX_HANDLE * len) / l))
}

/// Largest distance from a point to the curve at its parameter, and the
/// index of that point.
fn max_error(pts: &[Point], cubic: &Cubic, u: &[f64]) -> (f64, usize) {
    let (mut worst, mut at) = (0.0, pts.len() / 2);
    for i in 1..pts.len() - 1 {
        let d = cubic.eval(u[i]).distance_squared(pts[i]);
        if d > worst {
            worst = d;
            at = i;
        }
    }
    (worst.sqrt(), at)
}

/// One Newton step per point towards the parameter of the nearest point on
/// the curve.
fn reparameterise(pts: &[Point], cubic: &Cubic, u: &mut [f64]) {
    for i in 1..pts.len() - 1 {
        let t = u[i];
        let d = cubic.eval(t) - pts[i];
        let (d1, d2) = (cubic.deriv(t), cubic.deriv2(t));
        let denom = d1.dot(d1) + d.dot(d2);
        if denom.abs() > 1e-12 {
            u[i] = (t - d.dot(d1) / denom).clamp(0.0, 1.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Output.

/// Build the path. `None` when the segments do not make a usable outline.
fn assemble(start: Point, segs: &[Seg]) -> Option<BezPath> {
    let mut els = vec![PathEl::MoveTo(start)];
    let mut cur = start;
    let mut cubics = 0;
    for seg in segs {
        match *seg {
            Seg::Line(p) => {
                if p.distance(cur) < 1e-6 {
                    continue;
                }
                els.push(PathEl::LineTo(p));
                cur = p;
            }
            Seg::Cubic(c1, c2, p) => {
                if p.distance(cur) < 1e-6 && c1.distance(cur) < 1e-6 && c2.distance(cur) < 1e-6 {
                    continue;
                }
                els.push(PathEl::CurveTo(c1, c2, p));
                cur = p;
                cubics += 1;
            }
        }
    }
    if cur.distance(start) > 1e-6 {
        return None; // the pieces did not close up; should not happen
    }
    // A final line back to the start is what ClosePath draws. A final curve
    // is made to end exactly where the outline began.
    let sides = els.len() - 1;
    match els.last_mut() {
        Some(PathEl::LineTo(_)) => {
            els.pop();
        }
        Some(PathEl::CurveTo(_, _, p)) => *p = start,
        _ => return None,
    }
    if sides < 3 && cubics == 0 {
        return None;
    }
    els.push(PathEl::ClosePath);
    let path = BezPath::from_vec(els);
    path.is_finite().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{ParamCurve, ParamCurveExtrema, ParamCurveNearest, PathSeg, Shape};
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
            (20.0, 20.0),
            &[
                L(140.0, 20.0),
                L(140.0, 32.0),
                L(100.0 + r, 32.0),
                A(100.0 + r, 32.0 + r, r, -FRAC_PI_2, -PI),
                L(100.0, 300.0 - r),
                A(100.0 + r, 300.0 - r, r, PI, FRAC_PI_2),
                L(140.0, 300.0),
                L(140.0, 312.0),
                L(20.0, 312.0),
                L(20.0, 300.0),
                L(60.0 - r, 300.0),
                A(60.0 - r, 300.0 - r, r, FRAC_PI_2, 0.0),
                L(60.0, 32.0 + r),
                A(60.0 - r, 32.0 + r, r, 0.0, -FRAC_PI_2),
                L(20.0, 32.0),
                L(20.0, 20.0),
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
        let path = fit(poly, &FitOptions::default());
        assert_valid(&path);
        let (lines, cubics, dev) = report(name, poly, &path);
        // Same winding, nearly the same area.
        let (a, b) = (polygon_area(poly), path.area());
        assert!(a * b > 0.0, "{name}: winding flipped ({a} vs {b})");
        assert!((a - b).abs() < 0.01 * a.abs() + 2.0, "{name}: area {b} against {a}");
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
        let opts = FitOptions { extrema: false, ..FitOptions::default() };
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
            assert_eq!((lines, cubics), (4, 4));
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
            let (fwd, rev) = (fit(&poly, &FitOptions::default()), fit(&back, &FitOptions::default()));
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
        assert!(lines + cubics <= 6, "{lines} lines and {cubics} cubics on a two-arc lens");
        assert_eq!(corners(&path).len(), 2);
    }

    #[test]
    fn degenerate_inputs() {
        let opts = FitOptions::default();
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
        let (a, b) = (fit(&poly, &FitOptions::default()), fit(&poly, &FitOptions::default()));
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
            std::hint::black_box(fit(std::hint::black_box(&poly), &FitOptions::default()));
        }
        let each = t.elapsed().as_secs_f64() * 1e3 / rounds as f64;
        eprintln!("{} vertices: {each:.2} ms per fit", poly.len());
        let path = fit(&poly, &FitOptions::default());
        assert_valid(&path);
        report("serifed I x2.6, 7deg", &poly, &path);
        assert_eq!(counts(&path), (12, 4));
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
                for seed in 0..12u64 {
                    for degrees in [0.0, 2.0, 7.0, 18.0, 33.0, 45.0, 90.0, 137.0] {
                        let mut poly = sample(&rotate(fine, degrees, (120.0, 150.0)), 0.1, seed * 13 + 1);
                        if soft > 0 {
                            poly = soften(&poly, soft);
                        }
                        if seed % 2 == 1 {
                            poly.reverse();
                        }
                        let path = fit(&poly, &FitOptions::default());
                        let at = format!("{name}, seed {seed}, {degrees} degrees, softened {soft}");
                        assert_valid(&path);
                        assert_smooth_joins(&path);
                        assert!(polygon_area(&poly) * path.area() > 0.0, "{at}: winding");
                        let (lines, cubics) = counts(&path);
                        assert_eq!(lines, *want_lines, "{at}: lines");
                        assert_eq!(corners(&path).len(), *want_corners, "{at}: corners");
                        assert!(cubics <= *max_cubics, "{at}: {cubics} cubics");
                        most = most.max(cubics);
                        // Softened corners are put back sharp, so measure away from them.
                        let dev = max_deviation_away_from(&poly, &path, &corners(&path), 4.0);
                        assert!(dev <= 0.36, "{at}: deviation {dev}");
                        worst = worst.max(dev);
                    }
                }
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
                let path = fit(&poly, &FitOptions::default());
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
            assert!((1..=4).contains(&cubics), "{cubics} cubics");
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
}
