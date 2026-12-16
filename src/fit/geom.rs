//! Geometry the fitter is built on: small helpers, the polyline as a ring,
//! least-squares lines.

use kurbo::{BezPath, PathEl, Point, Vec2};

/// Drop non-finite points and consecutive duplicates (including last == first).
pub(super) fn clean(polyline: &[Point]) -> Vec<Point> {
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
pub(super) fn polygon(pts: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    let Some(&first) = pts.first() else { return path };
    path.push(PathEl::MoveTo(first));
    for &p in &pts[1..] {
        path.push(PathEl::LineTo(p));
    }
    path.push(PathEl::ClosePath);
    path
}

pub(super) fn unit(v: Vec2) -> Option<Vec2> {
    let l = v.hypot();
    (l > 1e-12 && l.is_finite()).then(|| v / l)
}

/// Cumulative arc length of an open polyline; `out[i]` is the length up to `pts[i]`.
pub(super) fn cumulative(pts: &[Point]) -> Vec<f64> {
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
pub(super) fn point_at(pts: &[Point], cum: &[f64], s: f64) -> Point {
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
pub(super) fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N], k: usize) -> Option<[f64; N]> {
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
pub(super) struct Ring {
    pub(super) n: usize,
    /// Perimeter.
    pub(super) len: f64,
    pub(super) p: Vec<Point>,
    /// Arc length up to each entry of `p`.
    pub(super) s: Vec<f64>,
    /// Prefix sums of x, y, xx, xy, yy (relative to `origin`), for O(1) line fits.
    pub(super) origin: Point,
    pub(super) sums: Vec<[f64; 5]>,
}

impl Ring {
    pub(super) fn new(pts: &[Point]) -> Ring {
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

    pub(super) fn at(&self, s: f64) -> Point {
        point_at(&self.p, &self.s, s)
    }

    /// First index whose arc length is >= `s`.
    pub(super) fn idx_ge(&self, s: f64) -> usize {
        self.s.partition_point(|&v| v < s).min(self.s.len() - 1)
    }

    /// Last index whose arc length is <= `s`.
    pub(super) fn idx_le(&self, s: f64) -> usize {
        self.s.partition_point(|&v| v <= s).saturating_sub(1)
    }

    /// Turn, in degrees, between the chord over the `w` of arc before `s` and
    /// the chord over the `w` after it.
    pub(super) fn turn_at(&self, s: f64, w: f64) -> f64 {
        let (a, b, c) = (self.at(s - w), self.at(s), self.at(s + w));
        let (u, v) = (b - a, c - b);
        if u.hypot2() < 1e-18 || v.hypot2() < 1e-18 {
            return 0.0;
        }
        u.cross(v).atan2(u.dot(v)).abs().to_degrees()
    }

    /// Total-least-squares line through vertices `i..=j`, pointing the way the
    /// polyline travels.
    pub(super) fn tls(&self, i: usize, j: usize) -> Option<LineFit> {
        self.tls_skipping(i, j, None)
    }

    /// The same, leaving out the vertices `skip.0..=skip.1` (which must lie
    /// strictly inside the range).
    pub(super) fn tls_skipping(&self, i: usize, j: usize, skip: Option<(usize, usize)>) -> Option<LineFit> {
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
pub(super) struct LineFit {
    pub(super) c: Point,
    pub(super) d: Vec2,
}

impl LineFit {
    /// Signed distance of `p` from the line.
    pub(super) fn offset(&self, p: Point) -> f64 {
        self.d.cross(p - self.c)
    }

    pub(super) fn project(&self, p: Point) -> Point {
        self.c + self.d * self.d.dot(p - self.c)
    }

    pub(super) fn intersect(&self, other: &LineFit) -> Option<Point> {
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
// The glyph's other edges.

/// All the vertices of a glyph's contours in a grid, to ask how far it is
/// from a vertex to the nearest edge *across* a stroke or a counter.
pub(super) struct Neighbours {
    cell: f64,
    grid: std::collections::HashMap<(i64, i64), Vec<(u32, u32)>>,
    pts: Vec<Vec<Point>>,
    /// Arc length up to each vertex, and each contour's perimeter.
    cum: Vec<Vec<f64>>,
    len: Vec<f64>,
}

impl Neighbours {
    pub(super) fn new(contours: &[Vec<Point>]) -> Neighbours {
        let cell = 4.0;
        let mut grid: std::collections::HashMap<(i64, i64), Vec<(u32, u32)>> = Default::default();
        let (mut cums, mut lens) = (Vec::new(), Vec::new());
        for (c, pts) in contours.iter().enumerate() {
            for (i, p) in pts.iter().enumerate() {
                let key = ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64);
                grid.entry(key).or_default().push((c as u32, i as u32));
            }
            let cum = cumulative(pts);
            let closing = match (pts.first(), pts.last()) {
                (Some(a), Some(b)) => a.distance(*b),
                _ => 0.0,
            };
            lens.push(cum.last().copied().unwrap_or(0.0) + closing);
            cums.push(cum);
        }
        Neighbours { cell, grid, pts: contours.to_vec(), cum: cums, len: lens }
    }

    /// Distance from vertex `i` of contour `id` to the nearest vertex that is
    /// across from it rather than along from it: on another contour, or on
    /// this one but more than twice as far away along the edge as in a
    /// straight line. `limit` when there is none within `limit`.
    pub(super) fn across(&self, id: usize, i: usize, limit: f64) -> f64 {
        let p = self.pts[id][i];
        let reach = (limit / self.cell).ceil() as i64;
        let (cx, cy) = ((p.x / self.cell).floor() as i64, (p.y / self.cell).floor() as i64);
        let mut best = limit;
        for gy in cy - reach..=cy + reach {
            for gx in cx - reach..=cx + reach {
                let Some(list) = self.grid.get(&(gx, gy)) else { continue };
                for &(c, j) in list {
                    let (c, j) = (c as usize, j as usize);
                    let d = p.distance(self.pts[c][j]);
                    if d >= best {
                        continue;
                    }
                    if c == id {
                        let along = (self.cum[c][j] - self.cum[c][i]).abs();
                        let along = along.min(self.len[c] - along);
                        if along <= 2.0 * d + 1.0 {
                            continue;
                        }
                    }
                    best = d;
                }
            }
        }
        best
    }
}
