//! The optimiser: block Gauss-Newton over the nodes of the outline, one node
//! at a time, with Levenberg-Marquardt damping and an exact test of every step.

use super::model::{Contour, Param, Sub};
use super::target::Target;
use super::window::{RawCell, Seg, Window};
use super::{RefineOptions, Stats};
use crate::gray::Gray;
use kurbo::{PathEl, Point};

/// Step of the forward differences the Jacobian is taken with, in pixels.
const DIFF_STEP: f64 = 0.1;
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
/// A step must lower the objective by at least this much to be taken, and a
/// node whose step gained less is left alone until a neighbour moves.
const MIN_GAIN: f64 = 1e-4;
/// Sweeping stops when a sweep gains less than this share of the first one.
const SWEEP_GAIN: f64 = 0.03;
const TRIES: usize = 3;

/// A change of coverage: (image index, difference) per pixel.
type Delta = Vec<(usize, f32)>;

pub(super) struct Solver<'a> {
    pub subs: Vec<Sub>,
    width: usize,
    height: usize,
    /// Coverage of the current outline, kept up to date step by step. Not
    /// clamped: an outline that overlaps itself shows as a value above 1.
    cov: Vec<f32>,
    /// +1 or -1: the sign of the outline's winding, so `cov` is positive.
    sign: f64,
    target: Target<'a>,
    win: Window,
    /// One value per pixel, zero between uses.
    scratch: Vec<f32>,
    old: Vec<RawCell>,
    sweeps: usize,
}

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

impl<'a> Solver<'a> {
    pub(super) fn new(subs: Vec<Sub>, img: &'a Gray, mask: Option<&'a Gray>, level: f32, opts: &RefineOptions) -> Self {
        let (width, height) = (img.width, img.height);
        let mut win = Window::new();
        win.place(0, 0, width, height);
        for sub in &subs {
            match sub {
                Sub::Model(c) => (0..c.len()).for_each(|i| win.seg(&c.seg(i), 1.0)),
                Sub::Kept(els) => kept_segs(els, |s| win.seg(&s, 1.0)),
            }
        }
        let mut cov = vec![0.0f32; width * height];
        let mut total = 0.0;
        win.drain(width, |i, v| {
            cov[i] = v as f32;
            total += v;
        });
        let sign = if total < 0.0 { -1.0 } else { 1.0 };
        let mut edge = Vec::new();
        for (i, v) in cov.iter_mut().enumerate() {
            if *v != 0.0 {
                *v *= sign as f32;
                if *v > 0.1 && *v < 0.9 {
                    edge.push(i);
                }
            }
        }
        let target = Target::new(img, mask, level, opts.blur, &edge);
        Solver {
            subs,
            width,
            height,
            cov,
            sign,
            target,
            win,
            scratch: vec![0.0; width * height],
            old: Vec::new(),
            sweeps: opts.sweeps,
        }
    }

    pub(super) fn run(&mut self) -> Stats {
        let mut stats = Stats { sigma: self.target.sigma, ..Stats::default() };
        let mut first = 0.0;
        for sweep in 0..self.sweeps {
            let mut gained = 0.0;
            for ci in 0..self.subs.len() {
                let n = match &self.subs[ci] {
                    Sub::Model(c) => c.len(),
                    Sub::Kept(_) => continue,
                };
                for ni in 0..n {
                    let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
                    if !std::mem::replace(&mut c.nodes[ni].active, false) {
                        continue;
                    }
                    let g = self.step(ci, ni);
                    stats.steps += 1;
                    if g > MIN_GAIN {
                        gained += g;
                        let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
                        for k in [n - 2, n - 1, 0, 1, 2] {
                            c.nodes[(ni + k % n) % n].active = true;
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

    /// Rasterise the segments `segs` of contour `c` as they are now, take
    /// away `old`, and read the difference of coverage into `out`. `None`
    /// when the segments leave `frame`.
    fn delta(
        win: &mut Window,
        c: &Contour,
        segs: &[usize],
        old: &[RawCell],
        frame: (f64, f64, f64, f64),
        scale: f64,
        width: usize,
        out: &mut Delta,
    ) -> Option<()> {
        out.clear();
        for &s in segs {
            let seg = c.seg(s);
            let b = seg.bounds();
            if !(b.0 >= frame.0 && b.1 >= frame.1 && b.2 <= frame.2 && b.3 <= frame.3) {
                return None;
            }
        }
        win.add_raw(old, -1.0);
        for &s in segs {
            win.seg(&c.seg(s), 1.0);
        }
        win.drain(width, |i, v| out.push((i, (v * scale) as f32)));
        Some(())
    }

    /// Change of the objective if `delta` were applied; `None` when it would
    /// push coverage outside 0..1 further than it already is.
    fn gain(&mut self, delta: &Delta) -> Option<f64> {
        let mut e = 0.0f64;
        let out = |v: f32| (-v).max(v - 1.0).max(0.0);
        for &(i, d) in delta {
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

    /// One damped Gauss-Newton step on the parameters of one node. Returns
    /// how much the objective fell; 0 when no step was taken.
    fn step(&mut self, ci: usize, ni: usize) -> f64 {
        let Sub::Model(c) = &self.subs[ci] else { return 0.0 };
        let params = c.params(ni);
        let k = params.len();
        if k == 0 {
            return 0.0;
        }
        let segs = c.affected(ni);
        let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &s in &segs {
            let sb = c.seg(s).bounds();
            b = (b.0.min(sb.0), b.1.min(sb.1), b.2.max(sb.2), b.3.max(sb.3));
        }
        if !(b.0.is_finite() && b.1.is_finite() && b.2.is_finite() && b.3.is_finite()) {
            return 0.0;
        }
        let frame = (b.0 - MARGIN, b.1 - MARGIN, b.2 + MARGIN, b.3 + MARGIN);
        let (iw, ih) = (self.width as f64, self.height as f64);
        let x0 = frame.0.floor().clamp(0.0, iw) as i64;
        let y0 = frame.1.floor().clamp(0.0, ih) as i64;
        let x1 = frame.2.ceil().clamp(0.0, iw) as i64;
        let y1 = frame.3.ceil().clamp(0.0, ih) as i64;
        if x1 <= x0 || y1 <= y0 {
            return 0.0;
        }
        self.win.place(x0, y0, (x1 - x0) as usize, (y1 - y0) as usize);
        for &s in &segs {
            self.win.seg(&c.seg(s), 1.0);
        }
        let mut old = std::mem::take(&mut self.old);
        self.win.take_raw(&mut old);

        let q: Vec<f64> = params.iter().map(|&p| c.get(ni, p)).collect();
        let q0: Vec<f64> = params.iter().map(|&p| c.origin(ni, p)).collect();
        let range: Vec<(f64, f64)> = params.iter().map(|&p| c.range(ni, p)).collect();

        // The Jacobian, one sparse column per parameter, over the pixels
        // that are part of the objective.
        let mut cols: Vec<Delta> = Vec::with_capacity(k);
        let mut col = Delta::new();
        for j in 0..k {
            let h = if q[j] + DIFF_STEP <= range[j].1 { DIFF_STEP } else { -DIFF_STEP };
            let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
            c.set(ni, params[j], q[j] + h);
            let ok = Self::delta(&mut self.win, c, &segs, &old, frame, self.sign / h, self.width, &mut col);
            c.set(ni, params[j], q[j]);
            if ok.is_none() {
                col.clear();
            }
            col.retain(|&(i, _)| self.target.at(i).is_some());
            cols.push(col.clone());
        }
        let mut normal = vec![0.0f64; k * k];
        let mut grad = vec![0.0f64; k];
        for a in 0..k {
            for &(i, v) in &cols[a] {
                self.scratch[i] = v;
                let t = self.target.at(i).unwrap_or(0.0);
                grad[a] += v as f64 * (self.cov[i] - t) as f64;
            }
            for bcol in a..k {
                let dot: f64 = cols[bcol].iter().map(|&(i, v)| (self.scratch[i] * v) as f64).sum();
                normal[a * k + bcol] = dot;
                normal[bcol * k + a] = dot;
            }
            for &(i, _) in &cols[a] {
                self.scratch[i] = 0.0;
            }
            grad[a] += ANCHOR * (q[a] - q0[a]);
            normal[a * k + a] += ANCHOR;
        }

        let anchor = |v: &[f64]| ANCHOR * v.iter().zip(&q0).map(|(a, b)| (a - b) * (a - b)).sum::<f64>();
        let before = anchor(&q);
        let Sub::Model(c) = &self.subs[ci] else { unreachable!() };
        let mut lambda = c.nodes[ni].lambda.max(1e-3);
        let mut delta = Delta::new();
        let mut gained = 0.0;
        for _ in 0..TRIES {
            let mut m = normal.clone();
            for a in 0..k {
                m[a * k + a] *= 1.0 + lambda;
            }
            let Some(step) = solve(&mut m, &grad, k) else {
                lambda *= 10.0;
                continue;
            };
            let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
            for j in 0..k {
                let trust = if matches!(params[j], Param::LenIn | Param::LenOut) { TRUST.1 } else { TRUST.0 };
                let v = q[j] - step[j].clamp(-trust, trust);
                c.set(ni, params[j], v.clamp(range[j].0, range[j].1));
            }
            c.clamp_move(ni);
            let tried: Vec<f64> = params.iter().map(|&p| c.get(ni, p)).collect();
            let ok = segs
                .iter()
                .all(|&s| c.keeps_extrema(s))
                .then(|| Self::delta(&mut self.win, c, &segs, &old, frame, self.sign, self.width, &mut delta))
                .flatten();
            let change = ok.and_then(|_| self.gain(&delta)).map(|e| e + anchor(&tried) - before);
            match change {
                Some(e) if e < -MIN_GAIN => {
                    for &(i, d) in &delta {
                        self.cov[i] += d;
                    }
                    gained = -e;
                    lambda = (lambda * 0.2).max(1e-3);
                    break;
                }
                _ => {
                    let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
                    for j in 0..k {
                        c.set(ni, params[j], q[j]);
                    }
                    lambda *= 10.0;
                }
            }
        }
        let Sub::Model(c) = &mut self.subs[ci] else { unreachable!() };
        c.nodes[ni].lambda = lambda.min(1e6);
        self.old = old;
        gained
    }
}

/// Solve the symmetric positive system `m x = b` (k up to 5) by Gaussian
/// elimination with partial pivoting. `None` when it is singular.
fn solve(m: &mut [f64], b: &[f64], k: usize) -> Option<Vec<f64>> {
    let mut x = b.to_vec();
    for col in 0..k {
        let pivot = (col..k).max_by(|&a, &b| m[a * k + col].abs().total_cmp(&m[b * k + col].abs()))?;
        if m[pivot * k + col].abs() < 1e-12 {
            return None;
        }
        if pivot != col {
            for j in 0..k {
                m.swap(pivot * k + j, col * k + j);
            }
            x.swap(pivot, col);
        }
        for row in col + 1..k {
            let f = m[row * k + col] / m[col * k + col];
            if f != 0.0 {
                for j in col..k {
                    m[row * k + j] -= f * m[col * k + j];
                }
                x[row] -= f * x[col];
            }
        }
    }
    for col in (0..k).rev() {
        for j in col + 1..k {
            x[col] -= m[col * k + j] * x[j];
        }
        x[col] /= m[col * k + col];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}
