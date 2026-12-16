//! An outline as the things `refine` may change, with everything `fit`
//! decided written down as a rule it cannot.
//!
//! A contour is a ring of nodes. Segment `i` runs from node `i` to node
//! `i + 1` and is a line or a cubic; that never changes. A cubic's control
//! point is its node plus a handle: a length, which is free, along a
//! direction that follows one of three rules (`Dir`).

use super::window::Seg;
use kurbo::{BezPath, PathEl, Point, Vec2};

/// In and out directions closer than this many degrees make a smooth join.
const SMOOTH_DEGREES: f64 = 3.0;
/// A handle whose smaller component is under this share of its length is
/// exactly horizontal or vertical.
const AXIS_EXACT: f64 = 1e-6;
/// A handle may shrink or grow to these multiples of its fitted length.
const LEN_RANGE: (f64, f64) = (0.5, 1.6);
/// A smooth join may turn by at most this many degrees.
const TURN_DEGREES: f64 = 8.0;
/// A node moves at most this share of its shorter neighbouring chord.
const CHORD_PART: f64 = 0.25;
/// A node at the end of a line that a neighbouring handle follows moves at
/// most so far that the handle's far end swings by this many pixels.
const SWING: f64 = 1.5;

/// An extremum this close to a cubic's end (in t) is the end point's.
const END_T: f64 = 1e-3;

/// An extremum this close to an end counts as left beside the end point.
const NEAR_END: f64 = 0.05;

/// How a handle's direction is decided.
#[derive(Clone, Copy, Debug)]
pub(super) enum Dir {
    /// Fixed: a handle at a corner, or one that is exactly horizontal or
    /// vertical (an extremum). The unit vector from the node to its control point.
    Locked(Vec2),
    /// At a smooth join of two cubics: both handles turn together by the
    /// node's `turn`. The unit vector as fitted.
    Turn(Vec2),
    /// At a smooth join of a line and a cubic: the handle continues the
    /// line, wherever the line's ends go. (sin, cos) of the angle from the
    /// line's direction into this node to the handle, as fitted; near (0, 1).
    Follow(f64, f64),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Handle {
    pub dir: Dir,
    pub len: f64,
    /// The fitted length.
    pub len0: f64,
}

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub p: Point,
    /// Where `fit` put it.
    pub p0: Point,
    /// How far it may go from `p0`.
    pub cap: f64,
    /// The box it must stay in: the crop, stretched to hold `p0`. The scan
    /// says nothing about what lies beyond the crop, so no point may go
    /// further out of it than `fit` left it.
    pub inside: kurbo::Rect,
    /// Rotation of `Dir::Turn` handles, in radians.
    pub turn: f64,
    /// The handle of the cubic arriving at this node (segment `i - 1`), if it is one.
    pub inh: Option<Handle>,
    /// The handle of the cubic leaving this node (segment `i`).
    pub outh: Option<Handle>,
    /// Levenberg-Marquardt damping, kept between sweeps.
    pub lambda: f64,
    pub active: bool,
}

/// A free parameter of a node. All are in pixels: `Turn` is the arc the
/// longer handle's end sweeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Param {
    X,
    Y,
    Turn,
    LenIn,
    LenOut,
}

#[derive(Clone, Debug)]
pub(super) struct Contour {
    pub nodes: Vec<Node>,
    /// The subpath's last segment is the line `ClosePath` draws.
    implicit_close: bool,
    /// Per segment and axis (x, y): where (in t) the fitted cubic had
    /// extrema strictly inside it. Mostly nowhere: `fit` puts points at extremes.
    inner: Vec<[Roots; 2]>,
}

/// Up to two parameter values, ascending; NaN where there is none.
type Roots = [f64; 2];

/// Where a cubic has x and y extrema strictly inside it (a line: nowhere).
fn inner_extrema(seg: &Seg) -> [Roots; 2] {
    let Seg::Cubic(p0, p1, p2, p3) = *seg else { return [[f64::NAN; 2]; 2] };
    // The derivative along one axis is the quadratic a t^2 + b t + c.
    let roots = |v0: f64, v1: f64, v2: f64, v3: f64| -> Roots {
        let (d0, d1, d2) = (v1 - v0, v2 - v1, v3 - v2);
        let (a, b, c) = (d0 - 2.0 * d1 + d2, 2.0 * (d1 - d0), d0);
        let inside = |t: f64| if t > END_T && t < 1.0 - END_T { t } else { f64::NAN };
        let scale = a.abs().max(b.abs()).max(c.abs());
        let mut r = [f64::NAN; 2];
        if scale < 1e-12 {
            return r;
        }
        if a.abs() < 1e-9 * scale {
            if b.abs() >= 1e-9 * scale {
                r[0] = inside(-c / b);
            }
            return r;
        }
        let disc = b * b - 4.0 * a * c;
        if disc <= 0.0 {
            // A double root is a flat spot, not an extremum.
            return r;
        }
        let q = -0.5 * (b + b.signum() * disc.sqrt());
        r = [inside(q / a), if q != 0.0 { inside(c / q) } else { f64::NAN }];
        // Ascending, NaN last.
        if r[0].is_nan() || r[1] < r[0] {
            r.swap(0, 1);
        }
        r
    };
    [roots(p0.x, p1.x, p2.x, p3.x), roots(p0.y, p1.y, p2.y, p3.y)]
}

fn unit(v: Vec2) -> Option<Vec2> {
    let l = v.hypot();
    (l > 1e-9).then(|| v / l)
}

fn rotate(v: Vec2, sin: f64, cos: f64) -> Vec2 {
    Vec2::new(cos * v.x - sin * v.y, sin * v.x + cos * v.y)
}

impl Contour {
    pub(super) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The shoelace area of the polygon through the nodes (positive for an
    /// outer boundary as `contour` winds it).
    pub(super) fn polygon_area(&self) -> f64 {
        let n = self.nodes.len();
        (0..n).map(|i| self.nodes[i].p.to_vec2().cross(self.nodes[(i + 1) % n].p.to_vec2())).sum::<f64>() * 0.5
    }

    fn at(&self, i: isize) -> &Node {
        &self.nodes[i.rem_euclid(self.nodes.len() as isize) as usize]
    }

    /// The unit direction of node `i`'s in (`out == false`) or out handle.
    fn handle_dir(&self, i: usize, out: bool) -> Vec2 {
        let node = &self.nodes[i];
        let h = if out { node.outh } else { node.inh }.expect("a cubic has handles");
        match h.dir {
            Dir::Locked(u) => u,
            Dir::Turn(u) => {
                let (s, c) = node.turn.sin_cos();
                rotate(u, s, c)
            }
            Dir::Follow(s, c) => {
                // The line is on the other side of the node from the handle.
                let other = self.at(i as isize + if out { -1 } else { 1 });
                unit(node.p - other.p).map_or(Vec2::ZERO, |e| rotate(e, s, c))
            }
        }
    }

    /// Segment `i`, from node `i` to node `i + 1`.
    pub(super) fn seg(&self, i: usize) -> Seg {
        let j = (i + 1) % self.nodes.len();
        let (a, b) = (&self.nodes[i], &self.nodes[j]);
        match (a.outh, b.inh) {
            (Some(ha), Some(hb)) => {
                Seg::Cubic(a.p, a.p + ha.len * self.handle_dir(i, true), b.p + hb.len * self.handle_dir(j, false), b.p)
            }
            _ => Seg::Line(a.p, b.p),
        }
    }

    /// True while segment `i` has no extremum inside it that the fitted
    /// segment did not have: a point `fit` put at an extreme is still one.
    pub(super) fn keeps_extrema(&self, i: usize) -> bool {
        let (had, has) = (self.inner[i], inner_extrema(&self.seg(i)));
        let count = |r: &Roots| r.iter().filter(|t| !t.is_nan()).count();
        let depth = |t: f64| t.min(1.0 - t);
        (0..2).all(|axis| {
            let (a, b) = (&had[axis], &has[axis]);
            match count(b).cmp(&count(a)) {
                std::cmp::Ordering::Greater => false,
                std::cmp::Ordering::Less => true,
                // One left close to an end (beside a corner, where a point
                // would crowd it) does not move further in.
                std::cmp::Ordering::Equal => (0..count(a)).all(|k| depth(a[k]) >= NEAR_END || depth(b[k]) <= depth(a[k])),
            }
        })
    }

    /// The segments that change when node `i` does: its own two, and a
    /// cubic beyond a neighbouring line whose handle follows that line. In
    /// order along the contour; the count comes with the array.
    pub(super) fn affected(&self, i: usize) -> ([usize; 4], usize) {
        let n = self.nodes.len() as isize;
        let i = i as isize;
        let idx = |k: isize| k.rem_euclid(n) as usize;
        let follows = |h: Option<Handle>| matches!(h, Some(Handle { dir: Dir::Follow(..), .. }));
        let wanted = [
            follows(self.at(i - 1).inh).then(|| idx(i - 2)),
            Some(idx(i - 1)),
            Some(idx(i)),
            follows(self.at(i + 1).outh).then(|| idx(i + 1)),
        ];
        // On a ring of two or three nodes the same segment can come up twice.
        let (mut segs, mut count) = ([0; 4], 0);
        for s in wanted.into_iter().flatten() {
            if !segs[..count].contains(&s) {
                segs[count] = s;
                count += 1;
            }
        }
        (segs, count)
    }

    /// The free parameters of node `i`; the count comes with the array.
    pub(super) fn params(&self, i: usize) -> ([Param; 5], usize) {
        let node = &self.nodes[i];
        let free = |h: &Option<Handle>| h.is_some_and(|h| h.len0 > 1e-6);
        let wanted = [
            (node.cap > 0.0).then_some(Param::X),
            (node.cap > 0.0).then_some(Param::Y),
            (self.turn_radius(i) > 0.0).then_some(Param::Turn),
            free(&node.inh).then_some(Param::LenIn),
            free(&node.outh).then_some(Param::LenOut),
        ];
        let (mut out, mut count) = ([Param::X; 5], 0);
        for p in wanted.into_iter().flatten() {
            out[count] = p;
            count += 1;
        }
        (out, count)
    }

    /// The longer fitted handle of a node whose handles turn; 0 when they don't.
    fn turn_radius(&self, i: usize) -> f64 {
        let node = &self.nodes[i];
        match (node.inh, node.outh) {
            (Some(a), Some(b)) if matches!(a.dir, Dir::Turn(_)) && matches!(b.dir, Dir::Turn(_)) => a.len0.max(b.len0),
            _ => 0.0,
        }
    }

    pub(super) fn get(&self, i: usize, p: Param) -> f64 {
        let node = &self.nodes[i];
        match p {
            Param::X => node.p.x,
            Param::Y => node.p.y,
            Param::Turn => node.turn * self.turn_radius(i),
            Param::LenIn => node.inh.map_or(0.0, |h| h.len),
            Param::LenOut => node.outh.map_or(0.0, |h| h.len),
        }
    }

    /// Where `fit` left the parameter.
    pub(super) fn origin(&self, i: usize, p: Param) -> f64 {
        let node = &self.nodes[i];
        match p {
            Param::X => node.p0.x,
            Param::Y => node.p0.y,
            Param::Turn => 0.0,
            Param::LenIn => node.inh.map_or(0.0, |h| h.len0),
            Param::LenOut => node.outh.map_or(0.0, |h| h.len0),
        }
    }

    /// The values the parameter may take.
    pub(super) fn range(&self, i: usize, p: Param) -> (f64, f64) {
        let node = &self.nodes[i];
        let len = |h: Option<Handle>| h.map_or((0.0, 0.0), |h| (LEN_RANGE.0 * h.len0, LEN_RANGE.1 * h.len0));
        match p {
            Param::X => ((node.p0.x - node.cap).max(node.inside.x0), (node.p0.x + node.cap).min(node.inside.x1)),
            Param::Y => ((node.p0.y - node.cap).max(node.inside.y0), (node.p0.y + node.cap).min(node.inside.y1)),
            Param::Turn => {
                let arc = (self.turn_radius(i) * TURN_DEGREES.to_radians()).min(node.cap.max(0.25));
                (-arc, arc)
            }
            Param::LenIn => len(node.inh),
            Param::LenOut => len(node.outh),
        }
    }

    pub(super) fn set(&mut self, i: usize, p: Param, v: f64) {
        let r = self.turn_radius(i);
        let node = &mut self.nodes[i];
        match p {
            Param::X => node.p.x = v,
            Param::Y => node.p.y = v,
            Param::Turn => node.turn = if r > 0.0 { v / r } else { 0.0 },
            Param::LenIn => {
                if let Some(h) = &mut node.inh {
                    h.len = v
                }
            }
            Param::LenOut => {
                if let Some(h) = &mut node.outh {
                    h.len = v
                }
            }
        }
    }

    /// Pull node `i` back inside its circle around the fitted position.
    pub(super) fn clamp_move(&mut self, i: usize) {
        let node = &mut self.nodes[i];
        let d = node.p - node.p0;
        let l = d.hypot();
        if l > node.cap && l > 0.0 {
            node.p = node.p0 + d * (node.cap / l);
        }
        node.p.x = node.p.x.clamp(node.inside.x0, node.inside.x1);
        node.p.y = node.p.y.clamp(node.inside.y0, node.inside.y1);
    }

    /// Read one closed subpath. `None` when it holds something `refine`
    /// does not model (a quadratic, fewer than two segments, a segment of no
    /// length); the caller leaves such a contour as it is.
    fn parse(els: &[PathEl], max_move: f64) -> Option<Contour> {
        let PathEl::MoveTo(start) = *els.first()? else { return None };
        // (control 1, control 2, end); controls are `None` for a line.
        let mut segs: Vec<(Option<(Point, Point)>, Point)> = Vec::new();
        for el in &els[1..] {
            match *el {
                PathEl::LineTo(p) => segs.push((None, p)),
                PathEl::CurveTo(a, b, p) => segs.push((Some((a, b)), p)),
                PathEl::ClosePath => break,
                PathEl::MoveTo(_) | PathEl::QuadTo(..) => return None,
            }
        }
        let implicit_close = segs.last()?.1.distance(start) > 1e-9;
        if implicit_close {
            segs.push((None, start));
        }
        let n = segs.len();
        if n < 2 {
            return None;
        }
        // Node i is where segment i starts.
        let pos: Vec<Point> = (0..n).map(|i| if i == 0 { start } else { segs[i - 1].1 }).collect();
        let chord = |i: usize| pos[i].distance(pos[(i + 1) % n]);
        if (0..n).any(|i| chord(i) < 1e-6) {
            return None;
        }
        let mut nodes = Vec::with_capacity(n);
        for i in 0..n {
            let (prev, next) = ((i + n - 1) % n, (i + 1) % n);
            let p = pos[i];
            // Control points next to this node, when the segments are cubics.
            let c_in = segs[prev].0.map(|(_, b)| b);
            let c_out = segs[i].0.map(|(a, _)| a);
            // Travel directions into and out of the node.
            let d_in = match segs[prev].0 {
                Some((a, b)) => unit(p - b).or(unit(p - a)).or(unit(p - pos[prev])),
                None => unit(p - pos[prev]),
            }?;
            let d_out = match segs[i].0 {
                Some((a, b)) => unit(a - p).or(unit(b - p)).or(unit(pos[next] - p)),
                None => unit(pos[next] - p),
            }?;
            let smooth = d_in.cross(d_out).atan2(d_in.dot(d_out)).abs() < SMOOTH_DEGREES.to_radians();
            let axis = |u: Vec2| u.x.abs() < AXIS_EXACT || u.y.abs() < AXIS_EXACT;
            let u_in = c_in.and_then(|c| unit(c - p));
            let u_out = c_out.and_then(|c| unit(c - p));
            let both_turn = smooth && matches!((u_in, u_out), (Some(a), Some(b)) if !axis(a) && !axis(b));
            let rule = |u: Option<Vec2>, c: Option<Point>, line_from: Option<Point>| -> Option<Handle> {
                let c = c?;
                let len = c.distance(p);
                let Some(u) = u else {
                    // A handle of no length stays that way.
                    return Some(Handle { dir: Dir::Locked(Vec2::ZERO), len: 0.0, len0: 0.0 });
                };
                let dir = if axis(u) || !smooth {
                    Dir::Locked(u)
                } else if let Some(e) = line_from.and_then(|q| unit(p - q)) {
                    Dir::Follow(e.cross(u), e.dot(u))
                } else if both_turn {
                    Dir::Turn(u)
                } else {
                    Dir::Locked(u)
                };
                Some(Handle { dir, len, len0: len })
            };
            // The in handle follows the line leaving the node, and the other way round.
            let line_out = segs[i].0.is_none().then_some(pos[next]);
            let line_in = segs[prev].0.is_none().then_some(pos[prev]);
            let inh = rule(u_in, c_in, line_out);
            let outh = rule(u_out, c_out, line_in);
            let cap = max_move.min(CHORD_PART * chord(prev).min(chord(i)));
            nodes.push(Node { p, p0: p, cap, inside: kurbo::Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY), turn: 0.0, inh, outh, lambda: 0.0, active: true });
        }
        // A handle that follows a line swings when either end of the line
        // moves; keep that swing small where the line is short.
        for i in 0..n {
            let next = (i + 1) % n;
            if segs[i].0.is_some() {
                continue;
            }
            let follower = |h: Option<Handle>| match h {
                Some(Handle { dir: Dir::Follow(..), len0, .. }) => len0 * LEN_RANGE.1,
                _ => 0.0,
            };
            let reach = follower(nodes[i].inh).max(follower(nodes[next].outh));
            if reach > 0.0 {
                let cap = SWING * chord(i) / reach;
                nodes[i].cap = nodes[i].cap.min(cap);
                nodes[next].cap = nodes[next].cap.min(cap);
            }
        }
        let mut contour = Contour { nodes, implicit_close, inner: Vec::new() };
        contour.inner = (0..n).map(|i| inner_extrema(&contour.seg(i))).collect();
        Some(contour)
    }

    fn write(&self, path: &mut BezPath) {
        let n = self.nodes.len();
        path.push(PathEl::MoveTo(self.nodes[0].p));
        for i in 0..n {
            if self.implicit_close && i == n - 1 {
                break;
            }
            path.push(match self.seg(i) {
                Seg::Line(_, b) => PathEl::LineTo(b),
                Seg::Cubic(_, c1, c2, b) => PathEl::CurveTo(c1, c2, b),
            });
        }
        path.push(PathEl::ClosePath);
    }
}

/// One subpath of the input: modelled (an index into the contours), or kept
/// as it came.
pub(super) enum Sub {
    Model(usize),
    Kept(Vec<PathEl>),
}

/// Split a path into its subpaths and model each one that can be.
pub(super) fn parse(path: &BezPath, max_move: f64) -> (Vec<Contour>, Vec<Sub>) {
    let els = path.elements();
    let (mut contours, mut subs) = (Vec::new(), Vec::new());
    let mut start = 0;
    for k in 1..=els.len() {
        if k == els.len() || matches!(els[k], PathEl::MoveTo(_)) {
            let part = &els[start..k];
            let closed = matches!(part.last(), Some(PathEl::ClosePath));
            match Contour::parse(part, max_move).filter(|_| closed) {
                Some(c) => {
                    subs.push(Sub::Model(contours.len()));
                    contours.push(c);
                }
                None => subs.push(Sub::Kept(part.to_vec())),
            }
            start = k;
        }
    }
    (contours, subs)
}

pub(super) fn write(contours: &[Contour], subs: &[Sub]) -> BezPath {
    let mut path = BezPath::new();
    for sub in subs {
        match sub {
            Sub::Model(i) => contours[*i].write(&mut path),
            Sub::Kept(els) => els.iter().for_each(|el| path.push(*el)),
        }
    }
    path
}
