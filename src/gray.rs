//! A scan crop as an ink field: 0.0 = white paper, 1.0 = black ink.
//!
//! [`Gray`] is the tracer's only image type. Loading turns any PNG or JPEG
//! into ink; the rest of the module is the little image processing the
//! tracer needs (a blur, and where paper and ink sit on the gray scale).

use anyhow::{Context, Result};
use std::path::Path;

/// A grayscale image held as ink: one `f32` per pixel, 0.0 for white paper
/// and 1.0 for black ink, in row-major order.
///
/// Every stage of the tracer reads its pixels through this type. It can be
/// built from an image file ([`Gray::load`]), from encoded bytes
/// ([`Gray::from_bytes`]), or filled in by hand:
///
/// ```
/// use glyph_tracer::gray::Gray;
///
/// let mut img = Gray::new(4, 2);
/// img.ink[1] = 1.0; // pixel (1, 0) is black
/// assert_eq!(img.get(1, 0), 1.0);
/// assert_eq!(img.get(-1, 0), 0.0); // outside the image is paper
/// ```
#[derive(Clone, Debug)]
pub struct Gray {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Row-major, `width * height` values of ink in 0..=1.
    pub ink: Vec<f32>,
}

impl Gray {
    /// A `width` x `height` image of blank paper (all ink 0).
    pub fn new(width: usize, height: usize) -> Self {
        Gray { width, height, ink: vec![0.0; width * height] }
    }

    /// Load a PNG or JPEG file. See [`Gray::from_bytes`] for how color,
    /// bit depth and transparency are turned into ink.
    pub fn load(path: &Path) -> Result<Self> {
        let im = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self::from_image(&im))
    }

    /// Decode PNG or JPEG bytes.
    ///
    /// Ink is `1 - luma`: color is reduced to luminance, 8-bit images at
    /// 8 bits and 16-bit images at 16. Transparent pixels are paper: an image
    /// with an alpha channel is laid over white first, so a letter cut out
    /// on a transparent ground traces the same as one on white.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let im = image::load_from_memory(bytes).context("decoding image")?;
        Ok(Self::from_image(&im))
    }

    fn from_image(im: &image::DynamicImage) -> Self {
        use image::DynamicImage::*;
        let (width, height) = (im.width() as usize, im.height() as usize);
        let alpha = im.color().has_alpha();
        let deep = !matches!(im, ImageLuma8(_) | ImageLumaA8(_) | ImageRgb8(_) | ImageRgba8(_));
        let ink: Vec<f32> = match (alpha, deep) {
            // The plain 8-bit case is kept exactly as it has always been, so
            // 8-bit scans give the same outline from one release to the next.
            (false, false) => im.to_luma8().as_raw().iter().map(|&v| 1.0 - v as f32 / 255.0).collect(),
            (false, true) => im.to_luma16().as_raw().iter().map(|&v| 1.0 - v as f32 / 65535.0).collect(),
            // Over white, a pixel's ink is its own ink times its opacity.
            (true, false) => im
                .to_luma_alpha8()
                .as_raw()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[luma, alpha]| (1.0 - luma as f32 / 255.0) * (alpha as f32 / 255.0))
                .collect(),
            (true, true) => im
                .to_luma_alpha16()
                .as_raw()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[luma, alpha]| (1.0 - luma as f32 / 65535.0) * (alpha as f32 / 65535.0))
                .collect(),
        };
        Gray { width, height, ink }
    }

    /// Save as an 8-bit grayscale PNG (ink 1 is black). Ink outside 0..=1 is clamped.
    pub fn save(&self, path: &Path) -> Result<()> {
        let buf: Vec<u8> = self.ink.iter().map(|&v| (255.0 * (1.0 - v.clamp(0.0, 1.0))).round() as u8).collect();
        image::GrayImage::from_raw(self.width as u32, self.height as u32, buf)
            .context("buffer size")?
            .save(path)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Ink at pixel (x, y); anything outside the image is paper (0).
    #[inline]
    pub fn get(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            0.0
        } else {
            self.ink[y as usize * self.width + x as usize]
        }
    }

    /// Separable Gaussian blur with a standard deviation of `sigma` pixels;
    /// edges are extended by clamping. A `sigma` that is zero, negative or
    /// not finite returns a copy, and one larger than the image is taken as
    /// the image's longer side (past that there is nothing left to blur).
    pub fn blur(&self, sigma: f32) -> Gray {
        let mut out = vec![0.0f32; self.ink.len()];
        self.blur_into(sigma, &mut out, self.width, 0);
        Gray { width: self.width, height: self.height, ink: out }
    }

    /// [`Gray::blur`], written into a larger image: row `y` goes to
    /// `dst[origin + y * stride..]`. `dst` must hold zeros there.
    pub(crate) fn blur_into(&self, sigma: f32, dst: &mut [f32], stride: usize, origin: usize) {
        let (w, h) = (self.width, self.height);
        if self.ink.is_empty() {
            return;
        }
        if !(sigma > 0.0 && sigma.is_finite()) {
            for (y, row) in self.ink.chunks_exact(w).enumerate() {
                dst[origin + y * stride..][..w].copy_from_slice(row);
            }
            return;
        }
        let sigma = sigma.min(w.max(h) as f32);
        let r = (sigma * 3.0).ceil() as i64;
        let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        // Every pixel is the same sum in the same order, tap by tap from the
        // first: `0 + k[0] v[0] + k[1] v[1] + ...`. The loops below run over
        // taps outside and pixels inside, so that a row is added to a row,
        // which a compiler can do several pixels at a time; the order within
        // each pixel's sum, and so every bit of the result, is unchanged.
        let r = r as usize;
        // Along the rows. Pixels within `r` of either end read past it and
        // take the end pixel instead.
        let inner = if w > 2 * r { r..w - r } else { 0..0 };
        let along = |src: &[f32], dst: &mut [f32]| {
            dst.fill(0.0);
            for (i, kv) in k.iter().enumerate().filter(|_| !inner.is_empty()) {
                for (d, v) in dst[inner.clone()].iter_mut().zip(&src[i..]) {
                    *d += kv * v;
                }
            }
            for x in (0..inner.start).chain(inner.end..w) {
                let mut acc = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let sx = (x + i).saturating_sub(r).min(w - 1);
                    acc += kv * src[sx];
                }
                dst[x] = acc;
            }
        };
        // Down the columns, a whole row at a time. A row of the result reads
        // the rows blurred along within `r` of it and no others, so only
        // those are kept: row `s` is in slot `s % taps` until row
        // `s + taps` takes its place.
        let taps = k.len();
        let mut kept = vec![0.0f32; taps.min(h) * w];
        let mut ready = 0;
        for y in 0..h {
            while ready <= (y + r).min(h - 1) {
                along(&self.ink[ready * w..][..w], &mut kept[ready % taps * w..][..w]);
                ready += 1;
            }
            let out = &mut dst[origin + y * stride..][..w];
            for (i, kv) in k.iter().enumerate() {
                let sy = (y + i).saturating_sub(r).min(h - 1);
                for (d, v) in out.iter_mut().zip(&kept[sy % taps * w..][..w]) {
                    *d += kv * v;
                }
            }
        }
    }

    /// Otsu's threshold on the 8-bit histogram, returned in ink units (0..1).
    /// Pixels with ink above the result are ink.
    pub fn otsu(&self) -> f32 {
        let bin = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as usize;
        let mut hist = [0u64; 256];
        match self.eight_bit() {
            Some(scan) => hist = scan.tally(bin).0,
            None => self.ink.iter().for_each(|&v| hist[bin(v)] += 1),
        }
        Self::otsu_of(&hist)
    }

    /// Otsu's threshold from the histogram, as a bin.
    fn otsu_of(hist: &[u64; 256]) -> f32 {
        let total: u64 = hist.iter().sum();
        let sum_all: f64 = hist.iter().enumerate().map(|(i, &h)| i as f64 * h as f64).sum();
        let (mut sum_b, mut w_b) = (0.0f64, 0u64);
        let (mut best_t, mut best_var) = (128usize, -1.0f64);
        for (t, &count) in hist.iter().enumerate() {
            w_b += count;
            if w_b == 0 {
                continue;
            }
            let w_f = total - w_b;
            if w_f == 0 {
                break;
            }
            sum_b += t as f64 * count as f64;
            let m_b = sum_b / w_b as f64;
            let m_f = (sum_all - sum_b) / w_f as f64;
            let var = w_b as f64 * w_f as f64 * (m_b - m_f) * (m_b - m_f);
            if var > best_var {
                best_var = var;
                best_t = t;
            }
        }
        (best_t as f32 + 0.5) / 255.0
    }

    /// Typical paper and ink values: the means of the pixels below and above
    /// the Otsu threshold. Returns (paper, ink) in ink units.
    pub fn levels(&self) -> (f32, f32) {
        Counted::new(self).levels()
    }

    fn levels_from(&self, scan: Option<&EightBit>) -> (f32, f32) {
        if let Some(scan) = scan {
            // One pass has counted the pixels; nothing below reads them again.
            let t = Self::otsu_of(&scan.tally(|v| (v.clamp(0.0, 1.0) * 255.0).round() as usize).0);
            let (n, sum) = scan.tally(|v| (v > t) as usize);
            return ((sum[0] / n[0].max(1) as f64) as f32, (sum[1] / n[1].max(1) as f64) as f32);
        }
        let t = self.otsu();
        let (mut lo, mut nlo, mut hi, mut nhi) = (0.0f64, 0u64, 0.0f64, 0u64);
        for &v in &self.ink {
            if v > t {
                hi += v as f64;
                nhi += 1;
            } else {
                lo += v as f64;
                nlo += 1;
            }
        }
        ((lo / nlo.max(1) as f64) as f32, (hi / nhi.max(1) as f64) as f32)
    }

    /// The image as counts of the 256 values an 8-bit scan loads as, when
    /// every pixel is one of them and the sums below can be had exactly.
    ///
    /// This is for the passes that only add pixels up (`otsu`, `levels`, and
    /// the same in `refine`). Adding f32 values one by one in f64 gives a
    /// result that depends on their order, so in general those passes have
    /// to walk the image the way they always have. But every ink value an
    /// 8-bit scan can hold is a whole multiple of 2^-32, and while the total
    /// stays under 2^53 such multiples no partial sum is rounded at all,
    /// whatever the order. The count of each value then gives the very same
    /// sum, bit for bit, and one cheap pass does for all of them.
    pub(crate) fn eight_bit(&self) -> Option<EightBit> {
        let values: [f32; 256] = std::array::from_fn(EightBit::ink);
        // Four tables, so that a run of equal pixels (paper) is not one long
        // chain of additions to the same counter.
        let mut count = [[0u32; 256]; 4];
        // Counts the pixel; true when it is not exactly a gray level's value
        // (NaN and anything out of range among them).
        let see = |v: f32, count: &mut [u32; 256]| {
            let level = (((1.0 - v) * 255.0 + 0.5) as usize).min(255);
            count[level] = count[level].wrapping_add(1);
            values[level].to_bits() != v.to_bits()
        };
        // (In blocks, to give up early on an image that is something else.)
        for block in self.ink.chunks(1 << 14) {
            let (quads, rest) = block.as_chunks::<4>();
            let [a, b, c, d] = &mut count;
            let mut other = false;
            for q in quads {
                other |= see(q[0], a) | see(q[1], b) | see(q[2], c) | see(q[3], d);
            }
            for &v in rest {
                other |= see(v, a);
            }
            if other {
                return None;
            }
        }
        if self.ink.len() as u64 > u32::MAX as u64 {
            return None;
        }
        let count: [u64; 256] = std::array::from_fn(|u| count.iter().map(|lane| lane[u] as u64).sum());
        let total: u128 = (0..256).map(|u| count[u] as u128 * EightBit::units(u) as u128).sum();
        (total < 1 << 53).then_some(EightBit { count })
    }
}

/// An image together with the count of its gray levels, made the first
/// time a stage of the trace asks and at most once (`Gray::eight_bit`).
pub(crate) struct Counted<'a> {
    pub(crate) img: &'a Gray,
    scan: std::cell::OnceCell<Option<EightBit>>,
}

impl<'a> Counted<'a> {
    pub(crate) fn new(img: &'a Gray) -> Self {
        Counted { img, scan: std::cell::OnceCell::new() }
    }

    pub(crate) fn scan(&self) -> Option<&EightBit> {
        self.scan.get_or_init(|| self.img.eight_bit()).as_ref()
    }

    /// `Gray::levels`.
    pub(crate) fn levels(&self) -> (f32, f32) {
        self.img.levels_from(self.scan())
    }
}

/// See [`Gray::eight_bit`]: how many pixels there are of each 8-bit gray level.
pub(crate) struct EightBit {
    /// By gray level: 0 is black, 255 white.
    count: [u64; 256],
}

impl EightBit {
    /// The ink of a gray level, as `Gray::from_bytes` computes it.
    fn ink(level: usize) -> f32 {
        1.0 - level as f32 / 255.0
    }

    /// The same as a whole number of 2^-32s.
    fn units(level: usize) -> u64 {
        (Self::ink(level) as f64 * 4294967296.0) as u64
    }

    /// The pixels shared out among bins by their ink: the number in each
    /// bin and the sum of their ink, exactly what adding them up one by one
    /// in f64 gives. `bin_of` must return less than 256.
    pub(crate) fn tally(&self, bin_of: impl Fn(f32) -> usize) -> ([u64; 256], [f64; 256]) {
        let (mut n, mut units) = ([0u64; 256], [0u64; 256]);
        for (level, &count) in self.count.iter().enumerate() {
            let bin = bin_of(Self::ink(level));
            n[bin] += count;
            units[bin] += count * Self::units(level);
        }
        (n, units.map(|u| u as f64 / 4294967296.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blur written the plain way, one pixel at a time: what `blur` must
    /// equal to the last bit.
    fn blur_plainly(img: &Gray, sigma: f32) -> Vec<f32> {
        let sigma = sigma.min(img.width.max(img.height) as f32);
        let r = (sigma * 3.0).ceil() as i64;
        let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        let (w, h) = (img.width as i64, img.height as i64);
        let pass = |src: &[f32], dx: i64, dy: i64| -> Vec<f32> {
            let mut out = vec![0.0f32; src.len()];
            for y in 0..h {
                for x in 0..w {
                    let mut acc = 0.0;
                    for (i, kv) in k.iter().enumerate() {
                        let o = i as i64 - r;
                        let (sx, sy) = ((x + dx * o).clamp(0, w - 1), (y + dy * o).clamp(0, h - 1));
                        acc += kv * src[(sy * w + sx) as usize];
                    }
                    out[(y * w + x) as usize] = acc;
                }
            }
            out
        };
        pass(&pass(&img.ink, 1, 0), 0, 1)
    }

    /// `otsu` and `levels` written the plain way, pixel by pixel.
    fn otsu_plainly(img: &Gray) -> f32 {
        let mut hist = [0u64; 256];
        for &v in &img.ink {
            hist[(v.clamp(0.0, 1.0) * 255.0).round() as usize] += 1;
        }
        Gray::otsu_of(&hist)
    }

    fn levels_plainly(img: &Gray) -> (f32, f32) {
        let t = otsu_plainly(img);
        let (mut lo, mut nlo, mut hi, mut nhi) = (0.0f64, 0u64, 0.0f64, 0u64);
        for &v in &img.ink {
            if v > t {
                hi += v as f64;
                nhi += 1;
            } else {
                lo += v as f64;
                nlo += 1;
            }
        }
        ((lo / nlo.max(1) as f64) as f32, (hi / nhi.max(1) as f64) as f32)
    }

    #[test]
    fn every_gray_level_is_a_whole_number_of_units() {
        for level in 0..256 {
            let ink = EightBit::ink(level);
            assert_eq!(EightBit::units(level) as f64 / 4294967296.0, ink as f64, "level {level}");
            // And the pass that counts them finds each one.
            let img = Gray { width: 1, height: 1, ink: vec![ink] };
            let scan = img.eight_bit().expect("a gray level");
            assert_eq!(scan.count[level], 1, "level {level}");
        }
    }

    #[test]
    fn levels_of_an_eight_bit_scan_are_the_plain_ones_to_the_last_bit() {
        let mut seed = 0x9e3779b97f4a7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for (w, h, dark) in [(1, 1, 2), (7, 5, 2), (64, 64, 3), (257, 131, 5), (640, 480, 2), (640, 480, 40)] {
            // Paper with texture, ink with mottle, in the given proportion.
            let ink: Vec<f32> = (0..w * h)
                .map(|_| {
                    let r = next();
                    let level = if r % 64 < dark { 10 + (r >> 8) % 60 } else { 190 + (r >> 8) % 66 };
                    1.0 - level as u8 as f32 / 255.0
                })
                .collect();
            let img = Gray { width: w, height: h, ink };
            assert!(img.eight_bit().is_some(), "{w} x {h}");
            assert_eq!(img.otsu().to_bits(), otsu_plainly(&img).to_bits(), "{w} x {h}");
            let (fast, plain) = (img.levels(), levels_plainly(&img));
            assert_eq!((fast.0.to_bits(), fast.1.to_bits()), (plain.0.to_bits(), plain.1.to_bits()), "{w} x {h}");
        }
    }

    #[test]
    fn an_image_that_is_not_an_eight_bit_scan_is_added_up_the_plain_way() {
        for odd in [0.5f32, 1e-3, -0.0, -0.25, 1.5, f32::NAN, f32::INFINITY] {
            let mut img = Gray::new(9, 9);
            img.ink[40] = 1.0;
            img.ink[41] = odd;
            assert!(img.eight_bit().is_none(), "{odd}");
            let (fast, plain) = (img.levels(), levels_plainly(&img));
            assert_eq!((fast.0.to_bits(), fast.1.to_bits()), (plain.0.to_bits(), plain.1.to_bits()), "{odd}");
        }
        // All black and large: more ink than can be summed without rounding.
        let img = Gray { width: 2048, height: 1100, ink: vec![1.0; 2048 * 1100] };
        assert!(img.eight_bit().is_none());
    }

    #[test]
    fn blur_is_the_plain_sum_to_the_last_bit() {
        let mut seed = 0x2545f4914f6cdd1du64;
        for (w, h) in [(1, 1), (1, 9), (9, 1), (2, 3), (4, 4), (5, 7), (17, 3), (40, 31), (64, 64)] {
            let mut img = Gray::new(w, h);
            for v in img.ink.iter_mut() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *v = (seed >> 40) as f32 / (1u64 << 24) as f32;
            }
            for sigma in [0.3, 0.6, 1.0, 2.5, 100.0] {
                let (fast, plain) = (img.blur(sigma), blur_plainly(&img, sigma));
                let same = fast.ink.iter().zip(&plain).all(|(a, b)| a.to_bits() == b.to_bits());
                assert!(same, "{w} x {h}, sigma {sigma}");
            }
        }
    }
}
