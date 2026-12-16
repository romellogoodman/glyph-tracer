//! From structure to outline: knots, the curves between them, the invariant
//! every piece must hold, and the passes that tidy the result.

use super::Fitter;
use super::cubic::{Cubic, Trial, fit_one, smoothed};
use super::geom::*;
use super::structure::{Kind, Piece};
use kurbo::{BezPath, PathEl, Point, Vec2};

/// A corner may be put back sharp when that moves it off the polyline by no
/// more than the tolerance plus this many pixels...
pub(super) const SHARPEN_MAX: f64 = 0.6;
/// ...and by no more than this fraction of the room there is around it (the
/// distance to the next knot either way, and to the edge across the stroke),
/// unless the tolerance itself allows more.
const SHARPEN_PART: f64 = 0.25;
/// A curve that leaves a line or a corner already heading almost straight up,
/// down or across has an extremum just inside it. A knot there would sit a
/// pixel from the one it has; it is left out when the curve passes its end
/// points by less than this many pixels.
const OVERSHOOT: f64 = 0.05;
/// ...and the knot would be less than this many pixels from the one that is there.
const CLOSE: f64 = 1.0;
/// The extra room a sharpened corner is given holds as far from the corner
/// as the corner was moved (the polyline's own apex is that far away), and
/// fades out over this many times the extra beyond that.
const SHARPEN_REACH: f64 = 4.0;
/// A knot made by the fitter may sit this fraction of the tolerance off the polyline.
const KNOT_SLACK: f64 = 0.5;
/// An extremum inside a cubic matters unless it is this close (in t) to an
/// end, or the curve bulges less than `BULGE` pixels off its chord. Both are
/// a little stricter than what `eval` counts.
const EXTREMUM_END_T: f64 = 0.018;
const BULGE: f64 = 0.45;
const EXTREMUM_NEAR_T: f64 = 0.002;
/// `merge` looks at stretches of up to this many knots.
const MERGE_SPAN: usize = 3;
/// A stretch is nearly straight when every segment of it runs within this
/// many degrees of its chord. `merge` may then take lines and line ends out
/// of it too: a stem or flat edge with a ripple in it, which the line search
/// cut into pieces with a sliver of curve between them.
const SHALLOW_ANGLE: f64 = 12.0;
/// What replaces a nearly straight stretch may be this many times as far
/// from the polyline (root mean square) as what was there. The tolerance
/// alone is not enough: one long piece that uses all of it traces the scan
/// worse than several that do not.
const SHALLOW_LOSS: f64 = 1.2;
/// A piece at least `lmin_corner` long that bulges less than `STRAIGHT` px
/// is a line in all but name. One such piece on its own, beside curves, is a
/// stem flowing into a curve: it takes in no more than `SLIVER` times
/// `lmin_corner` of them.
const SLIVER: f64 = 1.0;
const STRAIGHT: f64 = 0.1;

/// The edge beyond a corner's rounding is taken from a stretch that says
/// where it is at the corner to within this fraction of the tolerance
/// (one standard error)...
const ROUNDING_FIT: f64 = 0.25;
/// ...which is drawn on this many pixels past the corner's vertex.
const ROUNDING_REACH: f64 = 4.0;

/// A line that fails the invariant along a stretch no longer than this many
/// times the shortest line is cut there, not given up...
const SPLIT_MOST: f64 = 1.0;
/// ...and the cut takes this many windows of the line either side of the stretch.
const SPLIT_MARGIN: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum KnotKind {
    /// A hard corner.
    Corner,
    /// Where a line flows into a curve.
    LineEnd,
    /// An x or y extremum: the tangent is exactly vertical or horizontal.
    Extremum,
    /// Wherever a curve had to be cut to hold the tolerance.
    Split,
}

/// An on-curve point.
#[derive(Clone, Copy, Debug)]
pub(super) struct Knot {
    /// The ring vertex it stands on, or (`on` false) the vertex at the start
    /// of the polyline edge it lies on.
    pub(super) i: usize,
    pub(super) on: bool,
    pub(super) pos: Point,
    /// Travel direction through it when the join is smooth; `None` at a corner.
    pub(super) tan: Option<Vec2>,
    pub(super) kind: KnotKind,
    /// How far it was moved off the polyline to sharpen a corner.
    pub(super) bonus: f64,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shape {
    Line,
    /// The two handles.
    Cubic(Point, Point),
}

/// A knot and the segment that leaves it (for the next knot in the list).
#[derive(Clone, Copy, Debug)]
pub(super) struct Node {
    pub(super) knot: Knot,
    pub(super) shape: Shape,
}

fn toward(from: Point, to: Point, max: f64) -> Point {
    let d = from.distance(to);
    if d <= max || !(d > 0.0) { to } else { from + (to - from) * (max / d) }
}

impl Fitter<'_> {
    pub(super) fn run(&self) -> Option<Vec<Node>> {
        let n = self.ring.n;
        let (corners, seam) = self.find_corners();
        let mut is_corner = vec![false; n];
        for &c in &corners {
            is_corner[c] = true;
        }

        // Cut the ring into pieces: lines and curves, knots at their ends.
        let mut pieces: Vec<Piece> = Vec::new();
        if corners.is_empty() {
            // A smooth contour. Open it where it turns most (never inside a
            // straight stretch) and look for lines.
            let run = self.classify_run(seam, seam + n, false, false);
            let lines: Vec<Piece> = run.into_iter().filter(|p| p.line().is_some()).collect();
            // Start at the first line, so no knot is left at the seam.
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

        // The structure is a proposal; the polyline disposes. A corner that
        // cannot be put back sharp within its allowance is a round corner:
        // the lines either side are cut back to where the edge leaves them,
        // and the bend between is left to the curve fitter. A line that does
        // not hold the invariant once its ends are settled is not a line
        // either. After each change the knots are settled again.
        let mut settled = vec![false; n];
        let knots = loop {
            pieces = self.join_curves(pieces, &is_corner);
            if pieces.is_empty() {
                break Vec::new();
            }
            let (knots, partial) = self.knots(&pieces, &is_corner, &settled);
            let k = pieces.len();
            let failed: Vec<bool> = (0..k)
                .map(|i| {
                    pieces[i].line().is_some()
                        && !self.holds(&Shape::Line, &knots[i], &knots[(i + 1) % k], knots[i].i + pieces[i].i1 - pieces[i].i0)
                })
                .collect();
            // A line that fails beside a corner that could only be sharpened
            // part of the way: the corner is too round for a point.
            let mut round = vec![false; k];
            for i in (0..k).filter(|&i| failed[i]) {
                round[i] |= partial[i];
                round[(i + 1) % k] |= partial[(i + 1) % k];
            }
            if round.iter().any(|&r| r) {
                let mut cut: Vec<(usize, usize)> = pieces.iter().map(|p| (p.i0, p.i1)).collect();
                for i in (0..k).filter(|&i| round[i]) {
                    let p = (i + k - 1) % k;
                    let idx = pieces[i].i0 % n;
                    settled[idx] = true;
                    if let Some(lf) = pieces[p].line() {
                        cut[p].1 = self.trim_end(pieces[p].i0, pieces[p].i1, &lf, false, pieces[p].i1);
                    }
                    if let Some(lf) = pieces[i].line() {
                        cut[i].0 = self.trim_end(pieces[i].i0, pieces[i].i1, &lf, true, pieces[i].i0);
                    }
                    if pieces[p].line().is_some() && pieces[i].line().is_some() {
                        is_corner[idx] = false;
                    }
                }
                let mut next: Vec<Piece> = Vec::with_capacity(k + 4);
                for (pc, &(s, e)) in pieces.iter().zip(&cut) {
                    if e <= s + 1 || pc.line().is_none() {
                        next.push(Piece { kind: Kind::Curve, ..*pc });
                        continue;
                    }
                    if s > pc.i0 {
                        next.push(Piece { i0: pc.i0, i1: s, kind: Kind::Curve });
                    }
                    next.push(Piece { i0: s, i1: e, kind: pc.kind });
                    if e < pc.i1 {
                        next.push(Piece { i0: e, i1: pc.i1, kind: Kind::Curve });
                    }
                }
                pieces = next;
                continue;
            }
            if !failed.iter().any(|&f| f) {
                break knots;
            }
            // A line that fails along a short stretch in its middle (a nick,
            // a speck of ink) is two lines and whatever lies between them.
            // Any other line that fails is not a line.
            let mut next: Vec<Piece> = Vec::with_capacity(k + 4);
            for i in 0..k {
                let pc = pieces[i];
                if !failed[i] {
                    next.push(pc);
                    continue;
                }
                let ends = (is_corner[pc.i0 % n], is_corner[pc.i1 % n]);
                match self.line_misses(&knots[i], &knots[(i + 1) % k], pc.i0, pc.i1).and_then(|m| self.around(pc, m, ends)) {
                    Some(parts) => next.extend(parts),
                    None => next.push(Piece { kind: Kind::Curve, ..pc }),
                }
            }
            pieces = next;
        };

        let mut nodes: Vec<Node> = Vec::new();
        if pieces.is_empty() {
            self.fit_closed(seam, &mut nodes);
        } else {
            let k = pieces.len();
            for i in 0..k {
                let (ka, kb) = (knots[i], knots[(i + 1) % k]);
                match pieces[i].kind {
                    Kind::Line(_) => nodes.push(Node { knot: ka, shape: Shape::Line }),
                    Kind::Curve => self.fit_curve(ka, kb, ka.i + pieces[i].i1 - pieces[i].i0, &mut nodes),
                }
            }
        }
        if nodes.is_empty() {
            return None;
        }
        // From here on a knot's vertex is counted from the start of the ring,
        // and stretches are measured with `span`.
        for x in nodes.iter_mut() {
            x.knot.i %= n;
        }
        if self.opts.extrema {
            nodes = self.split_extrema(nodes);
        }
        self.merge(&mut nodes);
        Some(nodes)
    }

    /// The first and the last vertex of the piece `a..=b` that the straight
    /// line from `ka` to `kb` passes further from than the tolerance there.
    fn line_misses(&self, ka: &Knot, kb: &Knot, a: usize, b: usize) -> Option<(usize, usize)> {
        let r = &self.ring;
        let d = unit(kb.pos - ka.pos)?;
        let off = |j: usize| d.cross(r.p[j] - ka.pos).abs() > self.vtol[j % r.n];
        let first = (a + 1..b).find(|&j| off(j))?;
        let last = (a + 1..b).rev().find(|&j| off(j))?;
        Some((first, last))
    }

    /// The line piece `pc` with the stretch `miss` taken out of it as a
    /// curve: the stretch and `SPLIT_MARGIN` windows either side. `None`
    /// unless the stretch is short and what is left of the line on at least
    /// one side is long enough to be a line in its own right. `ends` says
    /// whether the piece's ends are corners.
    fn around(&self, pc: Piece, miss: (usize, usize), ends: (bool, bool)) -> Option<Vec<Piece>> {
        let r = &self.ring;
        let margin = SPLIT_MARGIN * self.w;
        if r.s[miss.1] - r.s[miss.0] > SPLIT_MOST * self.lmin_corner {
            return None;
        }
        let c0 = r.idx_le(r.s[miss.0] - margin).max(pc.i0);
        let c1 = r.idx_ge(r.s[miss.1] + margin).min(pc.i1);
        // What line fits may use: not the rounding of a corner.
        let lo = if ends.0 { r.idx_ge(r.s[pc.i0] + self.trim).min(c0) } else { pc.i0 };
        let hi = if ends.1 { r.idx_le(r.s[pc.i1] - self.trim).max(c1) } else { pc.i1 };
        let side = |i: usize, j: usize| {
            (j > i + 2 && r.s[j] - r.s[i] >= self.lmin_corner).then(|| self.check_line(i, j, None, f64::INFINITY)).flatten()
        };
        let (left, right) = (side(lo, c0), side(c1, hi));
        if left.is_none() || right.is_none() {
            return None;
        }
        let mut parts = Vec::with_capacity(3);
        let from = match left {
            Some(lf) => {
                parts.push(Piece { i0: pc.i0, i1: c0, kind: Kind::Line(lf) });
                c0
            }
            None => pc.i0,
        };
        let to = if right.is_some() { c1 } else { pc.i1 };
        parts.push(Piece { i0: from, i1: to, kind: Kind::Curve });
        if let Some(lf) = right {
            parts.push(Piece { i0: c1, i1: pc.i1, kind: Kind::Line(lf) });
        }
        Some(parts)
    }

    /// Two curves that meet where there is no corner are one curve. Returns
    /// the pieces in order from a boundary that is kept, or none at all when
    /// the whole contour is one smooth curve.
    fn join_curves(&self, pieces: Vec<Piece>, is_corner: &[bool]) -> Vec<Piece> {
        let n = self.ring.n;
        let k = pieces.len();
        let kept = |i: usize| {
            pieces[i].line().is_some() || pieces[(i + k - 1) % k].line().is_some() || is_corner[pieces[i].i0 % n]
        };
        let Some(first) = (0..k).find(|&i| kept(i)) else { return Vec::new() };
        let mut out: Vec<Piece> = Vec::with_capacity(k);
        let base = pieces[first].i0 % n;
        let mut at = base;
        for step in 0..k {
            let i = (first + step) % k;
            let len = pieces[i].i1 - pieces[i].i0;
            if step > 0 && !kept(i) {
                out.last_mut().expect("the first piece is kept").i1 += len;
            } else {
                out.push(Piece { i0: at, i1: at + len, kind: pieces[i].kind });
            }
            at += len;
        }
        debug_assert_eq!(at, base + n);
        out
    }

    /// The knot at the start of every piece, and whether it is a corner that
    /// could be sharpened only part of the way (see `run`).
    fn knots(&self, pieces: &[Piece], is_corner: &[bool], settled: &[bool]) -> (Vec<Knot>, Vec<bool>) {
        let r = &self.ring;
        let k = pieces.len();
        let prev = |i: usize| (i + k - 1) % k;
        let mut round = vec![false; k];
        let mut knots: Vec<Knot> = (0..k)
            .map(|i| {
                let idx = pieces[i].i0;
                let apex = r.p[idx];
                let tol = self.vtol[idx % r.n];
                let hard = is_corner[idx % r.n] || (pieces[prev(i)].line().is_some() && pieces[i].line().is_some());
                // How far this corner may be moved off the polyline: a
                // fraction of the room around it.
                let room = || {
                    let most = tol + SHARPEN_MAX;
                    let across = self.near.across(self.id, idx % r.n, most / SHARPEN_PART);
                    let before = apex.distance(r.p[pieces[prev(i)].i0]);
                    let after = apex.distance(r.p[pieces[i].i1]);
                    let side = |d: f64| if d > 1e-9 { d } else { f64::MAX };
                    most.min(tol.max(SHARPEN_PART * across.min(side(before)).min(side(after))))
                };
                let mut sharpen = |target: Point| {
                    if settled[idx % r.n] {
                        apex
                    } else {
                        // As far towards the target as the allowance goes.
                        let limit = room();
                        round[i] = apex.distance(target) > limit;
                        toward(apex, target, limit)
                    }
                };
                // Where a curve side of this corner would run if the scan
                // had not rounded the corner.
                let curve_in = || self.beyond_rounding(pieces[prev(i)].i0, pieces[prev(i)].i1, false);
                let curve_out = || self.beyond_rounding(pieces[i].i0, pieces[i].i1, true);
                let (pos, kind) = match (pieces[prev(i)].line(), pieces[i].line()) {
                    // A scan rounds every corner a little, and the lines
                    // either side know better where it was.
                    (Some(l1), Some(l2)) => {
                        let target = l1.intersect(&l2).unwrap_or_else(|| l1.project(apex).midpoint(l2.project(apex)));

                        (sharpen(target), KnotKind::Corner)
                    }
                    (Some(l), None) | (None, Some(l)) => {
                        if hard {
                            // On the line, and along it towards where the
                            // curve on the other side would have met it.
                            let on_line = sharpen(l.project(apex));
                            let ext = if pieces[i].line().is_some() { curve_in() } else { curve_out() };
                            let met = ext.and_then(|e| meets_line(&e, &l));
                            let pos = match met {
                                Some(target) if !settled[idx % r.n] && on_line.distance(l.project(apex)) < 1e-9 => {
                                    let left = (room().powi(2) - on_line.distance_squared(apex)).max(0.0).sqrt();
                                    toward(on_line, l.project(target), left)
                                }
                                _ => on_line,
                            };
                            (pos, KnotKind::Corner)
                        } else {
                            // A line flowing into a curve ends on the line.
                            (toward(apex, l.project(apex), KNOT_SLACK * tol), KnotKind::LineEnd)
                        }
                    }
                    (None, None) => {
                        let met = if is_corner[idx % r.n] && !settled[idx % r.n] {
                            curve_in().zip(curve_out()).and_then(|(e1, e2)| meets(&e1, &e2))
                        } else {
                            None
                        };
                        (met.map_or(apex, |target| toward(apex, target, room())), KnotKind::Corner)
                    }
                };
                let moved = pos.distance(apex);
                let bonus = if kind == KnotKind::Corner { (moved - tol).max(0.0) } else { 0.0 };
                Knot { i: idx, on: true, pos, tan: None, kind, bonus }
            })
            .collect();
        // At a smooth knot the neighbour is a line: take its direction as
        // drawn, so the join is exactly tangent.
        for i in 0..k {
            if knots[i].kind != KnotKind::LineEnd {
                continue;
            }
            let (from, to) = if pieces[i].line().is_some() { (i, (i + 1) % k) } else { (prev(i), i) };
            let fallback = pieces[from].line().map(|l| l.d);
            knots[i].tan = unit(knots[to].pos - knots[from].pos).or(fallback);
        }
        (knots, round)
    }

    /// The end index of the stretch from knot `ka` to knot `kb`, going forward.
    fn span(&self, ka: &Knot, kb: &Knot) -> usize {
        let n = self.ring.n;
        let d = (kb.i + 3 * n - ka.i) % n;
        ka.i + if d == 0 { n } else { d }
    }

    /// The edge of the curve piece `a..=b` as it runs up to the corner at one
    /// of its ends (`a` when `forward`), judged without the vertices within
    /// `trim` of that corner, where the scan rounds it: a parabola through
    /// the stretch beyond them, drawn on towards and past the corner as
    /// points a quarter pixel apart. `None` when no stretch of the piece is
    /// that simple.
    fn beyond_rounding(&self, a: usize, b: usize, forward: bool) -> Option<Vec<Point>> {
        let r = &self.ring;
        let whole = r.s[b] - r.s[a];
        let limit = ROUNDING_FIT * self.opts.tolerance;
        let mut tried = usize::MAX;
        for reach in [8.0, 4.0, 2.0] {
            // The vertices from `trim` to `reach` windows further in.
            let far = self.trim + (reach * self.w).min(whole - 2.0 * self.trim);
            let (lo, hi) = if forward {
                (r.idx_ge(r.s[a] + self.trim).min(b), r.idx_le(r.s[a] + far).max(a))
            } else {
                (r.idx_ge(r.s[b] - far).min(b), r.idx_le(r.s[b] - self.trim).max(a))
            };
            if hi < lo + 4 || hi - lo == tried {
                continue;
            }
            tried = hi - lo;
            // Offsets across the chord as a quadratic in the position along
            // it, measured from the vertex nearest the corner.
            let (near, end) = if forward { (lo, hi) } else { (hi, lo) };
            let Some(d) = unit(r.p[end] - r.p[near]) else { continue };
            let half = 0.5 * r.p[near].distance(r.p[end]);
            let coords = |q: Point| (d.dot(q - r.p[near]) / half, d.cross(q - r.p[near]));
            let mut m = [[0.0; 3]; 3];
            let mut v = [0.0; 3];
            for q in &r.p[lo..=hi] {
                let (t, e) = coords(*q);
                let pow = [1.0, t, t * t];
                for row in 0..3 {
                    for col in 0..3 {
                        m[row][col] += pow[row] * pow[col];
                    }
                    v[row] += pow[row] * e;
                }
            }
            let Some(c) = solve(m, v, 3) else { continue };
            let at = |t: f64| c[0] + c[1] * t + c[2] * t * t;
            // How well the stretch pins the edge down at the corner: the
            // scatter about the parabola, times what the fit makes of it
            // that far beyond its points.
            let depth = if forward { r.s[near] - r.s[a] } else { r.s[b] - r.s[near] };
            let x = -depth / half;
            let pow = [1.0, x, x * x];
            let Some(z) = solve(m, pow, 3) else { continue };
            let rss: f64 = r.p[lo..=hi].iter().map(|q| (coords(*q).1 - at(coords(*q).0)).powi(2)).sum();
            let spread = (0..3).map(|k| pow[k] * z[k]).sum::<f64>().max(0.0);
            if !((rss / (hi - lo - 2) as f64 * spread).sqrt() <= limit) {
                continue;
            }
            let normal = Vec2::new(-d.y, d.x);
            let steps = ((depth + ROUNDING_REACH) / 0.25).ceil() as usize;
            return Some(
                (0..=steps)
                    .map(|k| {
                        let x = -0.25 * k as f64;
                        r.p[near] + d * x + normal * at(x / half)
                    })
                    .collect(),
            );
        }
        None
    }

    /// How many vertices at each end of the stretch from `ka` to `kb`
    /// (vertex `b`) lie in the rounding of a corner there. A curve is fitted
    /// without them, as a line is; the invariant is still asked of them.
    fn rounded(&self, ka: &Knot, kb: &Knot, b: usize) -> (usize, usize) {
        let r = &self.ring;
        let last = if kb.on { b - 1 } else { b };
        let hard = |k: &Knot| k.kind == KnotKind::Corner && k.tan.is_none() && k.on;
        let head = if hard(ka) { (ka.i + 1..=last).take_while(|&j| r.s[j] - r.s[ka.i] < self.trim).count() } else { 0 };
        let tail = if hard(kb) { (ka.i + 1..=last).rev().take_while(|&j| r.s[b] - r.s[j] < self.trim).count() } else { 0 };
        if head + tail + 3 > last - ka.i { (0, 0) } else { (head, tail) }
    }

    /// One cubic through `pts` (the stretch from `ka` to `kb`), fitted
    /// without the first `skip.0` and the last `skip.1` points between the ends.
    fn fit_without(&self, pts: &[Point], skip: (usize, usize), ka: &Knot, kb: &Knot) -> Trial {
        let n = pts.len();
        let mut q = Vec::with_capacity(n);
        q.push(pts[0]);
        q.extend_from_slice(&pts[1 + skip.0..n - 1 - skip.1]);
        q.push(pts[n - 1]);
        let (cubic, err, at) = fit_one(self.opts.tolerance, self.w, &q, ka.tan, kb.tan);
        (cubic, err, if at == 0 { 0 } else { (at + skip.0).min(n - 1) })
    }

    /// The cubic for the stretch from `ka` to `kb` if one holds: fitted
    /// without the rounding of a corner at its ends, or failing that to
    /// every vertex.
    fn fit_held(&self, ka: &Knot, kb: &Knot, b: usize, pts: &[Point]) -> Option<(Shape, Cubic)> {
        let skip = self.rounded(ka, kb, b);
        if skip != (0, 0) {
            let trial = self.fit_without(pts, skip, ka, kb);
            if let Some(shape) = self.accept(&trial, ka, kb, b) {
                return Some((shape, trial.0));
            }
        }
        let trial = fit_one(self.opts.tolerance, self.w, pts, ka.tan, kb.tan);
        self.accept(&trial, ka, kb, b).map(|shape| (shape, trial.0))
    }

    /// The points a curve from `ka` to `kb` (vertex `b`) is fitted to: the
    /// knots, and between them the vertices that belong to neither.
    fn points(&self, ka: &Knot, kb: &Knot, b: usize) -> Vec<Point> {
        let last = if kb.on { b - 1 } else { b };
        let mut q = Vec::with_capacity(b - ka.i + 2);
        q.push(ka.pos);
        q.extend_from_slice(&self.ring.p[ka.i + 1..=last]);
        q.push(kb.pos);
        q
    }

    /// Distance from `p` to the polyline between vertices `lo` and `hi`.
    fn distance_to_stretch(&self, p: Point, lo: usize, hi: usize) -> f64 {
        let r = &self.ring;
        let mut best = f64::MAX;
        for j in lo..hi {
            let (a, b) = (r.p[j], r.p[j + 1]);
            let ab = b - a;
            let l2 = ab.hypot2();
            let t = if l2 > 0.0 { ((p - a).dot(ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
            best = best.min((a + ab * t).distance_squared(p));
        }
        if hi <= lo {
            best = r.p[lo].distance_squared(p);
        }
        best.sqrt()
    }

    // -----------------------------------------------------------------------
    // The invariant.

    /// Does `shape`, drawn from `ka` to `kb`, stay within tolerance of the
    /// polyline between vertices `ka.i` and `b`, both ways? Every vertex must
    /// be near the shape, and every point of the shape near the polyline.
    /// Only next to a corner that was moved off the polyline to sharpen it is
    /// there more room, by as much as it was moved, fading out with distance.
    pub(super) fn holds(&self, shape: &Shape, ka: &Knot, kb: &Knot, b: usize) -> bool {
        let r = &self.ring;
        let a = ka.i;
        let c = match *shape {
            Shape::Line => {
                let d = (kb.pos - ka.pos) / 3.0;
                Cubic { p: [ka.pos, ka.pos + d, kb.pos - d, kb.pos] }
            }
            Shape::Cubic(c1, c2) => Cubic { p: [ka.pos, c1, c2, kb.pos] },
        };
        let n = r.n;
        // The tolerance where the polyline is at vertex `j`, for the point `p`.
        let room = |p: Point, j: usize| {
            // In full as far from the corner as the polyline's own apex is,
            // fading beyond that.
            let fade = |k: &Knot| {
                if k.bonus > 0.0 {
                    let moved = k.bonus + self.vtol[k.i % n];
                    k.bonus - (p.distance(k.pos) - moved).max(0.0) / SHARPEN_REACH
                } else {
                    0.0
                }
            };
            self.vtol[j % n] + fade(ka).max(fade(kb)).max(0.0)
        };
        // Polyline to outline: the nearest point of the shape to each vertex.
        let (last, hi) = if kb.on { (b - 1, b) } else { (b, b + 1) };
        let total = r.s[hi] - r.s[a];
        let mut ts: Vec<f64> = Vec::with_capacity(b - a + 1);
        let mut prev = 0.0;
        for j in a + 1..=last {
            let p = r.p[j];
            let guess = if total > 0.0 { (r.s[j] - r.s[a]) / total } else { 0.5 };
            let (t1, d1) = c.nearest(p, guess);
            let (t, d) = if d1 <= room(p, j) {
                (t1, d1)
            } else {
                let (t2, d2) = c.nearest(p, prev);
                if d2 < d1 { (t2, d2) } else { (t1, d1) }
            };
            if d > room(p, j) {
                return false;
            }
            ts.push(t);
            prev = t;
        }
        // Outline to polyline: points along the shape, about a pixel apart.
        let m = (total.ceil() as usize).clamp(6, 400);
        let mut j = a;
        for k in 1..m {
            let t = k as f64 / m as f64;
            let p = c.eval(t);
            while j < last && ts[j - a] < t {
                j += 1;
            }
            let allowed = room(p, j).min(room(p, (j + 1).min(hi)));
            if self.distance_to_stretch(p, j.saturating_sub(3).max(a), (j + 3).min(hi)) > allowed
                && self.distance_to_stretch(p, a, hi) > allowed
            {
                return false;
            }
        }
        true
    }

    // -----------------------------------------------------------------------
    // Curves.

    /// Fit the stretch from `ka` to `kb` (vertex `b`), which holds no corner
    /// and no line. Pushes `ka` and every knot added on the way, not `kb`.
    fn fit_curve(&self, ka: Knot, kb: Knot, b: usize, nodes: &mut Vec<Node>) {
        let a = ka.i;
        let mut cur = ka;
        if self.opts.extrema && b > a + 1 {
            let q = self.points(&ka, &kb, b);
            for e in self.find_extrema(&q, None) {
                // It lies between vertices `before` and `after` of `q`.
                let i = a + e.before;
                if i <= cur.i || i + 1 >= b || e.after != e.before + 1 {
                    continue;
                }
                if self.distance_to_stretch(e.pos, i, i + 1) > KNOT_SLACK * self.vtol[i % self.ring.n] {
                    continue;
                }
                let k = Knot { i, on: false, pos: e.pos, tan: Some(e.dir), kind: KnotKind::Extremum, bonus: 0.0 };
                self.fit_range(cur, k, i, nodes);
                cur = k;
            }
        }
        self.fit_range(cur, kb, b, nodes);
    }

    /// Fit a contour with no corners and no lines, opened at vertex `seam`.
    fn fit_closed(&self, seam: usize, nodes: &mut Vec<Node>) {
        let r = &self.ring;
        let n = r.n;
        let mut knots: Vec<Knot> = Vec::new();
        if self.opts.extrema {
            // Three laps, so the middle one can be searched without wrap-around.
            let q: Vec<Point> = (0..3 * n + 1).map(|i| r.p[seam + i % n]).collect();
            for e in self.find_extrema(&q, Some(n)) {
                if e.before < n || e.before >= 2 * n || e.after != e.before + 1 {
                    continue;
                }
                let i = seam + e.before - n;
                if knots.last().is_some_and(|l| l.i >= i) {
                    continue;
                }
                if self.distance_to_stretch(e.pos, i, i + 1) > KNOT_SLACK * self.vtol[i % n] {
                    continue;
                }
                knots.push(Knot { i, on: false, pos: e.pos, tan: Some(e.dir), kind: KnotKind::Extremum, bonus: 0.0 });
            }
        }
        if knots.is_empty() {
            // No knot at all: start at the seam, with the tangent measured there.
            let s = r.s[n + seam];
            let tan = unit(r.at(s + self.w) - r.at(s - self.w));
            knots.push(Knot { i: seam, on: true, pos: r.p[seam], tan, kind: KnotKind::Split, bonus: 0.0 });
        }
        for (k, ka) in knots.iter().enumerate() {
            let kb = knots[(k + 1) % knots.len()];
            self.fit_range(*ka, kb, self.span(ka, &kb), nodes);
        }
    }

    /// The segment between two knots at neighbouring vertices.
    fn tiny(&self, ka: &Knot, kb: &Knot, b: usize) -> Shape {
        if ka.tan.is_none() && kb.tan.is_none() {
            return Shape::Line;
        }
        let third = ka.pos.distance(kb.pos) / 3.0;
        let chord = unit(kb.pos - ka.pos).unwrap_or(Vec2::new(1.0, 0.0));
        let shape = Shape::Cubic(ka.pos + ka.tan.unwrap_or(chord) * third, kb.pos - kb.tan.unwrap_or(chord) * third);
        if third > 1e-4 && self.holds(&shape, ka, kb, b) { shape } else { Shape::Line }
    }

    fn fit_range(&self, ka: Knot, kb: Knot, b: usize, nodes: &mut Vec<Node>) {
        let pts = self.points(&ka, &kb, b);
        if pts.len() < 3 {
            nodes.push(Node { knot: ka, shape: self.tiny(&ka, &kb, b) });
            return;
        }
        let trial = fit_one(self.opts.tolerance, self.w, &pts, ka.tan, kb.tan);
        self.fit_rec(ka, kb, b, &pts, trial, nodes);
    }

    /// A cubic that passed the quick test and holds the invariant.
    fn accept(&self, trial: &Trial, ka: &Knot, kb: &Knot, b: usize) -> Option<Shape> {
        let (cubic, err, _) = trial;
        if *err > self.opts.tolerance + ka.bonus.max(kb.bonus) {
            return None;
        }
        let shape = Shape::Cubic(cubic.p[1], cubic.p[2]);
        self.holds(&shape, ka, kb, b).then_some(shape)
    }

    fn fit_rec(&self, ka: Knot, kb: Knot, b: usize, pts: &[Point], trial: Trial, nodes: &mut Vec<Node>) {
        let skip = self.rounded(&ka, &kb, b);
        if skip != (0, 0)
            && let Some(shape) = self.accept(&self.fit_without(pts, skip, &ka, &kb), &ka, &kb, b)
        {
            nodes.push(Node { knot: ka, shape });
            return;
        }
        if let Some(shape) = self.accept(&trial, &ka, &kb, b) {
            nodes.push(Node { knot: ka, shape });
            return;
        }
        // Split, and fit the halves. Both share the tangent measured at the
        // split, so the join is smooth. Two places are tried: the worst point
        // (which finds a change of character, such as a flat run meeting a
        // tight one) and the middle (which keeps an even curve's pieces
        // even); the one whose halves fit better wins.
        let n = pts.len();
        let (p0, p3) = (pts[0], pts[n - 1]);
        let tol = self.opts.tolerance;
        let cum = cumulative(pts);
        let len = cum[n - 1];
        let middle = cum.partition_point(|&s| s < 0.5 * len);
        struct Split {
            score: f64,
            knot: Knot,
            left: Vec<Point>,
            right: Vec<Point>,
            halves: [Option<Trial>; 2],
        }
        let mut choice: Option<Split> = None;
        for k in [trial.2.clamp(1, n - 2), middle.clamp(1, n - 2)] {
            let i = ka.i + k;
            if choice.as_ref().is_some_and(|c| c.knot.i == i) {
                continue;
            }
            let reach = self.w.min(cum[k]).min(len - cum[k]);
            let tangent = unit(point_at(pts, &cum, cum[k] + reach) - point_at(pts, &cum, cum[k] - reach))
                .or_else(|| unit(pts[k + 1] - pts[k - 1]))
                .or_else(|| unit(p3 - p0))
                .unwrap_or(Vec2::new(1.0, 0.0));
            // The new on-curve point is not the vertex itself, noise and
            // all, but where its neighbours say the edge is.
            let pos = smoothed(pts, &cum, k, reach, tangent, KNOT_SLACK * self.vtol[i % self.ring.n]);
            let knot = Knot { i, on: true, pos, tan: Some(tangent), kind: KnotKind::Split, bonus: 0.0 };
            let mut left = pts[..=k].to_vec();
            left[k] = pos;
            let mut right = pts[k..].to_vec();
            right[0] = pos;
            let lt = (k >= 2).then(|| fit_one(tol, self.w, &left, ka.tan, knot.tan));
            let rt = (n - k >= 3).then(|| fit_one(tol, self.w, &right, knot.tan, kb.tan));
            let score = lt.map_or(0.0, |f| f.1).max(rt.map_or(0.0, |f| f.1));
            if choice.as_ref().is_none_or(|c| score < c.score) {
                choice = Some(Split { score, knot, left, right, halves: [lt, rt] });
            }
        }
        let Split { knot, left, right, halves: [lt, rt], .. } = choice.expect("a split was tried");
        match lt {
            Some(t) => self.fit_rec(ka, knot, knot.i, &left, t, nodes),
            None => nodes.push(Node { knot: ka, shape: self.tiny(&ka, &knot, knot.i) }),
        }
        match rt {
            Some(t) => self.fit_rec(knot, kb, b, &right, t, nodes),
            None => nodes.push(Node { knot, shape: self.tiny(&knot, &kb, b) }),
        }
    }

    // -----------------------------------------------------------------------
    // Passes over the finished outline.

    /// Cut every cubic at the x/y extrema inside it, so that each one is an
    /// on-curve point with an exactly horizontal or vertical tangent. The
    /// outline's shape does not change.
    fn split_extrema(&self, nodes: Vec<Node>) -> Vec<Node> {
        let mut out: Vec<Node> = Vec::with_capacity(nodes.len() + 8);
        for (k, node) in nodes.iter().enumerate() {
            let kb = nodes[(k + 1) % nodes.len()].knot;
            let b = self.span(&node.knot, &kb);
            let Shape::Cubic(c1, c2) = node.shape else {
                out.push(*node);
                continue;
            };
            let mut rest = Cubic { p: [node.knot.pos, c1, c2, kb.pos] };
            let mut ka = node.knot;
            let mut done = 0.0;
            // The first polyline edge the next knot may lie on.
            let mut lo = node.knot.i + 1;
            for (t, x_extremum) in interior_extrema(&rest, (stays(&node.knot), stays(&kb))) {
                // The polyline edge this knot lies on: the nearest one that
                // leaves at least one vertex on each side.
                if lo >= b {
                    break;
                }
                let (left, mut right) = rest.split((t - done) / (1.0 - done));
                let mut left = left;
                let pos = left.p[3];
                let off = |j: usize| self.distance_to_stretch(pos, j, j + 1);
                let i = (lo..b).min_by(|&x, &y| off(x).total_cmp(&off(y))).unwrap_or(lo);
                lo = i + 1;
                let going = right.p[1] - pos;
                let dir = if x_extremum {
                    left.p[2].x = pos.x;
                    right.p[1].x = pos.x;
                    Vec2::new(0.0, if going.y < 0.0 { -1.0 } else { 1.0 })
                } else {
                    left.p[2].y = pos.y;
                    right.p[1].y = pos.y;
                    Vec2::new(if going.x < 0.0 { -1.0 } else { 1.0 }, 0.0)
                };
                out.push(Node { knot: ka, shape: Shape::Cubic(left.p[1], left.p[2]) });
                ka = Knot { i: i % self.ring.n, on: false, pos, tan: Some(dir), kind: KnotKind::Extremum, bonus: 0.0 };
                rest = right;
                done = t;
            }
            out.push(Node { knot: ka, shape: Shape::Cubic(rest.p[1], rest.p[2]) });
        }
        out
    }

    /// Is the stretch from knot `before` across the next `r` knots nearly
    /// straight: no corner inside it, and every segment, lines included,
    /// within `SHALLOW_ANGLE` of the chord of the whole stretch?
    fn shallow(&self, nodes: &[Node], before: usize, r: usize) -> bool {
        let len = nodes.len();
        let at = |j: usize| (before + j) % len;
        let Some(chord) = unit(nodes[at(r + 1)].knot.pos - nodes[before].knot.pos) else { return false };
        let cos = SHALLOW_ANGLE.to_radians().cos();
        let along = |v: Vec2| unit(v).is_none_or(|u| u.dot(chord) >= cos);
        (1..=r).all(|j| nodes[at(j)].knot.kind != KnotKind::Corner)
            && (0..=r).all(|j| {
                let (p0, p3) = (nodes[at(j)].knot.pos, nodes[at(j + 1)].knot.pos);
                match nodes[at(j)].shape {
                    Shape::Line => along(p3 - p0),
                    Shape::Cubic(c1, c2) => along(p3 - p0) && along(c1 - p0) && along(p3 - c2),
                }
            })
    }

    /// One line in place of the stretch from knot `before` across the next
    /// `r` knots, if it holds the invariant and its mean squared distance
    /// from the polyline is at most `limit`. A smooth knot at either end
    /// takes the line's direction, and the curve beyond it is fitted again
    /// to arrive that way; where the neighbour is a line, the knot is the
    /// corner between the two. Returns the new list, rotated.
    fn line_across(&self, nodes: &[Node], before: usize, r: usize, limit: f64) -> Option<Vec<Node>> {
        let len = nodes.len();
        if len < r + 3 {
            return None;
        }
        let at = |j: usize| (before + j) % len;
        let (mut prev, mut ka, mut end) = (nodes[at(len - 1)], nodes[before].knot, nodes[at(r + 1)]);
        let after = nodes[at(r + 2)].knot;
        let dir = unit(end.knot.pos - ka.pos)?;
        let b = self.span(&ka, &end.knot);
        let refit = |from: &Knot, to: &Knot| {
            let z = self.span(from, to);
            let pts = self.points(from, to, z);
            let shape = if pts.len() < 3 {
                self.tiny(from, to, z)
            } else {
                self.fit_held(from, to, z, &pts)?.0
            };
            let Shape::Cubic(c1, c2) = shape else { return None };
            let whole = Cubic { p: [from.pos, c1, c2, to.pos] };
            // No extremum may be left inside it, however near its end.
            (!self.opts.extrema || interior_extrema(&whole, (false, false)).is_empty()).then_some(shape)
        };
        if ka.tan.is_some() {
            match prev.shape {
                Shape::Line => ka = Knot { tan: None, kind: KnotKind::Corner, bonus: 0.0, ..ka },
                Shape::Cubic(..) => {
                    ka = Knot { tan: Some(dir), kind: KnotKind::LineEnd, ..ka };
                    prev.shape = refit(&prev.knot, &ka)?;
                }
            }
        }
        if end.knot.tan.is_some() {
            match end.shape {
                Shape::Line => end.knot = Knot { tan: None, kind: KnotKind::Corner, bonus: 0.0, ..end.knot },
                Shape::Cubic(..) => {
                    end.knot = Knot { tan: Some(dir), kind: KnotKind::LineEnd, ..end.knot };
                    end.shape = refit(&end.knot, &after)?;
                }
            }
        }
        let pts = self.points(&ka, &end.knot, b);
        let line = as_cubic(&Shape::Line, ka.pos, end.knot.pos);
        if sum_sq(&pts, &line) > limit * pts.len() as f64 || !self.holds(&Shape::Line, &ka, &end.knot, b) {
            return None;
        }
        let mut out: Vec<Node> = Vec::with_capacity(len - r);
        out.push(end);
        out.extend((r + 2..len - 1).map(|j| nodes[at(j)]));
        out.push(prev);
        out.push(Node { knot: ka, shape: Shape::Line });
        Some(out)
    }

    /// One step of `merge`: the list with knots `k .. k+r-1` taken out, if
    /// they can be.
    fn merge_at(&self, nodes: &[Node], k: usize, r: usize) -> Option<Vec<Node>> {
        let len = nodes.len();
        let removable = |k: &Knot| matches!(k.kind, KnotKind::Split | KnotKind::Extremum);
            let at = |j: usize| (k + j) % len;
            let before = (k + len - 1) % len;
            let curves = r <= 3
                && (0..r).all(|j| removable(&nodes[at(j)].knot))
                && (0..r).all(|j| matches!(nodes[at(j)].shape, Shape::Cubic(..)))
                && matches!(nodes[before].shape, Shape::Cubic(..));
            if !curves && !self.shallow(nodes, before, r) {
                return None;
            }
            let (ka, kb) = (nodes[before].knot, nodes[at(r)].knot);
            let b = self.span(&ka, &kb);
            let pts = self.points(&ka, &kb, b);
            if pts.len() < 3 {
                return None;
            }
            // Pieces that are lines in all but name, and the length
            // of everything else.
            let (mut long, mut rest) = (0usize, 0.0);
            for j in 0..=r {
                let (a, z) = (&nodes[(before + j) % len], &nodes[(before + j + 1) % len].knot);
                let d = a.knot.pos.distance(z.pos);
                if d >= self.lmin_corner && bulge(&as_cubic(&a.shape, a.knot.pos, z.pos)) < STRAIGHT {
                    long += 1;
                } else {
                    rest += d;
                }
            }
            // One of them on its own, beside curves, is a stem
            // flowing into a curve, not a rippled edge. It takes in a
            // sliver of curve at its end and nothing more.
            if !curves && long == 1 && rest >= SLIVER * self.lmin_corner {
                return None;
            }
            // The mean squared distance the new piece may have where
            // something straight goes into it: a little more than
            // what is there now.
            let limit = if curves && long == 0 {
                f64::INFINITY
            } else {
                let (mut was, mut count) = (0.0, 0usize);
                for j in 0..=r {
                    let (a, z) = (nodes[(before + j) % len], nodes[(before + j + 1) % len].knot);
                    let q = self.points(&a.knot, &z, self.span(&a.knot, &z));
                    was += sum_sq(&q, &as_cubic(&a.shape, a.knot.pos, z.pos));
                    count += q.len();
                }
                SHALLOW_LOSS * SHALLOW_LOSS * was / count as f64
            };
            if !curves && let Some(next) = self.line_across(nodes, before, r, limit) {
                return Some(next);
            }
            let Some((shape, cubic)) = self.fit_held(&ka, &kb, b, &pts) else { return None };
            if sum_sq(&pts, &cubic) > limit * pts.len() as f64 {
                return None;
            }
            let mut piece = vec![Node { knot: ka, shape }, Node { knot: kb, shape: Shape::Line }];
            if self.opts.extrema {
                piece = self.split_extrema(piece);
                piece.pop();
                // `split_extrema` treats its input as a ring: the
                // second node is only there to end the first.
                piece.retain(|x| x.knot.i != kb.i || x.knot.on != kb.on || x.knot.pos != kb.pos);
            } else {
                piece.pop();
            }
            if piece.len() > r {
                return None;
            }
            // Replace nodes before, k .. k+r-1 by `piece`.
            let mut next: Vec<Node> = Vec::with_capacity(len);
            let start = at(r);
            for j in 0..len - r - 1 {
                next.push(nodes[(start + j) % len]);
            }
            next.extend(piece);
            Some(next)
    }

    /// Take out every knot the outline can do without, in two ways.
    ///
    /// Up to three knots in a row that are neither corners nor line ends go
    /// when one cubic across them holds the invariant. This is what turns
    /// the ripples on a flat top into a single extremum.
    ///
    /// A stretch that runs nearly straight (`shallow`) across up to
    /// `MERGE_SPAN` knots, lines and line ends among them, becomes one line,
    /// or failing that one cubic, when that fits the polyline no worse than
    /// `SHALLOW_LOSS` times what it replaces. This is for the stem or flat
    /// edge that ripples a little: the line search cuts it into pieces with
    /// a sliver of curve at each ripple.
    ///
    /// Either way a new cubic is cut at its own extrema, and the change is
    /// kept only if it leaves fewer knots than before.
    fn merge(&self, nodes: &mut Vec<Node>) {
        // What was tried and did not work, by everything it depended on:
        // the stretch and the segment either side of it.
        let mut failed: std::collections::HashSet<u64> = Default::default();
        let key = |nodes: &[Node], k: usize, r: usize| {
            use std::hash::{Hash, Hasher};
            let len = nodes.len();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            r.hash(&mut h);
            for j in 0..(r + 4).min(len) {
                let x = &nodes[(k + len - 2 + j) % len];
                let tan = x.knot.tan.unwrap_or(Vec2::ZERO).to_point();
                let (c1, c2) = if let Shape::Cubic(c1, c2) = x.shape { (c1, c2) } else { (x.knot.pos, x.knot.pos) };
                (x.knot.kind as u8, x.knot.i, x.knot.on, matches!(x.shape, Shape::Line)).hash(&mut h);
                for p in [x.knot.pos, tan, c1, c2] {
                    (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
                }
            }
            h.finish()
        };
        for _ in 0..4 {
            let mut changed = false;
            let mut k = 0;
            while k < nodes.len() {
                let len = nodes.len();
                let mut done = false;
                for r in (1..=MERGE_SPAN).rev() {
                    // Knots k .. k+r-1 go; the curve runs from the knot
                    // before them to the knot after.
                    if len < r + 2 {
                        continue;
                    }
                    let id = key(nodes, k, r);
                    if failed.contains(&id) {
                        continue;
                    }
                    match self.merge_at(nodes, k, r) {
                        Some(next) => {
                            *nodes = next;
                            changed = true;
                            done = true;
                            break;
                        }
                        None => {
                            failed.insert(id);
                        }
                    }
                }
                if done {
                    // A line end whose line went into a curve is a knot like any other.
                    let len = nodes.len();
                    for j in 0..len {
                        let lines = matches!(nodes[j].shape, Shape::Line)
                            || matches!(nodes[(j + len - 1) % len].shape, Shape::Line);
                        if nodes[j].knot.kind == KnotKind::LineEnd && !lines {
                            nodes[j].knot.kind = KnotKind::Split;
                        }
                    }
                    // The list was rotated: start over on it.
                    k = 0;
                } else {
                    k += 1;
                }
            }
            if !changed {
                break;
            }
        }
        // Start the outline at a knot that stays, when there is one.
        if let Some(first) = nodes.iter().position(|x| stays(&x.knot)) {
            nodes.rotate_left(first);
        }
    }
}

/// Where the points `ext` (see `beyond_rounding`), taken in order, first cross the line.
fn meets_line(ext: &[Point], l: &LineFit) -> Option<Point> {
    ext.windows(2).find_map(|w| {
        let (e0, e1) = (l.offset(w[0]), l.offset(w[1]));
        // Closer than 10 degrees to parallel they meet too far away to trust.
        let steep = unit(w[1] - w[0]).is_some_and(|d| d.cross(l.d).abs() >= 0.17);
        (e0 * e1 <= 0.0 && e0 != e1 && steep).then(|| w[0] + (w[1] - w[0]) * (e0 / (e0 - e1)))
    })
}

/// Where two such runs of points first cross each other.
fn meets(a: &[Point], b: &[Point]) -> Option<Point> {
    let mut best: Option<(usize, Point)> = None;
    for (i, u) in a.windows(2).enumerate() {
        for (j, v) in b.windows(2).enumerate() {
            if best.is_some_and(|(k, _)| i + j >= k) {
                break;
            }
            let (du, dv) = (u[1] - u[0], v[1] - v[0]);
            let cross = du.cross(dv);
            if cross.abs() < 0.17 * du.hypot() * dv.hypot() {
                continue;
            }
            let (s, t) = ((v[0] - u[0]).cross(dv) / cross, (v[0] - u[0]).cross(du) / cross);
            if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
                best = Some((i + j, u[0] + du * s));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// A knot no pass may take out.
fn stays(k: &Knot) -> bool {
    matches!(k.kind, KnotKind::Corner | KnotKind::LineEnd)
}

/// The segment as a cubic, a line being one with its handles on the chord.
fn as_cubic(shape: &Shape, p0: Point, p3: Point) -> Cubic {
    match *shape {
        Shape::Line => Cubic { p: [p0, p0 + (p3 - p0) / 3.0, p3 - (p3 - p0) / 3.0, p3] },
        Shape::Cubic(c1, c2) => Cubic { p: [p0, c1, c2, p3] },
    }
}

/// The sum of the squared distances from the points to the curve.
fn sum_sq(pts: &[Point], c: &Cubic) -> f64 {
    let cum = cumulative(pts);
    let len = cum[pts.len() - 1].max(1e-9);
    pts.iter().zip(&cum).map(|(p, s)| c.nearest(*p, s / len).1.powi(2)).sum()
}

/// How far the curve gets from the straight line through its ends.
fn bulge(c: &Cubic) -> f64 {
    let chord = c.p[3] - c.p[0];
    let len = chord.hypot();
    (1..16)
        .map(|i| {
            let v = c.eval(i as f64 / 16.0) - c.p[0];
            if len > 1e-9 { (chord.cross(v) / len).abs() } else { v.hypot() }
        })
        .fold(0.0, f64::max)
}

/// The x/y extrema inside a cubic that matter, in order of t. The flag says
/// whether it is an extremum of x (the tangent is vertical there).
/// `fixed` says, for the start and the end of the curve, whether the knot
/// there has to stay (see `OVERSHOOT`).
fn interior_extrema(c: &Cubic, fixed: (bool, bool)) -> Vec<(f64, bool)> {
    let mut out: Vec<(f64, bool)> = Vec::new();
    if bulge(c) < BULGE {
        return out;
    }
    let (d0, d1, d2) = (c.p[1] - c.p[0], c.p[2] - c.p[1], c.p[3] - c.p[2]);
    for x_axis in [true, false] {
        let pick = |v: Vec2| if x_axis { v.x } else { v.y };
        let (qa, qb, qc) = (pick(d0) - 2.0 * pick(d1) + pick(d2), 2.0 * (pick(d1) - pick(d0)), pick(d0));
        let mut roots = [f64::NAN; 2];
        if qa.abs() < 1e-12 * (qb.abs() + qc.abs()).max(1e-300) {
            if qb != 0.0 {
                roots[0] = -qc / qb;
            }
        } else {
            let disc = qb * qb - 4.0 * qa * qc;
            if disc > 0.0 {
                let s = disc.sqrt();
                let q = -0.5 * (qb + if qb < 0.0 { -s } else { s });
                roots = [q / qa, if q != 0.0 { qc / q } else { f64::NAN }];
            }
        }
        for t in roots {
            // Next to a knot that can go, even an extremum at the very end
            // counts: the knot belongs there, and `merge` moves it.
            let (lo_t, hi_t) = (
                if fixed.0 { EXTREMUM_END_T } else { EXTREMUM_NEAR_T },
                1.0 - if fixed.1 { EXTREMUM_END_T } else { EXTREMUM_NEAR_T },
            );
            if t > lo_t && t < hi_t {
                let at = c.eval(t);
                let v = |p: Point| if x_axis { p.x } else { p.y };
                let (lo, hi) = (v(c.p[0]).min(v(c.p[3])), v(c.p[0]).max(v(c.p[3])));
                let slight = v(at) <= hi + OVERSHOOT && v(at) >= lo - OVERSHOOT;
                let (end, is_fixed) = if t < 0.5 { (c.p[0], fixed.0) } else { (c.p[3], fixed.1) };
                if !(slight && is_fixed && at.distance(end) < CLOSE) {
                    out.push((t, x_axis));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
    out
}

// ---------------------------------------------------------------------------
// Output.

/// Build the path. `None` when the nodes do not make a usable outline.
pub(super) fn assemble(nodes: &[Node]) -> Option<BezPath> {
    let start = nodes.first()?.knot.pos;
    let mut els = vec![PathEl::MoveTo(start)];
    let mut cur = start;
    let mut cubics = 0;
    for (k, node) in nodes.iter().enumerate() {
        let p = nodes[(k + 1) % nodes.len()].knot.pos;
        match node.shape {
            Shape::Line => {
                if p.distance(cur) < 1e-6 {
                    continue;
                }
                els.push(PathEl::LineTo(p));
            }
            Shape::Cubic(c1, c2) => {
                if p.distance(cur) < 1e-6 && c1.distance(cur) < 1e-6 && c2.distance(cur) < 1e-6 {
                    continue;
                }
                els.push(PathEl::CurveTo(c1, c2, p));
                cubics += 1;
            }
        }
        cur = p;
    }
    // A final line back to the start is what ClosePath draws.
    let sides = els.len() - 1;
    if let Some(PathEl::LineTo(_)) = els.last() {
        els.pop();
    }
    if sides < 3 && cubics == 0 {
        return None;
    }
    els.push(PathEl::ClosePath);
    let path = BezPath::from_vec(els);
    path.is_finite().then_some(path)
}
