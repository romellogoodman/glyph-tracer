//! A signed-area rasteriser over a small window of the image.
//!
//! The same accumulation as `crate::raster`, with two differences that make
//! it cheap to ask "what does coverage become if this node moves": edges may
//! be added with a negative sign, so a stretch of outline can be taken out
//! and its replacement put in, and only the cells an edge touched are
//! visited when the window is read back. Replacing a chain of segments by
//! another chain with the same two ends changes coverage only between the
//! two, so the read-back is a few pixels per row however large the glyph is.

use kurbo::Point;

/// Flattening tolerance for cubics, in pixels.
const FLATTEN_TOLERANCE: f64 = 0.02;

/// One segment of an outline, in image coordinates.
#[derive(Clone, Copy, Debug)]
pub(super) enum Seg {
    Line(Point, Point),
    Cubic(Point, Point, Point, Point),
}

impl Seg {
    /// Bounding box of the control points: (x0, y0, x1, y1).
    pub(super) fn bounds(&self) -> (f64, f64, f64, f64) {
        let pts: &[Point] = match self {
            Seg::Line(a, b) => &[*a, *b],
            Seg::Cubic(a, b, c, d) => &[*a, *b, *c, *d],
        };
        let mut r = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in pts {
            r = (r.0.min(p.x), r.1.min(p.y), r.2.max(p.x), r.3.max(p.y));
        }
        r
    }
}

/// A raw accumulation cell: (row, column, value), before the prefix sum.
pub(super) type RawCell = (u32, u32, f64);

pub(super) struct Window {
    /// Image pixel of the window's top-left cell.
    pub x0: i64,
    pub y0: i64,
    pub w: usize,
    pub h: usize,
    /// Cells per row: `w` pixels plus two spill cells on the right.
    stride: usize,
    cells: Vec<f64>,
    /// Touched cells of each row, `lo[r]..hi[r]`; empty when `lo >= hi`.
    lo: Vec<u32>,
    hi: Vec<u32>,
    /// Touched rows, `row_lo..row_hi`.
    row_lo: usize,
    row_hi: usize,
}

impl Window {
    pub(super) fn new() -> Self {
        Window { x0: 0, y0: 0, w: 0, h: 0, stride: 2, cells: Vec::new(), lo: Vec::new(), hi: Vec::new(), row_lo: 0, row_hi: 0 }
    }

    /// Place the window on image pixels `x0..x0 + w`, `y0..y0 + h`. The
    /// window must be empty (every read-back leaves it so).
    pub(super) fn place(&mut self, x0: i64, y0: i64, w: usize, h: usize) {
        self.x0 = x0;
        self.y0 = y0;
        self.w = w;
        self.h = h;
        self.stride = w + 2;
        if self.cells.len() < self.stride * h {
            self.cells.resize(self.stride * h, 0.0);
        }
        if self.lo.len() < h {
            self.lo.resize(h, u32::MAX);
            self.hi.resize(h, 0);
        }
        self.row_lo = usize::MAX;
        self.row_hi = 0;
    }

    /// Give the window's memory back. The window must be empty; the next
    /// `place` takes what it needs.
    pub(super) fn release(&mut self) {
        (self.cells, self.lo, self.hi) = (Vec::new(), Vec::new(), Vec::new());
    }

    #[inline]
    fn touch(&mut self, row: usize, c0: usize, c1: usize) {
        if self.lo[row] >= self.hi[row] {
            self.lo[row] = c0 as u32;
            self.hi[row] = c1 as u32;
            self.row_lo = self.row_lo.min(row);
            self.row_hi = self.row_hi.max(row + 1);
        } else {
            self.lo[row] = self.lo[row].min(c0 as u32);
            self.hi[row] = self.hi[row].max(c1 as u32);
        }
    }

    /// Add a segment, `sign` times.
    pub(super) fn seg(&mut self, seg: &Seg, sign: f64) {
        match *seg {
            Seg::Line(a, b) => self.line(a, b, sign),
            Seg::Cubic(p0, p1, p2, p3) => {
                let d1 = (p0.to_vec2() - 2.0 * p1.to_vec2() + p2.to_vec2()).hypot();
                let d2 = (p1.to_vec2() - 2.0 * p2.to_vec2() + p3.to_vec2()).hypot();
                let n = (0.75 * d1.max(d2) / FLATTEN_TOLERANCE).sqrt().ceil().clamp(1.0, 200.0) as usize;
                let mut last = p0;
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let s = 1.0 - t;
                    let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
                    let p = if k == n {
                        p3
                    } else {
                        Point::new(
                            b0 * p0.x + b1 * p1.x + b2 * p2.x + b3 * p3.x,
                            b0 * p0.y + b1 * p1.y + b2 * p2.y + b3 * p3.y,
                        )
                    };
                    self.line(last, p, sign);
                    last = p;
                }
            }
        }
    }

    /// Add raw cells saved by `take_raw`, `sign` times.
    pub(super) fn add_raw(&mut self, raw: &[RawCell], sign: f64) {
        for &(r, c, v) in raw {
            let (r, c) = (r as usize, c as usize);
            self.cells[r * self.stride + c] += sign * v;
            self.touch(r, c, c + 1);
        }
    }

    /// Move the window's raw contents into `out` and leave it empty.
    pub(super) fn take_raw(&mut self, out: &mut Vec<RawCell>) {
        out.clear();
        for r in self.row_lo..self.row_hi.max(self.row_lo) {
            let (lo, hi) = (self.lo[r] as usize, self.hi[r] as usize);
            for c in lo..hi.max(lo) {
                let cell = &mut self.cells[r * self.stride + c];
                if *cell != 0.0 {
                    out.push((r as u32, c as u32, *cell));
                    *cell = 0.0;
                }
            }
            self.lo[r] = u32::MAX;
            self.hi[r] = 0;
        }
        self.row_lo = usize::MAX;
        self.row_hi = 0;
    }

    /// Read the window back as signed coverage (the running sum along each
    /// row), calling `f(image index, value)` for every pixel where it is not
    /// zero, and leave the window empty. `image_width` turns a window pixel
    /// into an index of the row-major image.
    pub(super) fn drain(&mut self, image_width: usize, mut f: impl FnMut(usize, f64)) {
        for r in self.row_lo..self.row_hi.max(self.row_lo) {
            let (lo, hi) = (self.lo[r] as usize, self.hi[r] as usize);
            let base = (self.y0 as usize + r) * image_width + self.x0 as usize;
            let mut run = 0.0;
            for c in lo..hi.max(lo) {
                let cell = &mut self.cells[r * self.stride + c];
                run += *cell;
                *cell = 0.0;
                if c < self.w && run.abs() > 1e-9 {
                    f(base + c, run);
                }
            }
            self.lo[r] = u32::MAX;
            self.hi[r] = 0;
        }
        self.row_lo = usize::MAX;
        self.row_hi = 0;
    }

    /// Add one edge, clipped to the window: what lies above or below is
    /// dropped, what lies right of it too, and what lies left of it is moved
    /// onto the window's left side, where it covers the same pixels.
    fn line(&mut self, a: Point, b: Point, sign: f64) {
        if a.y == b.y || !(a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite()) {
            return;
        }
        let off = kurbo::Vec2::new(self.x0 as f64, self.y0 as f64);
        let (a, b) = (a - off, b - off);
        let (dir, mut p0, mut p1) = if a.y < b.y { (sign, a, b) } else { (-sign, b, a) };
        let (w, h) = (self.w as f64, self.h as f64);
        if p1.y <= 0.0 || p0.y >= h {
            return;
        }
        let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
        if p0.y < 0.0 {
            p0 = Point::new(p0.x - dxdy * p0.y, 0.0);
        }
        if p1.y > h {
            p1 = Point::new(p1.x + dxdy * (h - p1.y), h);
        }
        if p0.x >= 0.0 && p0.x <= w && p1.x >= 0.0 && p1.x <= w {
            self.clipped(dir, p0, p1);
            return;
        }
        // Split where the edge crosses the left and right sides.
        let mut ys = [p0.y, p1.y, p1.y, p1.y];
        let mut n = 1;
        if dxdy != 0.0 {
            let mut cuts = [p0.y + (0.0 - p0.x) / dxdy, p0.y + (w - p0.x) / dxdy];
            if cuts[0] > cuts[1] {
                cuts.swap(0, 1);
            }
            for c in cuts {
                if c > p0.y && c < p1.y {
                    ys[n] = c;
                    n += 1;
                }
            }
        }
        ys[n] = p1.y;
        let x_at = |y: f64| p0.x + dxdy * (y - p0.y);
        for i in 0..n {
            let (ya, yb) = (ys[i], ys[i + 1]);
            if yb <= ya {
                continue;
            }
            let xm = x_at(0.5 * (ya + yb));
            if xm >= w {
                continue;
            }
            if xm <= 0.0 {
                self.clipped(dir, Point::new(0.0, ya), Point::new(0.0, yb));
            } else {
                let qa = Point::new(x_at(ya).clamp(0.0, w), ya);
                let qb = Point::new(x_at(yb).clamp(0.0, w), yb);
                self.clipped(dir, qa, qb);
            }
        }
    }

    /// Accumulate an edge that lies inside the window and runs downwards.
    fn clipped(&mut self, dir: f64, p0: Point, p1: Point) {
        let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
        let mut x = p0.x;
        let y_first = p0.y.floor() as usize;
        let y_end = (p1.y.ceil() as usize).min(self.h);
        for y in y_first..y_end {
            let row = y * self.stride;
            let dy = ((y + 1) as f64).min(p1.y) - (y as f64).max(p0.y);
            let x_next = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let x0_floor = x0.floor();
            let x0i = x0_floor as usize;
            let x1_ceil = x1.ceil();
            let x1i = x1_ceil as usize;
            if x1i <= x0i + 1 {
                // The edge stays inside one pixel column on this row.
                let xmf = 0.5 * (x + x_next) - x0_floor;
                self.cells[row + x0i] += d - d * xmf;
                self.cells[row + x0i + 1] += d * xmf;
                self.touch(y, x0i, x0i + 2);
            } else {
                let s = 1.0 / (x1 - x0);
                let x0f = x0 - x0_floor;
                let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
                let x1f = x1 - x1_ceil + 1.0;
                let am = 0.5 * s * x1f * x1f;
                self.cells[row + x0i] += d * a0;
                if x1i == x0i + 2 {
                    self.cells[row + x0i + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - x0f);
                    self.cells[row + x0i + 1] += d * (a1 - a0);
                    for xi in x0i + 2..x1i - 1 {
                        self.cells[row + xi] += d * s;
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f64 * s;
                    self.cells[row + x1i - 1] += d * (1.0 - a2 - am);
                }
                self.cells[row + x1i] += d * am;
                self.touch(y, x0i, x1i + 1);
            }
            x = x_next;
        }
    }
}
