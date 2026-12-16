//! Cubics the fitter has already worked out.
//!
//! `merge` asks for one cubic across knots the curve fitter put in, and the
//! curve fitter put them in because one cubic across that very stretch did
//! not hold. The same least-squares fit, the costliest thing the fitter
//! does, was being run again to learn the same thing. It is kept here
//! instead, under everything it depends on.

use super::Fitter;
use super::cubic::{Trial, fit_one};
use super::outline::Knot;
use kurbo::{Point, Vec2};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// What `fit_one` is given, apart from what is the same for a whole
/// contour: the points are the two knots with the ring's vertices between
/// them, so where they start and how many there are says which.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    /// The ring vertex the first knot stands on, counted from the ring's start.
    start: usize,
    count: usize,
    /// The knots' positions and directions, bit for bit.
    ends: [u64; 8],
    /// Which of the two directions are given.
    given: (bool, bool),
}

#[derive(Default)]
pub(super) struct Fits {
    known: RefCell<HashMap<Key, Trial, BuildHasherDefault<Mix>>>,
}

impl Fitter<'_> {
    /// `cubic::fit_one` for the points of the stretch from knot `ka` to knot
    /// `kb`, which `pts` must be (`Fitter::points`, or a part of it cut at a
    /// new knot as `fit_rec` does).
    pub(super) fn fit_one(&self, pts: &[Point], ka: &Knot, kb: &Knot) -> Trial {
        let (n, m) = (self.ring.n, pts.len());
        debug_assert!(pts[0] == ka.pos && pts[m - 1] == kb.pos, "the stretch ends at its knots");
        debug_assert!(
            pts[1..m - 1].iter().enumerate().all(|(j, p)| *p == self.ring.p[ka.i % n + 1 + j]),
            "between the knots are the ring's vertices"
        );
        let bits = |v: Vec2| [v.x.to_bits(), v.y.to_bits()];
        let (p0, p3) = (bits(ka.pos.to_vec2()), bits(kb.pos.to_vec2()));
        let (t1, t2) = (bits(ka.tan.unwrap_or_default()), bits(kb.tan.unwrap_or_default()));
        let key = Key {
            start: ka.i % n,
            count: m,
            ends: [p0[0], p0[1], p3[0], p3[1], t1[0], t1[1], t2[0], t2[1]],
            given: (ka.tan.is_some(), kb.tan.is_some()),
        };
        if let Some(trial) = self.fits.known.borrow().get(&key) {
            return *trial;
        }
        let trial = fit_one(self.opts.tolerance, self.w, pts, ka.tan, kb.tan);
        self.fits.known.borrow_mut().insert(key, trial);
        trial
    }
}

/// A hasher for keys that are a handful of whole words: multiply and fold.
/// The table compares whole keys, so only its speed rests on this.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }

    fn write_u64(&mut self, v: u64) {
        let x = (self.0 ^ v) as u128 * 0x9e37_79b9_7f4a_7c15_u128;
        self.0 = (x as u64 ^ (x >> 64) as u64).rotate_left(23);
    }

    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }

    fn write_u8(&mut self, v: u8) {
        self.write_u64(v as u64);
    }
}
