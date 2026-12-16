//! The optimiser: block Gauss-Newton over the nodes of the outline, one node
//! at a time, with Levenberg-Marquardt damping and an exact test of every step.

use super::model::{Contour, Param, Sub};
use super::target::Target;
use super::window::{RawCell, Seg, Window};
use super::{RefineOptions, Stats};
use crate::gray::{Counted, Gray};
use kurbo::{PathEl, Point, Vec2};

/// Step of the differences the control points' velocities are taken with.
const CONTROL_STEP: f64 = 1e-4;
/// The edge is walked in pieces at most this long, in pixels, when its
/// sweep is shared out among the pixels for the Jacobian.
const PIECE: f64 = 1.0;
/// The window reaches this far beyond the control points of the segments a
/// node changes; a trial that would leave it is refused.
const MARGIN: f64 = 6.0;
/// Largest change of one parameter in one step, in pixels: positions and
/// turns, then handle lengths.
const TRUST: (f64, f64) = (1.0, 3.0);
/// Weight of the pull back to where `fit` left each parameter, per squared
/// pixel. Small beside what a pixel of real edge error costs along a
/// segment; it is there for the directions the scan says nothing about,
/// such as a point sliding along its own curve.
const ANCHOR: f64 = 0.1;
/// Coverage may leave 0..1 by this much (flattening error) before a step is
/// refused as making the outline overlap itself or another contour.
const OVERLAP: f32 = 0.02;
/// A step must lower the objective by at least this much to be taken.
const MIN_GAIN: f64 = 1e-4;
/// A node whose step gained less than this is settled: it and its
/// neighbours are left alone until one of them gains more again.
const WAKE_GAIN: f64 = 0.02;
/// Sweeping stops when a sweep gains less than this share of the first one.
const SWEEP_GAIN: f64 = 0.1;
/// Steps tried at one node, each more damped than the last.
const TRIES: usize = 3;

/// A change of coverage: (image index, difference) per pixel.
type Delta = Vec<(usize, f32)>;

/// The stretch of outline one node changes.
struct Patch {
    contour: usize,
    segs: [usize; 4],
    count: usize,
    /// The stretch as it is, as raw cells of the window, to be taken away.
    old: Vec<RawCell>,
    /// Trials must keep their control points inside this box.
    frame: (f64, f64, f64, f64),
}

pub(super) struct Solver<'a> {
    pub contours: Vec<Contour>,
    width: usize,
    height: usize,
    /// Coverage of the current outline, kept up to date step by step. Not
    /// clamped: an outline that overlaps itself shows as a value above 1.
    cov: Vec<f32>,
    /// +1 or -1: the sign of the outline's winding, so `cov` is positive.
    sign: f64,
    target: Target<'a>,
    win: Window,
    /// Jacobian rows: (image index, residual there, d coverage / d parameter).
    jac: Vec<(usize, f32, [f32; 5])>,
    delta: Delta,
    old: Vec<RawCell>,
    sweeps: usize,
}

/// The segments of a subpath that was not modelled.
fn kept_segs(els: &[PathEl], mut f: impl FnMut(Seg)) {
    let (mut start, mut cur) = (Point::ZERO, Point::ZERO);
    for el in els {
        match *el {
            PathEl::MoveTo(p) => {
                f(Seg::Line(cur, start));
                (start, cur) = (p, p);
            }
            PathEl::LineTo(p) => {
                f(Seg::Line(cur, p));
                cur = p;
            }
            PathEl::QuadTo(a, p) => {
                f(Seg::Cubic(cur, cur + (a - cur) * (2.0 / 3.0), p + (a - p) * (2.0 / 3.0), p));
                cur = p;
            }
            PathEl::CurveTo(a, b, p) => {
                f(Seg::Cubic(cur, a, b, p));
                cur = p;
            }
            PathEl::ClosePath => {
                f(Seg::Line(cur, start));
                cur = start;
            }
        }
    }
    f(Seg::Line(cur, start));
}

/// A segment as four control points; a line as the cubic that runs along it
/// at even speed.
fn control(seg: &Seg) -> [Point; 4] {
    match *seg {
        Seg::Line(a, b) => [a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b],
        Seg::Cubic(a, b, c, d) => [a, b, c, d],
    }
}

fn bernstein(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
}

impl<'a> Solver<'a> {
    pub(super) fn new(
        contours: Vec<Contour>,
        subs: &[Sub],
        src: &Counted<'a>,
        mask: Option<&'a Gray>,
        level: f32,
        opts: &RefineOptions,
    ) -> Self {
        let (width, height) = (src.img.width, src.img.height);
        // The accumulation counts ink to the right of an edge that runs
        // down the image, so an outline whose shoelace area is positive
        // (as `contour` winds outer boundaries) accumulates negative.
        let area: f64 = contours.iter().map(Contour::polygon_area).sum();
        let sign = if area > 0.0 { -1.0 } else { 1.0 };
        let mut win = Window::new();
        win.place(0, 0, width, height);
        for sub in subs {
            match sub {
                Sub::Model(i) => (0..contours[*i].len()).for_each(|s| win.seg(&contours[*i].seg(s), sign)),
                Sub::Kept(els) => kept_segs(els, |s| win.seg(&s, sign)),
            }
        }
        let mut cov = vec![0.0f32; width * height];
        // The pixels the outline crosses, for measuring the ramp.
        let mut edge = Vec::new();
        let mut total = 0.0;
        win.drain(width, |i, v| {
            cov[i] = v as f32;
            total += v;
            if v > 0.1 && v < 0.9 {
                edge.push(i);
            }
        });
        // Should the polygons have misjudged the winding (an outline that is
        // mostly handles), turn the coverage over.
        let sign = if total < 0.0 {
            edge.clear();
            for (i, v) in cov.iter_mut().enumerate() {
                *v = -*v;
                if *v > 0.1 && *v < 0.9 {
                    edge.push(i);
                }
            }
            -sign
        } else {
            sign
        };
        // That was the one time the window is as large as the image (8 bytes
        // a pixel); from here on it covers a node's few segments.
        win.release();
        let target = Target::new(src, mask, level, opts.ramp_sigma, &edge);
        Solver {
            contours,
            width,
            height,
            cov,
            sign,
            target,
            win,
            jac: Vec::new(),
            delta: Vec::new(),
            old: Vec::new(),
            sweeps: opts.sweeps,
        }
    }

    pub(super) fn run(&mut self) -> Stats {
        let mut stats = Stats { sigma: self.target.sigma, ..Stats::default() };
        let mut first = 0.0;
        for sweep in 0..self.sweeps {
            let mut gained = 0.0;
            for ci in 0..self.contours.len() {
                let n = self.contours[ci].len();
                for ni in 0..n {
                    if !std::mem::replace(&mut self.contours[ci].nodes[ni].active, false) {
                        continue;
                    }
                    let g = self.step(ci, ni);
                    stats.steps += 1;
                    gained += g;
                    if g > WAKE_GAIN {
                        for k in [n - 2, n - 1, 0, 1, 2] {
                            self.contours[ci].nodes[(ni + k % n) % n].active = true;
                        }
                    }
                }
            }
            stats.sweeps = sweep + 1;
            stats.gain += gained;
            if sweep == 0 {
                first = gained;
            }
            if gained <= SWEEP_GAIN * first || gained <= MIN_GAIN {
                break;
            }
        }
        stats
    }

    /// Place the window over what node `ni` of contour `ci` changes and
    /// record that stretch as it is now. `None` when it is off the image.
    fn patch(&mut self, ci: usize, ni: usize) -> Option<Patch> {
        let c = &self.contours[ci];
        let (segs, count) = c.affected(ni);
        let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &s in &segs[..count] {
            let sb = c.seg(s).bounds();
            b = (b.0.min(sb.0), b.1.min(sb.1), b.2.max(sb.2), b.3.max(sb.3));
        }
        if !(b.0.is_finite() && b.1.is_finite() && b.2.is_finite() && b.3.is_finite()) {
            return None;
        }
        let frame = (b.0 - MARGIN, b.1 - MARGIN, b.2 + MARGIN, b.3 + MARGIN);
        let (iw, ih) = (self.width as f64, self.height as f64);
        let x0 = frame.0.floor().clamp(0.0, iw) as i64;
        let y0 = frame.1.floor().clamp(0.0, ih) as i64;
        let x1 = frame.2.ceil().clamp(0.0, iw) as i64;
        let y1 = frame.3.ceil().clamp(0.0, ih) as i64;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        self.win.place(x0, y0, (x1 - x0) as usize, (y1 - y0) as usize);
        for &s in &segs[..count] {
            self.win.seg(&c.seg(s), 1.0);
        }
        let mut old = std::mem::take(&mut self.old);
        self.win.take_raw(&mut old);
        Some(Patch { contour: ci, segs, count, old, frame })
    }

    /// Rasterise the patch as the contour is now, take away what it was, and
    /// read the change of coverage into `self.delta`. False when the
    /// contour has left the patch's frame or grown an extremum.
    fn redraw(&mut self, patch: &Patch) -> bool {
        self.delta.clear();
        let c = &self.contours[patch.contour];
        let segs = &patch.segs[..patch.count];
        let f = patch.frame;
        for &s in segs {
            let b = c.seg(s).bounds();
            if !(b.0 >= f.0 && b.1 >= f.1 && b.2 <= f.2 && b.3 <= f.3) || !c.keeps_extrema(s) {
                return false;
            }
        }
        self.win.add_raw(&patch.old, -1.0);
        for &s in segs {
            self.win.seg(&c.seg(s), 1.0);
        }
        let (sign, delta) = (self.sign, &mut self.delta);
        self.win.drain(self.width, |i, v| delta.push((i, (v * sign) as f32)));
        true
    }

    /// Change of the objective if `self.delta` were applied; `None` when it
    /// would push coverage outside 0..1 further than it already is.
    fn change(&mut self) -> Option<f64> {
        let mut e = 0.0f64;
        let out = |v: f32| (-v).max(v - 1.0).max(0.0);
        for &(i, d) in &self.delta {
            let c = self.cov[i];
            if out(c + d) > out(c).max(OVERLAP) + 1e-6 {
                return None;
            }
            if let Some(t) = self.target.at(i) {
                e += (d as f64) * (2.0 * (c - t) as f64 + d as f64);
            }
        }
        Some(e)
    }

    /// The Gauss-Newton system of one node: `normal` (k x k, row-major in a
    /// 5 x 5 array) and `grad`, without the anchor.
    ///
    /// Coverage of a pixel changes by the area the edge sweeps inside it:
    /// for a short piece `dp` of edge moving at `v` per unit of a parameter,
    /// `v x dp`. The velocity of a point of a segment is the Bernstein blend
    /// of its control points' velocities, and those are taken by
    /// differencing the model, so every rule in `model` is honoured without
    /// being written out a second time.
    fn system(&mut self, patch: &Patch, ni: usize, params: &[Param], q: &[f64; 5]) -> ([f64; 25], [f64; 5]) {
        let k = params.len();
        let segs = &patch.segs[..patch.count];
        let c = &mut self.contours[patch.contour];
        let mut ctrl = [[Point::ZERO; 4]; 4];
        for (m, &s) in segs.iter().enumerate() {
            ctrl[m] = control(&c.seg(s));
        }
        let mut vel = [[[Vec2::ZERO; 4]; 5]; 4];
        // Which parameters move each segment at all.
        let mut moves = [[false; 5]; 4];
        for j in 0..k {
            c.set(ni, params[j], q[j] + CONTROL_STEP);
            for (m, &s) in segs.iter().enumerate() {
                let moved = control(&c.seg(s));
                for p in 0..4 {
                    vel[m][j][p] = (moved[p] - ctrl[m][p]) / CONTROL_STEP;
                    moves[m][j] |= vel[m][j][p] != Vec2::ZERO;
                }
            }
            c.set(ni, params[j], q[j]);
        }
        self.jac.clear();
        let (iw, ih) = (self.width as f64, self.height as f64);
        for (m, cp) in ctrl[..segs.len()].iter().enumerate() {
            let length = cp[0].distance(cp[1]) + cp[1].distance(cp[2]) + cp[2].distance(cp[3]);
            let pieces = (length / PIECE).ceil().clamp(1.0, 4000.0) as usize;
            let mut last = cp[0];
            for piece in 0..pieces {
                let b = bernstein((piece + 1) as f64 / pieces as f64);
                let end = Point::new(
                    b[0] * cp[0].x + b[1] * cp[1].x + b[2] * cp[2].x + b[3] * cp[3].x,
                    b[0] * cp[0].y + b[1] * cp[1].y + b[2] * cp[2].y + b[3] * cp[3].y,
                );
                let dp = end - last;
                let mid = last.midpoint(end);
                last = end;
                if !(mid.x >= 0.0 && mid.y >= 0.0 && mid.x < iw && mid.y < ih) {
                    continue;
                }
                let i = mid.y as usize * self.width + mid.x as usize;
                let Some(t) = self.target.at(i) else { continue };
                if self.jac.last().is_none_or(|e| e.0 != i) {
                    self.jac.push((i, self.cov[i] - t, [0.0; 5]));
                }
                let row = &mut self.jac.last_mut().expect("just pushed").2;
                let b = bernstein((piece as f64 + 0.5) / pieces as f64);
                for j in 0..k {
                    if moves[m][j] {
                        let v = vel[m][j];
                        let v = b[0] * v[0] + b[1] * v[1] + b[2] * v[2] + b[3] * v[3];
                        row[j] -= (self.sign * v.cross(dp)) as f32;
                    }
                }
            }
        }
        let (mut normal, mut grad) = ([0.0f64; 25], [0.0f64; 5]);
        for &(_, r, row) in &self.jac {
            for a in 0..k {
                grad[a] += (row[a] * r) as f64;
                for b in a..k {
                    normal[a * 5 + b] += (row[a] * row[b]) as f64;
                }
            }
        }
        for a in 0..k {
            for b in 0..a {
                normal[a * 5 + b] = normal[b * 5 + a];
            }
        }
        (normal, grad)
    }

    /// One damped Gauss-Newton step on the parameters of one node. Returns
    /// how much the objective fell; 0 when no step was taken.
    fn step(&mut self, ci: usize, ni: usize) -> f64 {
        let (params, k) = self.contours[ci].params(ni);
        let params = &params[..k];
        if k == 0 {
            return 0.0;
        }
        let Some(patch) = self.patch(ci, ni) else { return 0.0 };
        let c = &self.contours[ci];
        let (mut q, mut q0, mut range) = ([0.0; 5], [0.0; 5], [(0.0, 0.0); 5]);
        for (j, &p) in params.iter().enumerate() {
            (q[j], q0[j], range[j]) = (c.get(ni, p), c.origin(ni, p), c.range(ni, p));
        }
        let (mut normal, mut grad) = self.system(&patch, ni, params, &q);
        let anchor = |v: &[f64; 5]| ANCHOR * (0..k).map(|j| (v[j] - q0[j]) * (v[j] - q0[j])).sum::<f64>();
        for j in 0..k {
            grad[j] += ANCHOR * (q[j] - q0[j]);
            normal[j * 5 + j] += ANCHOR;
        }
        let before = anchor(&q);
        let mut lambda = self.contours[ci].nodes[ni].lambda.max(1e-3);
        let mut gained = 0.0;
        for _ in 0..TRIES {
            let mut m = normal;
            for j in 0..k {
                m[j * 5 + j] *= 1.0 + lambda;
            }
            let Some(step) = solve(&mut m, &grad, k) else {
                lambda *= 10.0;
                continue;
            };
            // What the quadratic model promises; a node with nothing to
            // gain is not worth a rasterisation.
            let promised: f64 = (0..k).map(|j| step[j] * grad[j]).sum();
            if promised < 2.0 * MIN_GAIN {
                break;
            }
            let c = &mut self.contours[ci];
            for (j, &p) in params.iter().enumerate() {
                let trust = if matches!(p, Param::LenIn | Param::LenOut) { TRUST.1 } else { TRUST.0 };
                let v = q[j] - step[j].clamp(-trust, trust);
                c.set(ni, p, v.clamp(range[j].0, range[j].1));
            }
            c.clamp_move(ni);
            let mut tried = [0.0; 5];
            for (j, &p) in params.iter().enumerate() {
                tried[j] = c.get(ni, p);
            }
            let change = if self.redraw(&patch) { self.change() } else { None };
            match change.map(|e| e + anchor(&tried) - before) {
                Some(e) if e < -MIN_GAIN => {
                    for &(i, d) in &self.delta {
                        self.cov[i] += d;
                    }
                    gained = -e;
                    lambda = (lambda * 0.2).max(1e-3);
                    break;
                }
                _ => {
                    let c = &mut self.contours[ci];
                    for (j, &p) in params.iter().enumerate() {
                        c.set(ni, p, q[j]);
                    }
                    lambda *= 10.0;
                }
            }
        }
        self.contours[ci].nodes[ni].lambda = lambda.min(1e6);
        self.old = patch.old;
        gained
    }
}

/// Solve the symmetric positive system `m x = b` of size k (m row-major in a
/// 5 x 5 array) by Gaussian elimination with partial pivoting. `None` when
/// it is singular.
fn solve(m: &mut [f64; 25], b: &[f64; 5], k: usize) -> Option<[f64; 5]> {
    let mut x = *b;
    for col in 0..k {
        let pivot = (col..k).max_by(|&a, &b| m[a * 5 + col].abs().total_cmp(&m[b * 5 + col].abs()))?;
        if m[pivot * 5 + col].abs() < 1e-12 {
            return None;
        }
        if pivot != col {
            for j in 0..k {
                m.swap(pivot * 5 + j, col * 5 + j);
            }
            x.swap(pivot, col);
        }
        for row in col + 1..k {
            let f = m[row * 5 + col] / m[col * 5 + col];
            if f != 0.0 {
                for j in col..k {
                    m[row * 5 + j] -= f * m[col * 5 + j];
                }
                x[row] -= f * x[col];
            }
        }
    }
    for col in (0..k).rev() {
        for j in col + 1..k {
            x[col] -= m[col * 5 + j] * x[j];
        }
        x[col] /= m[col * 5 + col];
    }
    x[..k].iter().all(|v| v.is_finite()).then_some(x)
}
