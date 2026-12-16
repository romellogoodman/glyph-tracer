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
    /// Where to start looking for an arc length in `s`: entry `k` is the
    /// number of entries of `s` at or below `k / per`. Arc length runs nearly
    /// evenly along a contour, so the answer is a step or two from there.
    hint: Vec<u32>,
    per: f64,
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
        // About one entry of `hint` per vertex.
        let total = s[s.len() - 1];
        let per = if total > 0.0 && (s.len() as f64 / total).is_finite() { s.len() as f64 / total } else { 0.0 };
        let mut hint = Vec::with_capacity(s.len() + 2);
        let mut i = 0;
        for k in 0..s.len() + 2 {
            let reach = k as f64 / per;
            while i < s.len() && s[i] <= reach {
                i += 1;
            }
            hint.push(i as u32);
        }
        Ring { n, len, p, s, origin, sums, hint, per }
    }

    /// How many entries of `s` are at or below `s` (`strict`: below it).
    /// What `partition_point` gives, found from the hint instead of by
    /// bisection: the hint may be off either way, and both loops put it right.
    #[inline]
    fn count(&self, s: f64, strict: bool) -> usize {
        let before = |v: f64| if strict { v < s } else { v <= s };
        // (A negative or NaN `s` becomes entry 0; one past the end, the last.)
        let k = ((s * self.per) as usize).min(self.hint.len() - 1);
        let mut i = self.hint[k] as usize;
        while i > 0 && !before(self.s[i - 1]) {
            i -= 1;
        }
        while i < self.s.len() && before(self.s[i]) {
            i += 1;
        }
        i
    }

    /// The point at arc length `s` (see `point_at`, which this is).
    pub(super) fn at(&self, s: f64) -> Point {
        let last = self.p.len() - 1;
        if s <= 0.0 {
            return self.p[0];
        }
        if s >= self.s[last] {
            return self.p[last];
        }
        let i = self.count(s, false).clamp(1, last);
        let span = self.s[i] - self.s[i - 1];
        if span <= 0.0 {
            return self.p[i];
        }
        self.p[i - 1].lerp(self.p[i], (s - self.s[i - 1]) / span)
    }

    /// First index whose arc length is >= `s`.
    pub(super) fn idx_ge(&self, s: f64) -> usize {
        self.count(s, true).min(self.s.len() - 1)
    }

    /// Last index whose arc length is <= `s`.
    pub(super) fn idx_le(&self, s: f64) -> usize {
        self.count(s, false).saturating_sub(1)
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
///
/// The grid is dense over the glyph's bounding box: `first[cell]..first[cell + 1]`
/// are the cell's vertices in `items`, rows of cells one after another, so a
/// row of a query's window is one slice.
pub(super) struct Neighbours {
    cell: f64,
    /// The cell column and row (as `floor(coordinate / cell)`) of the grid's corner.
    x0: f64,
    y0: f64,
    nx: usize,
    ny: usize,
    first: Vec<u32>,
    items: Vec<Item>,
    /// Where each contour's vertices are in `at`.
    base: Vec<usize>,
    /// Every vertex's place in `items`.
    at: Vec<u32>,
    /// Each contour's perimeter.
    len: Vec<f64>,
}

/// A vertex in the grid: where it is, whose it is, and the arc length up to it.
#[derive(Clone, Copy)]
struct Item {
    p: Point,
    cum: f64,
    contour: u32,
}

/// The grid has about this many cells at most; a glyph too large for that
/// at 4 px a cell gets larger cells. The answers do not depend on the cell.
const GRID_CELLS: f64 = 262144.0;

impl Neighbours {
    pub(super) fn new(contours: &[Vec<Point>]) -> Neighbours {
        let total: usize = contours.iter().map(|c| c.len()).sum();
        assert!(total < u32::MAX as usize, "too many vertices");
        let (mut lo, mut hi) = (Point::new(f64::MAX, f64::MAX), Point::new(f64::MIN, f64::MIN));
        for p in contours.iter().flatten() {
            lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        if total == 0 {
            (lo, hi) = (Point::ZERO, Point::ZERO);
        }
        let mut cell = 4.0;
        let (x0, y0, nx, ny) = loop {
            let (x0, y0) = ((lo.x / cell).floor(), (lo.y / cell).floor());
            let (nx, ny) = ((hi.x / cell).floor() - x0 + 1.0, (hi.y / cell).floor() - y0 + 1.0);
            // (Coordinates no grid can hold apart end in one cell: the
            // cell grows until it is infinite.)
            if nx * ny <= GRID_CELLS.max(4.0 * total as f64) {
                break (x0, y0, (nx as usize).max(1), (ny as usize).max(1));
            }
            cell *= 2.0;
        };
        let mut grid = Neighbours {
            cell,
            x0,
            y0,
            nx,
            ny,
            first: vec![0; nx * ny + 1],
            items: Vec::new(),
            base: Vec::with_capacity(contours.len()),
            at: vec![0; total],
            len: Vec::with_capacity(contours.len()),
        };
        // Count, then place: `first[cell + 1]` is the cell's count, then its
        // start, then (as each vertex is placed) its end.
        for p in contours.iter().flatten() {
            let cell = grid.cell_of(*p);
            grid.first[cell + 1] += 1;
        }
        let mut sum = 0;
        for f in grid.first.iter_mut().skip(1) {
            let count = *f;
            *f = sum;
            sum += count;
        }
        grid.items = vec![Item { p: Point::ZERO, cum: 0.0, contour: 0 }; total];
        let mut v = 0;
        for (c, pts) in contours.iter().enumerate() {
            grid.base.push(v);
            let mut s = 0.0;
            for (i, p) in pts.iter().enumerate() {
                if i > 0 {
                    s += p.distance(pts[i - 1]);
                }
                let cell = grid.cell_of(*p);
                let slot = grid.first[cell + 1];
                grid.first[cell + 1] += 1;
                grid.items[slot as usize] = Item { p: *p, cum: s, contour: c as u32 };
                grid.at[v] = slot;
                v += 1;
            }
            let closing = match (pts.first(), pts.last()) {
                (Some(a), Some(b)) => a.distance(*b),
                _ => 0.0,
            };
            grid.len.push(s + closing);
        }
        grid
    }

    /// The column and row of the cell `p` is in, kept inside the grid.
    fn column_row(&self, p: Point) -> (usize, usize) {
        let gx = ((p.x / self.cell).floor() - self.x0).clamp(0.0, (self.nx - 1) as f64);
        let gy = ((p.y / self.cell).floor() - self.y0).clamp(0.0, (self.ny - 1) as f64);
        (gx as usize, gy as usize)
    }

    fn cell_of(&self, p: Point) -> usize {
        let (gx, gy) = self.column_row(p);
        gy * self.nx + gx
    }

    /// Distance from vertex `i` of contour `id` to the nearest vertex that is
    /// across from it rather than along from it: on another contour, or on
    /// this one but more than twice as far away along the edge as in a
    /// straight line. `limit` when there is none within `limit`.
    pub(super) fn across(&self, id: usize, i: usize, limit: f64) -> f64 {
        let me = self.items[self.at[self.base[id] + i] as usize];
        let p = me.p;
        // The window of cells that can hold a vertex within `limit`, cut to
        // the grid: however large the limit, no more than the grid is read.
        let (cx, cy) = self.column_row(p);
        let reach = (limit / self.cell).ceil();
        let reach = if reach >= 0.0 && reach < (self.nx + self.ny) as f64 { reach as usize } else { self.nx + self.ny };
        let (gx0, gx1) = (cx.saturating_sub(reach), (cx + reach).min(self.nx - 1));
        let (gy0, gy1) = (cy.saturating_sub(reach), (cy + reach).min(self.ny - 1));
        let mut best = limit;
        // Anything further than `best` is of no interest, and its squared
        // distance says so without the cost of an exact one. The margin is
        // far wider than the rounding of either.
        let mut far = best * best * (1.0 + 1e-9);
        for gy in gy0..=gy1 {
            let row = gy * self.nx;
            let (from, to) = (self.first[row + gx0] as usize, self.first[row + gx1 + 1] as usize);
            for it in &self.items[from..to] {
                let v = p - it.p;
                let d2 = v.x * v.x + v.y * v.y;
                if d2 > far {
                    continue;
                }
                if it.contour as usize == id {
                    let along = (it.cum - me.cum).abs();
                    let along = along.min(self.len[id] - along);
                    // Along from it, by the same margin.
                    if d2.is_finite() && along <= (2.0 * d2.sqrt() + 1.0) * (1.0 - 1e-9) {
                        continue;
                    }
                    let d = p.distance(it.p);
                    if d >= best || along <= 2.0 * d + 1.0 {
                        continue;
                    }
                    best = d;
                } else {
                    let d = p.distance(it.p);
                    if d >= best {
                        continue;
                    }
                    best = d;
                }
                far = best * best * (1.0 + 1e-9);
            }
        }
        best
    }
}
