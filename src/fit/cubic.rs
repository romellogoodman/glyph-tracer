//! One cubic through a point sequence, by least squares.

use super::geom::*;
use kurbo::{Point, Vec2};

/// Newton reparameterisation rounds per fit.
pub(super) const REPARAM_ROUNDS: usize = 16;
/// Do not bother reparameterising a fit whose error is this many times the
/// tolerance (or, for a long stretch, this many hundredths of its length).
pub(super) const HOPELESS: f64 = 8.0;
/// Handle length limits, as fractions of the fitted stretch's arc length.
pub(super) const MIN_HANDLE: f64 = 0.05;
pub(super) const MAX_HANDLE: f64 = 1.0;

/// Where the edge is at `pts[k]`, judged from the points within `reach` of
/// arc either side: their offsets across `tangent` are fitted with a parabola
/// centred on the vertex, and the vertex is moved onto it (by `limit` at most).
pub(super) fn smoothed(pts: &[Point], cum: &[f64], k: usize, reach: f64, tangent: Vec2, limit: f64) -> Point {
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

#[derive(Clone, Copy, Debug)]
pub(super) struct Cubic {
    pub(super) p: [Point; 4],
}

/// A fitted cubic, its largest error, and the index of the point where that
/// error is.
pub(super) type Trial = (Cubic, f64, usize);

impl Cubic {
    pub(super) fn eval(&self, t: f64) -> Point {
        let m = 1.0 - t;
        let [p0, p1, p2, p3] = self.p;
        (p0.to_vec2() * (m * m * m)
            + p1.to_vec2() * (3.0 * m * m * t)
            + p2.to_vec2() * (3.0 * m * t * t)
            + p3.to_vec2() * (t * t * t))
            .to_point()
    }

    pub(super) fn deriv(&self, t: f64) -> Vec2 {
        let m = 1.0 - t;
        let [p0, p1, p2, p3] = self.p;
        ((p1 - p0) * (m * m) + (p2 - p1) * (2.0 * m * t) + (p3 - p2) * (t * t)) * 3.0
    }

    pub(super) fn deriv2(&self, t: f64) -> Vec2 {
        let [p0, p1, p2, p3] = self.p;
        (((p2 - p1) - (p1 - p0)) * (1.0 - t) + ((p3 - p2) - (p2 - p1)) * t) * 6.0
    }
}

/// Least-squares handles for a cubic from `pts[0]` to the last point, with
/// `u` the parameter of every point. Where an end direction is given only the
/// handle's length is free; otherwise the whole handle is. `None` when the
/// answer is unusable (singular system, a handle pointing backwards).
pub(super) fn solve_handles(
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
    let (a, b) = match k {
        2 => normal_equations::<2>(pts, u, &cols),
        3 => normal_equations::<3>(pts, u, &cols),
        _ => normal_equations::<4>(pts, u, &cols),
    };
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

/// The normal equations of `solve_handles` for `K` unknowns. (`K` is a
/// constant so that the sums over the unknowns compile to straight code.)
fn normal_equations<const K: usize>(pts: &[Point], u: &[f64], cols: &[(Vec2, bool); 4]) -> ([[f64; 4]; 4], [f64; 4]) {
    let n = pts.len();
    let (p0, p3) = (pts[0], pts[n - 1]);
    let mut a = [[0.0; 4]; 4];
    let mut b = [0.0; 4];
    for i in 1..n - 1 {
        let t = u[i];
        let m = 1.0 - t;
        let (b0, b1, b2, b3) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
        let fixed = p0.to_vec2() * (b0 + b1) + p3.to_vec2() * (b2 + b3);
        let resid = pts[i].to_vec2() - fixed;
        let mut v = [Vec2::ZERO; K];
        for c in 0..K {
            v[c] = cols[c].0 * if cols[c].1 { b1 } else { b2 };
        }
        // The matrix is symmetric, and `v[r] . v[c]` is `v[c] . v[r]` to the
        // last bit: the upper half is summed and the lower half copied.
        for r in 0..K {
            for c in r..K {
                a[r][c] += v[r].dot(v[c]);
            }
            b[r] += v[r].dot(resid);
        }
    }
    for r in 0..K {
        for c in 0..r {
            a[r][c] = a[c][r];
        }
    }
    (a, b)
}

/// A free handle must have a sane length and must not point away from the
/// other end of the segment along the chord (unless the chord is negligible).
pub(super) fn clamp_free_handle(h: Vec2, toward: Vec2, len: f64) -> Option<Vec2> {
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
/// index of that point. The curve at every point's parameter is left in `on`
/// for `reparameterise`, which starts from the same thing.
pub(super) fn max_error(pts: &[Point], cubic: &Cubic, u: &[f64], on: &mut [Point]) -> (f64, usize) {
    let (mut worst, mut at) = (0.0, pts.len() / 2);
    for i in 1..pts.len() - 1 {
        on[i] = cubic.eval(u[i]);
        let d = on[i].distance_squared(pts[i]);
        if d > worst {
            worst = d;
            at = i;
        }
    }
    (worst.sqrt(), at)
}

/// One Newton step per point towards the parameter of the nearest point on
/// the curve. `on` is the curve at every `u`, as `max_error` left it.
pub(super) fn reparameterise(pts: &[Point], cubic: &Cubic, u: &mut [f64], on: &[Point]) {
    for i in 1..pts.len() - 1 {
        let t = u[i];
        let d = on[i] - pts[i];
        let (d1, d2) = (cubic.deriv(t), cubic.deriv2(t));
        let denom = d1.dot(d1) + d.dot(d2);
        if denom.abs() > 1e-12 {
            u[i] = (t - d.dot(d1) / denom).clamp(0.0, 1.0);
        }
    }
}
/// The best single cubic through `pts` (at least three), its largest
/// error, and the index of the point where that error is.
pub(super) fn fit_one(tol: f64, w: f64, pts: &[Point], t1: Option<Vec2>, t2: Option<Vec2>) -> Trial {
    let n = pts.len();
    let cum = cumulative(pts);
    let len = cum[n - 1];
    let mut u: Vec<f64> = cum.iter().map(|s| s / len).collect();
    let mut on = vec![Point::ZERO; n];
    let mut best: Option<Trial> = None;
    let mut stalled = 0;
    for round in 0..=REPARAM_ROUNDS {
        let cubic = solve_handles(pts, &u, t1, t2, len)
            .unwrap_or_else(|| guess_handles(w, pts, &cum, t1, t2));
        let (err, worst) = max_error(pts, &cubic, &u, &mut on);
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
        reparameterise(pts, &cubic, &mut u, &on);
    }
    best.expect("at least one round ran")
}

/// Handles by rule of thumb, for when least squares has no sane answer:
/// a third of the chord, along the end directions.
fn guess_handles(w: f64, pts: &[Point], cum: &[f64], t1: Option<Vec2>, t2: Option<Vec2>) -> Cubic {
    let n = pts.len();
    let (p0, p3) = (pts[0], pts[n - 1]);
    let len = cum[n - 1];
    let reach = w.min(len / 3.0);
    let chord = unit(p3 - p0);
    let fallback = chord.unwrap_or(Vec2::new(1.0, 0.0));
    let d1 = t1.or_else(|| unit(point_at(pts, cum, reach) - p0)).unwrap_or(fallback);
    let d2 = t2.or_else(|| unit(p3 - point_at(pts, cum, len - reach))).unwrap_or(fallback);
    // A stretch that comes back near its start has no useful chord.
    let third = (p0.distance(p3).max(0.25 * len)) / 3.0;
    Cubic { p: [p0, p0 + d1 * third, p3 - d2 * third, p3] }
}

impl Cubic {
    /// The two halves of the curve cut at `t`.
    pub(super) fn split(&self, t: f64) -> (Cubic, Cubic) {
        let [p0, p1, p2, p3] = self.p;
        let (a, b, c) = (p0.lerp(p1, t), p1.lerp(p2, t), p2.lerp(p3, t));
        let (d, e) = (a.lerp(b, t), b.lerp(c, t));
        let m = d.lerp(e, t);
        (Cubic { p: [p0, a, d, m] }, Cubic { p: [m, e, c, p3] })
    }

    /// The parameter of the point nearest to `p`, searched from `guess` by
    /// Newton steps, and the distance there. The ends are always candidates.
    pub(super) fn nearest(&self, p: Point, guess: f64) -> (f64, f64) {
        let mut t = guess.clamp(0.0, 1.0);
        for _ in 0..5 {
            let d = self.eval(t) - p;
            let (d1, d2) = (self.deriv(t), self.deriv2(t));
            let denom = d1.dot(d1) + d.dot(d2);
            if !(denom.abs() > 1e-12) {
                break;
            }
            let step = d.dot(d1) / denom;
            t = (t - step).clamp(0.0, 1.0);
            if step.abs() < 1e-5 {
                break;
            }
        }
        let mut best = (t, self.eval(t).distance_squared(p));
        for end in [0.0, 1.0] {
            let d = self.p[if end == 0.0 { 0 } else { 3 }].distance_squared(p);
            if d < best.1 {
                best = (end, d);
            }
        }
        (best.0, best.1.sqrt())
    }
}
