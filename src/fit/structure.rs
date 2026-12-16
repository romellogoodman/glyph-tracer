//! Structure: where the corners are and which stretches are straight.

use super::geom::*;
use super::Fitter;
use kurbo::{Point, Vec2};

/// A straight stretch inside a smooth run must be at least this fraction of
/// the contour's larger dimension (and at least `min_line_length`).
pub(super) const LINE_MIN_FRACTION: f64 = 0.12;
/// Largest bow (sagitta of the residuals), as a fraction of `line_tolerance`,
/// a straight stretch may have.
pub(super) const BOW_FRACTION: f64 = 0.6;
/// Bows are only held against a stretch when they mean a radius of less than
/// this many times the contour's larger dimension.
pub(super) const FLAT_RADIUS: f64 = 3.0;
/// Seed lengths tried for a straight stretch starting at a corner, in units
/// of the minimum length.
pub(super) const CORNER_SEEDS: [f64; 3] = [1.0, 1.4, 2.0];
/// A free line end is certainly on the line where the mean offset over a
/// window is below this fraction of `line_tolerance`.
pub(super) const TRIM_FRACTION: f64 = 0.35;
/// Straight stretches that follow one another within this many degrees are a
/// chain: pieces of a flat curve, not lines.
pub(super) const FLAT_CURVE_ANGLE: f64 = 12.0;
/// A stretch in a chain is dropped when a neighbour in the chain is at least
/// this fraction of its length.
pub(super) const CHAIN_RIVAL: f64 = 0.4;
/// A corner must exceed the mean turn one window before and after it by this
/// fraction of its own turn.
pub(super) const CORNER_PROMINENCE: f64 = 0.5;

#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    Curve,
    Line(LineFit),
}

/// A stretch of the ring between two knots, which sit at vertices `i0` and `i1`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Piece {
    pub(super) i0: usize,
    pub(super) i1: usize,
    pub(super) kind: Kind,
}

impl Piece {
    pub(super) fn line(&self) -> Option<LineFit> {
        match self.kind {
            Kind::Line(lf) => Some(lf),
            Kind::Curve => None,
        }
    }
}

impl Fitter<'_> {
    /// Corner vertices (ascending), and the vertex with the largest turn.
    pub(super) fn find_corners(&self) -> (Vec<usize>, usize) {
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
            // A stroke end narrower than the window turns right round within
            // it: round or blunt, there is no telling, and no corner.
            if t >= self.opts.corner_angle && t - around >= CORNER_PROMINENCE * t && t < 150.0 {
                corners.push(apex % n);
            }
        }
        corners.sort_unstable();
        corners.dedup();
        (corners, seam)
    }

    /// Cut the run from vertex `a` to vertex `b` into lines and curves.
    /// `ca`/`cb` say whether the run's ends are corners.
    pub(super) fn classify_run(&self, a: usize, b: usize, ca: bool, cb: bool) -> Vec<Piece> {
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
    pub(super) fn short_line(&self, a: usize, b: usize) -> Option<LineFit> {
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
        let stray = self.opts.tolerance.max(tol);
        let ok = mid.iter().all(|&i| lf.offset(r.p[i]).abs() <= tol)
            && (a + 1..b).all(|i| lf.offset(r.p[i]).abs() <= stray);
        ok.then_some(lf)
    }

    /// The least-squares line through vertices `i..=j`, if they stay within
    /// `line_tolerance` of it and are bowed by less than `bow_limit`. The
    /// vertices `skip.0..=skip.1` are left out of both the fit and the test.
    pub(super) fn check_line(&self, i: usize, j: usize, skip: Option<(usize, usize)>, bow_limit: f64) -> Option<LineFit> {
        let r = &self.ring;
        let lf = r.tls_skipping(i, j, skip)?;
        let tol = self.opts.line_tolerance;
        // Bow: mean offset of the middle third against the outer thirds. For
        // an arc with sagitta h that difference is 4h/9.
        let t0 = lf.d.dot(r.p[i] - lf.c);
        let t1 = lf.d.dot(r.p[j] - lf.c);
        let (ta, tb) = (t0 + (t1 - t0) / 3.0, t0 + 2.0 * (t1 - t0) / 3.0);
        let (mut mid, mut nmid, mut out, mut nout) = (0.0, 0usize, 0.0, 0usize);
        // A lone vertex may stray as far as the fitting tolerance (a speck of
        // ink, a noisy pixel); two in a row, or more than a few in all, may not.
        let stray = self.opts.tolerance.max(tol);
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
            if strayed && (last_strayed || e.abs() > stray) {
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
    pub(super) fn one_flat_arc(&self, i: usize, j: usize, limit: f64) -> bool {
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

    pub(super) fn straight(&self, i: usize, j: usize) -> bool {
        self.check_line(i, j, None, BOW_FRACTION * self.opts.line_tolerance).is_some()
    }

    /// Extend a straight stretch `i..=j` to the right, no further than `limit`.
    pub(super) fn grow_right(&self, i: usize, j: usize, limit: usize) -> usize {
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
    pub(super) fn grow_left(&self, i: usize, j: usize, limit: usize) -> usize {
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
    pub(super) fn grow(&self, i: usize, j: usize, floor: usize, ceil: usize) -> (usize, usize) {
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
    pub(super) fn trim_end(&self, i: usize, j: usize, lf: &LineFit, front: bool, bound: usize) -> usize {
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
    pub(super) fn find_lines(&self, a: usize, b: usize, lo: usize, hi: usize, ca: bool, cb: bool) -> Vec<Piece> {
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
}
