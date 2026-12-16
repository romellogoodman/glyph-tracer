//! The control trace: potrace, run as a subprocess with Phantom Foundry's settings.

use anyhow::{Context, Result, anyhow, bail};
use kurbo::{BezPath, Point};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::gray::Gray;

/// Phantom Foundry's potrace arguments (potrace's defaults).
pub const ARGS: [&str; 6] = ["--turdsize", "2", "--alphamax", "1.0", "--opttolerance", "0.2"];

/// Parse an SVG written by `potrace --svg` into one path in image
/// coordinates (y down, pixels), applying the file's group transform.
///
/// Every `<path>` in the file is appended to the result; holes are subpaths
/// and stay subpaths. An SVG with no paths (a blank bitmap) gives an empty
/// path.
pub fn parse_svg(svg: &str) -> Result<BezPath> {
    let transform = match find_attr(svg, "<g", "transform") {
        Some(t) => parse_transform(t)?,
        None => Transform { tx: 0.0, ty: 0.0, sx: 1.0, sy: 1.0 },
    };
    let mut out = BezPath::new();
    let mut rest = svg;
    while let Some(at) = rest.find("<path") {
        let tag = &rest[at..];
        let end = tag.find('>').context("unterminated <path> tag")?;
        let d = attr_in_tag(&tag[..end], "d").context("<path> without a d attribute")?;
        parse_path_data(d, &transform, &mut out)?;
        rest = &tag[end..];
    }
    Ok(out)
}

/// Binarize `mask` at 0.5, run the `potrace` binary on it with [`ARGS`], and
/// return its outline in the mask's image coordinates.
pub fn trace(mask: &Gray) -> Result<BezPath> {
    parse_svg(&trace_svg(mask)?)
}

/// As [`trace`], but returns the SVG text potrace wrote.
pub fn trace_svg(mask: &Gray) -> Result<String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = format!("glyph-tracer-{}-{}.pbm", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let input = std::env::temp_dir().join(name);
    std::fs::write(&input, pbm(mask)).with_context(|| format!("writing {}", input.display()))?;
    let result = Command::new("potrace").arg("--svg").args(ARGS).arg(&input).args(["-o", "-"]).output();
    let _ = std::fs::remove_file(&input);
    let output = result.context("running potrace (is it installed and on PATH?)")?;
    if !output.status.success() {
        bail!("potrace failed: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    String::from_utf8(output.stdout).context("potrace wrote non-UTF-8 SVG")
}

/// True when the `potrace` binary can be run.
pub fn available() -> bool {
    Command::new("potrace").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// `mask` as a raw PBM (P4): one bit per pixel, 1 = black, rows padded to bytes.
fn pbm(mask: &Gray) -> Vec<u8> {
    let (w, h) = (mask.width, mask.height);
    let stride = w.div_ceil(8);
    let mut out = format!("P4\n{w} {h}\n").into_bytes();
    let header = out.len();
    out.resize(header + stride * h, 0);
    for y in 0..h {
        for x in 0..w {
            if mask.ink[y * w + x] >= 0.5 {
                out[header + y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

/// `translate(tx,ty) scale(sx,sy)`: a point p maps to (tx + sx * p.x, ty + sy * p.y).
struct Transform {
    tx: f64,
    ty: f64,
    sx: f64,
    sy: f64,
}

impl Transform {
    fn apply(&self, p: Point) -> Point {
        Point::new(self.tx + self.sx * p.x, self.ty + self.sy * p.y)
    }
}

/// The value of attribute `name` in the first tag that starts with `tag`.
fn find_attr<'a>(svg: &'a str, tag: &str, name: &str) -> Option<&'a str> {
    let mut rest = svg;
    while let Some(at) = rest.find(tag) {
        let t = &rest[at..];
        // "<g" must not match "<glyph" and the like.
        let boundary = t[tag.len()..].chars().next().is_some_and(|c| c.is_whitespace() || c == '>');
        let end = t.find('>')?;
        if boundary {
            return attr_in_tag(&t[..end], name);
        }
        rest = &t[tag.len()..];
    }
    None
}

/// The value of attribute `name` inside one tag's text.
fn attr_in_tag<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before_ok = rest[..at].chars().next_back().is_some_and(char::is_whitespace);
        let after = rest[at + name.len()..].trim_start();
        if before_ok && let Some(v) = after.strip_prefix('=') {
            let v = v.trim_start();
            let quote = v.chars().next()?;
            if quote == '"' || quote == '\'' {
                let v = &v[1..];
                return v.find(quote).map(|e| &v[..e]);
            }
        }
        rest = &rest[at + name.len()..];
    }
    None
}

/// A list of `translate(..)` and `scale(..)` in SVG order (the leftmost is
/// applied last).
fn parse_transform(s: &str) -> Result<Transform> {
    let mut t = Transform { tx: 0.0, ty: 0.0, sx: 1.0, sy: 1.0 };
    let mut rest = s.trim();
    while !rest.is_empty() {
        let open = rest.find('(').with_context(|| format!("bad transform {s:?}"))?;
        let close = rest.find(')').with_context(|| format!("bad transform {s:?}"))?;
        let name = rest[..open].trim();
        let mut args = Vec::new();
        let mut tok = Tokens::new(&rest[open + 1..close]);
        while let Some(v) = tok.number()? {
            args.push(v);
        }
        // Compose on the right: new = t . op
        match (name, args.as_slice()) {
            ("translate", [x]) => t.tx += t.sx * x,
            ("translate", [x, y]) => {
                t.tx += t.sx * x;
                t.ty += t.sy * y;
            }
            ("scale", [k]) => {
                t.sx *= k;
                t.sy *= k;
            }
            ("scale", [x, y]) => {
                t.sx *= x;
                t.sy *= y;
            }
            _ => bail!("unsupported transform {:?}", &rest[..=close]),
        }
        rest = rest[close + 1..].trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }
    Ok(t)
}

/// Tokenizer for SVG path data: command letters and numbers, where numbers
/// may follow each other with no separator ("10-5", "1.5.5", "0 -27").
struct Tokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Tokens<'a> {
    fn new(s: &'a str) -> Self {
        Tokens { s: s.as_bytes(), i: 0 }
    }

    fn skip_separators(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }

    /// The next command letter, if the next token is one.
    fn command(&mut self) -> Option<u8> {
        self.skip_separators();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_separators();
        self.i >= self.s.len()
    }

    /// The next number, or None if the next token is not one.
    fn number(&mut self) -> Result<Option<f64>> {
        self.skip_separators();
        let start = self.i;
        let s = self.s;
        let mut i = start;
        if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
            i += 1;
        }
        let digits_from = i;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
        if i < s.len() && s[i] == b'.' {
            i += 1;
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
            }
        }
        if !s[digits_from..i].iter().any(u8::is_ascii_digit) {
            return Ok(None);
        }
        if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
            let mut j = i + 1;
            if j < s.len() && (s[j] == b'-' || s[j] == b'+') {
                j += 1;
            }
            if j < s.len() && s[j].is_ascii_digit() {
                while j < s.len() && s[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
            }
        }
        self.i = i;
        let text = std::str::from_utf8(&s[start..i]).expect("ascii");
        text.parse().map(Some).map_err(|_| anyhow!("bad number {text:?} in path data"))
    }

    fn need(&mut self) -> Result<f64> {
        let at = self.i;
        self.number()?.with_context(|| format!("expected a number at byte {at} of path data"))
    }

    fn point(&mut self) -> Result<Point> {
        Ok(Point::new(self.need()?, self.need()?))
    }
}

/// Append one `d` attribute to `out`, transformed. Supports M m L l C c Z z
/// with implicit repeats, which is all potrace writes.
fn parse_path_data(d: &str, t: &Transform, out: &mut BezPath) -> Result<()> {
    let mut tok = Tokens::new(d);
    // Current point and subpath start, in the file's own coordinates.
    let mut cur = Point::ZERO;
    let mut start = Point::ZERO;
    let mut cmd = 0u8;
    let mut open = false;
    while !tok.at_end() {
        if let Some(c) = tok.command() {
            cmd = c;
            if c == b'Z' || c == b'z' {
                if open {
                    out.close_path();
                    open = false;
                }
                cur = start;
                continue;
            }
        } else if cmd == 0 || cmd == b'Z' || cmd == b'z' {
            bail!("path data: number where a command was expected at byte {}", tok.i);
        }
        let relative = cmd.is_ascii_lowercase();
        let origin = if relative { cur.to_vec2() } else { kurbo::Vec2::ZERO };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                cur = tok.point()? + origin;
                start = cur;
                out.move_to(t.apply(cur));
                open = true;
                // Further coordinate pairs after a moveto are linetos.
                cmd = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                ensure_open(out, t, cur, &mut open);
                cur = tok.point()? + origin;
                out.line_to(t.apply(cur));
            }
            b'C' => {
                ensure_open(out, t, cur, &mut open);
                let c1 = tok.point()? + origin;
                let c2 = tok.point()? + origin;
                cur = tok.point()? + origin;
                out.curve_to(t.apply(c1), t.apply(c2), t.apply(cur));
            }
            other => bail!("path data: unsupported command {:?}", other as char),
        }
    }
    Ok(())
}

/// Drawing after a closepath without a moveto starts a new subpath at the
/// current point.
fn ensure_open(out: &mut BezPath, t: &Transform, cur: Point, open: &mut bool) {
    if !*open {
        out.move_to(t.apply(cur));
        *open = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::coverage;
    use kurbo::PathEl;

    const SAMPLE: &str = r##"<?xml version="1.0" standalone="no"?>
<svg version="1.0" xmlns="http://www.w3.org/2000/svg"
 width="8.000000pt" height="8.000000pt" viewBox="0 0 8.000000 8.000000"
 preserveAspectRatio="xMidYMid meet">
<metadata>
Created by potrace 1.16, written by Peter Selinger 2001-2019
</metadata>
<g transform="translate(0.000000,8.000000) scale(0.100000,-0.100000)"
fill="#000000" stroke="none">
<path d="M10 40 c0 -27 3 -30 30 -30 17 0 30 5 30 10 0 6 -9 10 -20 10 -13 0
-20 7 -20 20 0 11 -4 20 -10 20 -5 0 -10 -13 -10 -30z"/>
</g>
</svg>
"##;

    fn close(a: Point, b: (f64, f64)) -> bool {
        (a.x - b.0).abs() < 1e-9 && (a.y - b.1).abs() < 1e-9
    }

    #[test]
    fn parses_potrace_output_with_transform() {
        let p = parse_svg(SAMPLE).unwrap();
        let els = p.elements();
        assert_eq!(els.len(), 8, "move, 6 curves, close");
        // M10 40 -> (1, 8 - 4)
        assert!(matches!(els[0], PathEl::MoveTo(q) if close(q, (1.0, 4.0))));
        // c0 -27 3 -30 30 -30 -> ends at (40, 10) -> (4, 7)
        assert!(matches!(els[1], PathEl::CurveTo(a, b, q)
            if close(a, (1.0, 6.7)) && close(b, (1.3, 7.0)) && close(q, (4.0, 7.0))));
        // implicit repeat: 17 0 30 5 30 10 relative to (40, 10) -> (70, 20) -> (7, 6)
        assert!(matches!(els[2], PathEl::CurveTo(_, _, q) if close(q, (7.0, 6.0))));
        // the last curve returns to the start
        assert!(matches!(els[6], PathEl::CurveTo(_, _, q) if close(q, (1.0, 4.0))));
        assert!(matches!(els[7], PathEl::ClosePath));
    }

    #[test]
    fn tokenizer_handles_packed_numbers_and_all_commands() {
        let svg = r#"<svg><g transform="translate(0,10) scale(1,-1)">
<path d="M1-2l3 0 0-4zm5 5L8 3 8 9ZM.5.5C1,1,2,2,3,3" /></g></svg>"#;
        let p = parse_svg(svg).unwrap();
        let pts: Vec<(f64, f64)> = p
            .elements()
            .iter()
            .filter_map(|e| match e {
                PathEl::MoveTo(q) | PathEl::LineTo(q) | PathEl::CurveTo(_, _, q) => Some((q.x, q.y)),
                _ => None,
            })
            .collect();
        assert_eq!(
            pts,
            vec![
                (1.0, 12.0), // M1 -2
                (4.0, 12.0), // l3 0
                (4.0, 16.0), // 0 -4 (implicit l)
                (6.0, 7.0),  // m5 5, relative to the closed subpath's start (1,-2)
                (8.0, 7.0),  // L8 3
                (8.0, 1.0),  // 8 9 (implicit L)
                (0.5, 9.5),  // M.5.5
                (3.0, 7.0),  // C ... 3,3
            ]
        );
        assert_eq!(p.elements().iter().filter(|e| matches!(e, PathEl::ClosePath)).count(), 2);
    }

    #[test]
    fn empty_and_bad_input() {
        assert!(parse_svg("<svg></svg>").unwrap().is_empty());
        assert!(parse_svg(r#"<svg><path d="M1 2 q 3"/></svg>"#).is_err());
        assert!(parse_svg(r#"<svg><path d="M1 2 l 3"/></svg>"#).is_err());
        assert!(parse_svg(r#"<svg><g transform="rotate(3)"><path d="M1 2"/></g></svg>"#).is_err());
    }

    #[test]
    fn pbm_packs_bits_msb_first() {
        let mut m = Gray::new(10, 2);
        m.ink[0] = 1.0;
        m.ink[9] = 1.0;
        m.ink[10 + 7] = 0.5;
        m.ink[10 + 8] = 0.49;
        let bytes = pbm(&m);
        assert_eq!(&bytes[..8], b"P4\n10 2\n");
        assert_eq!(&bytes[8..], &[0x80, 0x40, 0x01, 0x00]);
    }

    fn iou(path: &BezPath, mask: &Gray) -> f64 {
        let cov = coverage(path, mask.width, mask.height);
        let (mut inter, mut union) = (0usize, 0usize);
        for (c, m) in cov.iter().zip(&mask.ink) {
            let (a, b) = (*c >= 0.5, *m > 0.5);
            inter += (a && b) as usize;
            union += (a || b) as usize;
        }
        inter as f64 / union as f64
    }

    fn mask_from(w: usize, h: usize, inside: impl Fn(f64, f64) -> bool) -> Gray {
        let mut m = Gray::new(w, h);
        for y in 0..h {
            for x in 0..w {
                if inside(x as f64 + 0.5, y as f64 + 0.5) {
                    m.ink[y * w + x] = 1.0;
                }
            }
        }
        m
    }

    #[test]
    fn potrace_round_trip_matches_the_mask() {
        if !available() {
            eprintln!("potrace not found; skipping");
            return;
        }
        // A disc and a ring side by side. They are large because potrace
        // smooths the pixel staircase: at radius 30 the round trip is
        // already down to IoU 0.98 with the transform exactly right.
        let discs = mask_from(320, 180, |x, y| {
            let d1 = ((x - 80.0).powi(2) + (y - 90.0).powi(2)).sqrt();
            let d2 = ((x - 230.0).powi(2) + (y - 84.0).powi(2)).sqrt();
            d1 < 60.0 || (d2 < 70.0 && d2 > 36.0)
        });
        let p = trace(&discs).unwrap();
        assert_eq!(p.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count(), 3);
        let v = iou(&p, &discs);
        assert!(v > 0.98, "disc and ring IoU {v}");

        // An L: not symmetric under any flip, so a wrong transform shows.
        let l = mask_from(70, 100, |x, y| (10.0..30.0).contains(&x) && (8.0..90.0).contains(&y) || (10.0..60.0).contains(&x) && (70.0..90.0).contains(&y));
        let p = trace(&l).unwrap();
        let v = iou(&p, &l);
        assert!(v > 0.98, "L IoU {v}");

        // Blank input gives an empty outline, not an error.
        assert!(trace(&Gray::new(20, 20)).unwrap().is_empty());
    }

    #[test]
    fn concurrent_runs_do_not_collide() {
        if !available() {
            eprintln!("potrace not found; skipping");
            return;
        }
        use rayon::prelude::*;
        let ok = (0..16usize)
            .into_par_iter()
            .map(|i| {
                let r = 40.0 + i as f64;
                let m = mask_from(128, 128, |x, y| ((x - 64.0).powi(2) + (y - 64.0).powi(2)).sqrt() < r);
                iou(&trace(&m).unwrap(), &m) > 0.97
            })
            .all(|b| b);
        assert!(ok);
    }
}
