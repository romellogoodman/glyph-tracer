//! Exact-area coverage rendering of an outline.
//!
//! A signed-area accumulation rasterizer: curves are flattened to lines, each
//! line adds its signed area and cover to the cells it crosses, and a prefix
//! sum along every row turns that into per-pixel coverage. The result is the
//! exact area of the flattened polygon inside each pixel square, not a
//! supersampled estimate.

use kurbo::{BezPath, PathEl, Point};

/// Flattening tolerance in pixels. A disc of radius 20 loses under 0.1% of
/// its area at this setting.
const FLATTEN_TOLERANCE: f64 = 0.01;

/// Render `path` (image coordinates, nonzero fill rule) to a `width * height`
/// row-major buffer. Each value is the fraction of that pixel's square
/// covered by the outline, 0..=1.
///
/// The accumulated winding is taken in absolute value and clamped to 1, so
/// the outline's overall orientation does not matter, and outer and hole
/// contours only have to wind opposite to each other. Open subpaths are
/// closed with a straight line. Parts of the outline outside the image are
/// clipped.
pub fn coverage(path: &BezPath, width: usize, height: usize) -> Vec<f32> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut acc = Accumulator::new(width, height);
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    let mut open = false;
    kurbo::flatten(path.elements().iter().copied(), FLATTEN_TOLERANCE, |el| match el {
        PathEl::MoveTo(p) => {
            if open {
                acc.line(last, start);
            }
            start = p;
            last = p;
            open = true;
        }
        PathEl::LineTo(p) => {
            acc.line(last, p);
            last = p;
        }
        PathEl::ClosePath => {
            acc.line(last, start);
            last = start;
            open = false;
        }
        // flatten only emits the three above
        PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
    });
    if open {
        acc.line(last, start);
    }
    acc.finish()
}

struct Accumulator {
    width: usize,
    height: usize,
    /// Cells per row: `width` pixels plus two spill cells on the right.
    stride: usize,
    cells: Vec<f64>,
}

impl Accumulator {
    fn new(width: usize, height: usize) -> Self {
        let stride = width + 2;
        Accumulator { width, height, stride, cells: vec![0.0; stride * height] }
    }

    /// Add one edge, clipping it to the image first. What lies above or
    /// below the image is dropped, what lies right of it too (it covers
    /// nothing inside), and what lies left of it is moved onto x = 0, where it
    /// covers the same pixels.
    fn line(&mut self, a: Point, b: Point) {
        if a.y == b.y || !(a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite()) {
            return;
        }
        let (dir, mut p0, mut p1) = if a.y < b.y { (1.0, a, b) } else { (-1.0, b, a) };
        let (w, h) = (self.width as f64, self.height as f64);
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
        // Split where the edge crosses the left and right borders.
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

    /// Accumulate an edge that lies inside [0, width] x [0, height] and runs
    /// downwards (p0.y < p1.y); `dir` carries its original direction.
    fn clipped(&mut self, dir: f64, p0: Point, p1: Point) {
        let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
        let mut x = p0.x;
        let y_first = p0.y.floor() as usize;
        let y_end = (p1.y.ceil() as usize).min(self.height);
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
            }
            x = x_next;
        }
    }

    fn finish(self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.width * self.height);
        for row in self.cells.chunks_exact(self.stride) {
            let mut sum = 0.0;
            for v in &row[..self.width] {
                sum += v;
                out.push(sum.abs().min(1.0) as f32);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Circle, Rect, Shape};

    fn total(c: &[f32]) -> f64 {
        c.iter().map(|&v| v as f64).sum()
    }

    fn overlap(lo: f64, hi: f64, cell: usize) -> f64 {
        (hi.min(cell as f64 + 1.0) - lo.max(cell as f64)).max(0.0)
    }

    #[test]
    fn rect_at_fractional_coordinates_is_exact() {
        let r = Rect::new(1.25, 2.5, 4.75, 5.25);
        for path in [r.to_path(0.01), r.to_path(0.01).reverse_subpaths()] {
            let c = coverage(&path, 7, 8);
            for y in 0..8 {
                for x in 0..7 {
                    let want = overlap(r.x0, r.x1, x) * overlap(r.y0, r.y1, y);
                    let got = c[y * 7 + x] as f64;
                    assert!((got - want).abs() < 1e-6, "pixel ({x},{y}): got {got}, want {want}");
                }
            }
        }
    }

    #[test]
    fn triangle_with_a_slanted_edge_is_exact() {
        // Right triangle (0,0) (4,0) (0,4): the hypotenuse x + y = 4 cuts the
        // anti-diagonal pixels exactly in half.
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((4.0, 0.0));
        p.line_to((0.0, 4.0));
        p.close_path();
        let c = coverage(&p, 4, 4);
        for y in 0..4 {
            for x in 0..4 {
                let want = if x + y < 3 { 1.0 } else if x + y == 3 { 0.5 } else { 0.0 };
                assert!((c[y * 4 + x] - want).abs() < 1e-6, "pixel ({x},{y}) = {}", c[y * 4 + x]);
            }
        }
    }

    #[test]
    fn shallow_edge_spanning_many_columns() {
        // Triangle (0,0) (10,0) (10,1): area 5, all in row 0.
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((10.0, 0.0));
        p.line_to((10.0, 1.0));
        p.close_path();
        let c = coverage(&p, 10, 2);
        for x in 0..10 {
            let want = (x as f32 + 0.5) / 10.0;
            assert!((c[x] - want).abs() < 1e-6, "column {x} = {}", c[x]);
            assert_eq!(c[10 + x], 0.0);
        }
    }

    #[test]
    fn disc_area() {
        let (r, n) = (20.0, 48);
        let circle = Circle::new((24.3, 23.6), r).to_path(1e-4);
        let want = std::f64::consts::PI * r * r;
        for path in [circle.clone(), circle.reverse_subpaths()] {
            let c = coverage(&path, n, n);
            let got = total(&c);
            assert!((got - want).abs() / want < 1e-3, "disc area {got}, want {want}");
            assert!(c.iter().all(|&v| (0.0..=1.0).contains(&v)));
            assert_eq!(c[24 * n + 24], 1.0);
            assert_eq!(c[0], 0.0);
        }
    }

    fn ring(outer: f64, inner: f64) -> BezPath {
        let mut p = Circle::new((30.0, 30.0), outer).to_path(1e-4);
        for el in Circle::new((30.0, 30.0), inner).to_path(1e-4).reverse_subpaths().elements() {
            p.push(*el);
        }
        p
    }

    #[test]
    fn ring_with_opposite_wound_hole() {
        let (outer, inner) = (25.0, 12.0);
        let want = std::f64::consts::PI * (outer * outer - inner * inner);
        let path = ring(outer, inner);
        for path in [path.clone(), path.reverse_subpaths()] {
            let c = coverage(&path, 60, 60);
            let got = total(&c);
            assert!((got - want).abs() / want < 1e-3, "ring area {got}, want {want}");
            assert!(c[30 * 60 + 30] < 1e-9, "the hole is empty");
            assert_eq!(c[30 * 60 + 10], 1.0, "the band is full");
        }
    }

    #[test]
    fn outline_outside_the_image_is_clipped() {
        // A rect that sticks out on every side covers the whole image.
        let all = Rect::new(-3.5, -2.0, 9.0, 11.5).to_path(0.01);
        assert!(coverage(&all, 5, 6).iter().all(|&v| v == 1.0));
        // Sticking out on the left only.
        let left = Rect::new(-4.0, 1.0, 2.5, 3.0).to_path(0.01);
        let c = coverage(&left, 5, 4);
        assert_eq!(&c[5..10], &[1.0, 1.0, 0.5, 0.0, 0.0]);
        assert_eq!(&c[0..5], &[0.0; 5]);
        // Sticking out on the right only.
        let right = Rect::new(3.5, 1.0, 12.0, 3.0).to_path(0.01);
        let c = coverage(&right, 5, 4);
        assert_eq!(&c[5..10], &[0.0, 0.0, 0.0, 0.5, 1.0]);
        // A disc centred on the corner: a quarter of it is inside.
        let c = coverage(&Circle::new((0.0, 0.0), 10.0).to_path(1e-4), 16, 16);
        let want = std::f64::consts::PI * 100.0 / 4.0;
        assert!((total(&c) - want).abs() / want < 2e-3);
        // Entirely outside.
        let out = Rect::new(20.0, 20.0, 30.0, 30.0).to_path(0.01);
        assert!(coverage(&out, 5, 5).iter().all(|&v| v == 0.0));
    }

    #[test]
    fn open_subpaths_are_closed() {
        let mut p = BezPath::new();
        p.move_to((1.0, 1.0));
        p.line_to((3.0, 1.0));
        p.line_to((3.0, 3.0));
        p.line_to((1.0, 3.0));
        let c = coverage(&p, 4, 4);
        assert!((total(&c) - 4.0).abs() < 1e-6);
    }
}
