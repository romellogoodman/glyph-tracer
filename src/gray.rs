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
        if !(sigma > 0.0 && sigma.is_finite()) || self.ink.is_empty() {
            return self.clone();
        }
        let sigma = sigma.min(self.width.max(self.height) as f32);
        let r = (sigma * 3.0).ceil() as i64;
        let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        let (w, h) = (self.width as i64, self.height as i64);
        let mut tmp = vec![0.0f32; self.ink.len()];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let sx = (x + i as i64 - r).clamp(0, w - 1);
                    acc += kv * self.ink[(y * w + sx) as usize];
                }
                tmp[(y * w + x) as usize] = acc;
            }
        }
        let mut out = vec![0.0f32; self.ink.len()];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let sy = (y + i as i64 - r).clamp(0, h - 1);
                    acc += kv * tmp[(sy * w + x) as usize];
                }
                out[(y * w + x) as usize] = acc;
            }
        }
        Gray { width: self.width, height: self.height, ink: out }
    }

    /// Otsu's threshold on the 8-bit histogram, returned in ink units (0..1).
    /// Pixels with ink above the result are ink.
    pub fn otsu(&self) -> f32 {
        let mut hist = [0u64; 256];
        for &v in &self.ink {
            hist[(v.clamp(0.0, 1.0) * 255.0).round() as usize] += 1;
        }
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
}
