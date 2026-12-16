//! Extrema of the polyline: where the outline is smoothly extreme in x or y.

use super::geom::*;
use super::Fitter;
use kurbo::{Point, Vec2};

/// Vertices whose tangent is within this many degrees of horizontal/vertical
/// are used to locate an extremum.
pub(super) const EXTREMUM_FIT_ANGLE: f64 = 15.0;
/// An extremum must stand this many tolerances clear of the outline either
/// side of it; less is a bump, not a feature.
pub(super) const EXTREMUM_DEPTH: f64 = 2.0;

impl Fitter<'_> {
    /// Smooth extrema of the point sequence `q`, in order. With `period` the
    /// sequence is a closed loop laid out three times and only the extrema of
    /// the middle lap are returned.
    pub(super) fn find_extrema(&self, q: &[Point], period: Option<usize>) -> Vec<Extremum> {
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
}

/// An on-curve point to add where the outline is smoothly extreme in x or y.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extremum {
    /// Last vertex before the point and first vertex after it.
    pub(super) before: usize,
    pub(super) after: usize,
    pub(super) pos: Point,
    /// Travel direction there: exactly horizontal or vertical.
    pub(super) dir: Vec2,
    /// Arc length along the sequence.
    pub(super) s: f64,
}

/// Is the extremum between vertices `ia` and `ib` (where the tangent
/// direction crosses quarter turn `k`) a feature of the outline, or a bump?
/// Follow the outline away from it on both sides for as long as it keeps
/// heading the same way; it must fall away by `depth` on both.
pub(super) fn sticks_out(q: &[Point], dirs: &[f64], ia: usize, ib: usize, k: i64, depth: f64) -> bool {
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
pub(super) fn locate_extremum(q: &[Point], dirs: &[f64], ia: usize, ib: usize, k: i64) -> Extremum {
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
