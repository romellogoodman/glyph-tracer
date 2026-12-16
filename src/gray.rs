//! A scan crop as an ink field: 0.0 = white paper, 1.0 = black ink.

use anyhow::{Context, Result};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Gray {
    pub width: usize,
    pub height: usize,
    /// Row-major, `width * height` values of ink in 0..=1.
    pub ink: Vec<f32>,
}

impl Gray {
    pub fn new(width: usize, height: usize) -> Self {
        Gray { width, height, ink: vec![0.0; width * height] }
    }

    /// Load any PNG/JPEG as 8-bit luminance; ink = 1 - luma / 255.
    pub fn load(path: &Path) -> Result<Self> {
        let im = image::open(path).with_context(|| format!("reading {}", path.display()))?.to_luma8();
        let (width, height) = (im.width() as usize, im.height() as usize);
        let ink = im.as_raw().iter().map(|&v| 1.0 - v as f32 / 255.0).collect();
        Ok(Gray { width, height, ink })
    }

    /// Decode PNG or JPEG bytes; ink = 1 - luma / 255.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let im = image::load_from_memory(bytes).context("decoding image")?.to_luma8();
        let (width, height) = (im.width() as usize, im.height() as usize);
        let ink = im.as_raw().iter().map(|&v| 1.0 - v as f32 / 255.0).collect();
        Ok(Gray { width, height, ink })
    }

    /// Save as 8-bit grayscale PNG (ink 1 -> black).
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

    /// Separable Gaussian blur; edges are extended by clamping. sigma <= 0 returns a copy.
    pub fn blur(&self, sigma: f32) -> Gray {
        if sigma <= 0.0 {
            return self.clone();
        }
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
        for t in 0..256 {
            w_b += hist[t];
            if w_b == 0 {
                continue;
            }
            let w_f = total - w_b;
            if w_f == 0 {
                break;
            }
            sum_b += t as f64 * hist[t] as f64;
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
