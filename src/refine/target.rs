//! What the outline's coverage is compared with: the scan, per pixel, as the
//! coverage a sharp edge at the same place would give.
//!
//! A scanned edge is a ramp two or three pixels wide; exact-area coverage of
//! an outline is a ramp exactly one pixel wide. Comparing the two directly
//! has a minimum that depends on where the edge falls on the pixel grid: the
//! pixel the edge crosses is matched best with the edge at about 0.4 of its
//! true distance from that pixel's centre, so every horizontal and vertical
//! edge is pulled toward the middle of a pixel, by up to a third of a pixel.
//! (On the corpus that is what happens: see `refine_probe` in `tests`.)
//!
//! The scan is therefore put through the one monotone curve that turns its
//! ramp into the coverage ramp. With the scan's ramp modelled as a Gaussian
//! edge of width `sigma` (measured on the glyph, `estimate_sigma`), a pixel
//! whose normalised ink is `s` lies `sigma * probit(s)` pixels inside the
//! edge, and a sharp edge there covers `0.5 +` that much of it:
//!
//! ```text
//! target = clamp(0.5 + sigma * (probit(s) - probit(s_level)), 0, 1)
//! ```
//!
//! The curve is fixed at 0.5 where the scan is at the contour level, so the
//! edge it asks for is the same iso-line `contour` traces: only how the pixels
//! around it are weighed changes. It is applied pixel by pixel; nothing is
//! deconvolved, and paper texture below the ramp and mottle above it clamp to
//! 0 and 1. Normalised ink is `(v - paper) / (ink - paper)` with the levels
//! of `Gray::levels`, as in `eval::score`.
//!
//! A sigma that is too small leaves some of the pull toward pixel centres;
//! one that is too large pushes edges to pixel boundaries instead. The
//! probe shows both, and that the measured width does neither.

use crate::gray::{Counted, Gray};
use std::sync::OnceLock;

/// Entries in the scan-to-coverage table.
const LUT: usize = 512;
/// Pixels farther than this from mask ink (Chebyshev) are left out.
const MASK_REACH: i64 = 3;
/// The ramp width used when the glyph gives too few clean edge samples.
const DEFAULT_SIGMA: f32 = 0.8;
const SIGMA_RANGE: (f32, f32) = (0.35, 2.5);

/// The standard normal CDF minus one half, for x >= 0 (Abramowitz and Stegun
/// 7.1.26, absolute error under 1e-7 on erf).
fn half_phi(x: f64) -> f64 {
    let z = x / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let poly = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    0.5 * (1.0 - poly * (-z * z).exp())
}

/// The inverse of the standard normal CDF, from a table of `half_phi`.
/// Clamped to about +-4.
pub(super) fn probit(p: f64) -> f64 {
    const STEP: f64 = 0.01;
    const N: usize = 401;
    static TABLE: OnceLock<Vec<f64>> = OnceLock::new();
    let table = TABLE.get_or_init(|| (0..N).map(|k| half_phi(k as f64 * STEP)).collect());
    let q = (p - 0.5).abs().min(table[N - 1]);
    let k = table.partition_point(|&v| v <= q).clamp(1, N - 1);
    let (a, b) = (table[k - 1], table[k]);
    let x = (k - 1) as f64 * STEP + if b > a { STEP * (q - a) / (b - a) } else { 0.0 };
    if p < 0.5 { -x } else { x }
}

/// `Gray::levels` (the means of the pixels below and above the Otsu
/// threshold) in one pass over the image instead of two: the histogram
/// keeps each bin's sum beside its count.
pub(super) fn levels(src: &Counted) -> (f32, f32) {
    let img = src.img;
    let bin_of = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as usize;
    let mut count = [0u32; 256];
    let mut sum = [0.0f64; 256];
    if let Some(scan) = src.scan() {
        // An 8-bit scan has been counted value by value, and gives the sums
        // the loop below would, to the last bit (`Gray::eight_bit`).
        let (n, exact) = scan.tally(bin_of);
        (count, sum) = (n.map(|c| c as u32), exact);
    } else {
        for &v in &img.ink {
            let bin = bin_of(v);
            count[bin] += 1;
            sum[bin] += v as f64;
        }
    }
    let total: u64 = count.iter().map(|&c| c as u64).sum();
    let sum_all: f64 = count.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut sum_b, mut w_b) = (0.0f64, 0u64);
    let (mut best_t, mut best_var) = (128usize, -1.0f64);
    for (t, &c) in count.iter().enumerate() {
        w_b += c as u64;
        if w_b == 0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0 {
            break;
        }
        sum_b += t as f64 * c as f64;
        let (m_b, m_f) = (sum_b / w_b as f64, (sum_all - sum_b) / w_f as f64);
        let var = w_b as f64 * w_f as f64 * (m_b - m_f) * (m_b - m_f);
        if var > best_var {
            best_var = var;
            best_t = t;
        }
    }
    // A pixel is ink when its value is above (best_t + 0.5) / 255, which is
    // when its bin is above best_t.
    let (lo, n_lo) = (0..=best_t).fold((0.0, 0u64), |a, t| (a.0 + sum[t], a.1 + count[t] as u64));
    let (hi, n_hi) = (best_t + 1..256).fold((0.0, 0u64), |a, t| (a.0 + sum[t], a.1 + count[t] as u64));
    ((lo / n_lo.max(1) as f64) as f32, (hi / n_hi.max(1) as f64) as f32)
}

pub(super) struct Target<'a> {
    img: &'a Gray,
    mask: Option<&'a Gray>,
    paper: f32,
    inv_span: f32,
    lut: Vec<f32>,
    /// Per pixel: 0 not asked yet, `LEFT_OUT` not part of the objective,
    /// else the target coverage plus `KNOWN`. (Zero for "not asked" lets the
    /// buffer come zeroed from the allocator, untouched where no edge goes.)
    cache: Vec<f32>,
    /// The ramp width the table was built for; 0 for the raw scan.
    pub sigma: f32,
}

const LEFT_OUT: f32 = -1.0;
const KNOWN: f32 = 1.0;

impl<'a> Target<'a> {
    /// `level` is the contour's iso-level in ink units. `ramp_sigma`: the ramp
    /// width in pixels, `None` to measure it on `edge` (image indices of
    /// pixels the outline crosses); 0 compares with the raw scan.
    pub(super) fn new(src: &Counted<'a>, mask: Option<&'a Gray>, level: f32, ramp_sigma: Option<f32>, edge: &[usize]) -> Self {
        let img = src.img;
        let (paper, ink) = levels(src);
        let inv_span = 1.0 / (ink - paper).max(1e-3);
        let s_level = (((level - paper) * inv_span) as f64).clamp(0.05, 0.95);
        let mut t = Target { img, mask, paper, inv_span, lut: Vec::new(), cache: vec![0.0; img.ink.len()], sigma: 0.0 };
        let sigma = match ramp_sigma {
            Some(b) => b.max(0.0),
            None => t.estimate_sigma(s_level as f32, edge),
        };
        t.sigma = sigma;
        let z_level = probit(s_level);
        t.lut = (0..=LUT)
            .map(|k| {
                let s = k as f64 / LUT as f64;
                let v = if sigma > 0.0 { 0.5 + sigma as f64 * (probit(s) - z_level) } else { 0.5 + s - s_level };
                v.clamp(0.0, 1.0) as f32
            })
            .collect();
        t
    }

    /// The scan at pixel `i` as a share of the way from paper to ink, 0..1.
    #[inline]
    fn scan(&self, i: usize) -> f32 {
        ((self.img.ink[i] - self.paper) * self.inv_span).clamp(0.0, 1.0)
    }

    /// The target coverage of pixel `i`, or `None` when the pixel is not
    /// part of the objective (too far from the mask's ink).
    #[inline]
    pub(super) fn at(&mut self, i: usize) -> Option<f32> {
        let v = self.cache[i];
        if v == 0.0 {
            return self.fill(i);
        }
        (v > 0.0).then_some(v - KNOWN)
    }

    #[cold]
    fn fill(&mut self, i: usize) -> Option<f32> {
        let v = if self.near_mask(i) {
            let pos = self.scan(i) * LUT as f32;
            let k = (pos as usize).min(LUT - 1);
            let f = pos - k as f32;
            KNOWN + self.lut[k] + f * (self.lut[k + 1] - self.lut[k])
        } else {
            LEFT_OUT
        };
        self.cache[i] = v;
        (v > 0.0).then_some(v - KNOWN)
    }

    fn near_mask(&self, i: usize) -> bool {
        let Some(mask) = self.mask else { return true };
        let (w, h) = (mask.width as i64, mask.height as i64);
        let (x, y) = ((i % self.img.width) as i64, (i / self.img.width) as i64);
        for yy in (y - MASK_REACH).max(0)..=(y + MASK_REACH).min(h - 1) {
            let row = (yy * w) as usize;
            for xx in (x - MASK_REACH).max(0)..=(x + MASK_REACH).min(w - 1) {
                if mask.ink[row + xx as usize] > 0.5 {
                    return true;
                }
            }
        }
        false
    }

    /// The width of the scan's edge ramp, as the sigma of a Gaussian edge.
    ///
    /// Taken at pixels the outline crosses whose value is near the level and
    /// whose ramp runs clear from paper to ink (so a hairline, which never
    /// reaches full ink, does not count). For a Gaussian edge with unit
    /// normal `n`, the central difference along the axis nearer to `n` is
    /// `phi(c / sigma) - 0.5` with `c` that component of `n`, which gives
    /// sigma per sample; the median is returned.
    fn estimate_sigma(&self, s_level: f32, edge: &[usize]) -> f32 {
        let (w, h) = (self.img.width as i64, self.img.height as i64);
        let s = |x: i64, y: i64| self.scan((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize);
        let step = (edge.len() / 400).max(1);
        let mut found: Vec<f32> = Vec::new();
        for &i in edge.iter().step_by(step) {
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            if x < 3 || y < 3 || x >= w - 3 || y >= h - 3 || (s(x, y) - s_level).abs() > 0.2 {
                continue;
            }
            let gx = 0.5 * (s(x + 1, y) - s(x - 1, y));
            let gy = 0.5 * (s(x, y + 1) - s(x, y - 1));
            let (g, far) = if gx.abs() >= gy.abs() { (gx, (s(x - 3, y), s(x + 3, y))) } else { (gy, (s(x, y - 3), s(x, y + 3))) };
            if far.0.min(far.1) > 0.15 || far.0.max(far.1) < 0.85 {
                continue;
            }
            let c = g.abs() / gx.hypot(gy).max(1e-6);
            let z = probit(0.5 + (g.abs() as f64).min(0.499));
            if z > 1e-3 {
                found.push((c as f64 / z) as f32);
            }
        }
        if found.len() < 8 {
            return DEFAULT_SIGMA;
        }
        let mid = found.len() / 2;
        let (_, m, _) = found.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        m.clamp(SIGMA_RANGE.0, SIGMA_RANGE.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_match_the_two_pass_version() {
        let mut img = Gray::new(40, 30);
        for (i, v) in img.ink.iter_mut().enumerate() {
            let (x, y) = ((i % 40) as f32, (i / 40) as f32);
            *v = (0.08 + 0.8 / (1.0 + (-(x - 17.3)).exp()) + 0.05 * (0.7 * y).sin()).clamp(0.0, 1.0);
        }
        let (want, got) = (img.levels(), levels(&Counted::new(&img)));
        assert!((want.0 - got.0).abs() < 1e-5 && (want.1 - got.1).abs() < 1e-5, "{want:?} vs {got:?}");
    }

    #[test]
    fn probit_inverts_the_normal_cdf() {
        for (p, z) in [(0.5, 0.0), (0.8413447, 1.0), (0.9772499, 2.0), (0.1586553, -1.0), (0.0227501, -2.0)] {
            assert!((probit(p) - z).abs() < 2e-3, "probit({p}) = {}, want {z}", probit(p));
        }
        assert!(probit(1.0) > 3.9 && probit(0.0) < -3.9);
    }
}
