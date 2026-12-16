//! Score outlines against the scan, and run a whole corpus.

use anyhow::{Context, Result, bail};
use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveExtrema, PathEl, PathSeg, Point, Vec2};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use crate::gray::Gray;
use crate::{Trace, TraceOptions, potrace, raster};

/// What one outline scores against one scan crop. See agent_docs/eval.md.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Metrics {
    /// Intersection over union of the outline (coverage >= 0.5) and the mask's ink.
    pub iou_mask: f64,
    /// Mean absolute difference between the outline's coverage and the scan's
    /// normalized ink, over pixels within a few px of the glyph's edge. Lower is better.
    pub gray_mae: f64,
    /// Root mean square of the same difference over the same pixels.
    pub gray_rmse: f64,
    /// Mean signed (outline coverage - scan coverage) over the same pixels.
    /// Positive: the outline is heavier than the scan.
    pub edge_bias: f64,
    /// `gray_mae` over a band only [`TIGHT_RADIUS`] wide: the pixels the
    /// outline actually crosses, with less paper texture and ink mottle mixed in.
    pub edge_tight: f64,
    /// The honest closeness measure: the outline's coverage blurred by the
    /// scan's own edge blur ([`scan_sigma`]), against the scan, mean absolute
    /// difference over the band. Unlike `gray_mae` it does not reward moving
    /// a straight edge toward a pixel centre.
    pub scan_error: f64,
    /// Root mean square of the same difference.
    pub scan_rmse: f64,
    pub contours: usize,
    /// On-curve points.
    pub nodes: usize,
    pub lines: usize,
    pub curves: usize,
    /// Segments whose ends are less than [`SHORT_SEGMENT`] px apart: points a
    /// designer would have to delete.
    pub short_segments: usize,
    /// Share of the outline's x/y extrema that have an on-curve point (0..1).
    /// NaN when the outline has no extrema to place (all straight lines).
    pub extrema_on_curve: f64,
    /// Share of curve handles that are horizontal or vertical (0..1).
    /// NaN when the outline has no handles.
    pub hv_handles: f64,
}

/// Half-width of the edge band, in pixels, measured from the mask's boundary pixels.
pub const BAND_RADIUS: f64 = 3.0;
/// Radius of the narrow band `edge_tight` is measured over.
pub const TIGHT_RADIUS: f64 = 1.0;
/// Segments shorter than this, end to end, count as `short_segments`.
pub const SHORT_SEGMENT: f64 = 2.0;
/// Interior extrema this close (in t) to a segment's end count as being at the node.
const EXTREMUM_END_T: f64 = 0.02;
/// Curves that bulge less than this off their chord are treated as straight.
const MIN_BULGE: f64 = 0.5;
/// Handles shorter than this are ignored.
const MIN_HANDLE: f64 = 0.5;
/// A handle within this many degrees of an axis counts as horizontal/vertical.
const HV_DEGREES: f64 = 1.0;
/// A node is smooth when its two tangents differ by at most this many degrees.
const SMOOTH_DEGREES: f64 = 10.0;
/// A smooth node sits at an extremum when its tangent is within this many
/// degrees of an axis.
const NODE_EXTREMUM_DEGREES: f64 = 3.0;

pub fn score(path: &BezPath, gray: &Gray, mask: &Gray) -> Metrics {
    assert_eq!((gray.width, gray.height), (mask.width, mask.height), "scan and mask differ in size");
    let (w, h) = (gray.width, gray.height);
    let cov = raster::coverage(path, w, h);

    let (mut inter, mut union) = (0usize, 0usize);
    for (c, m) in cov.iter().zip(&mask.ink) {
        let (a, b) = (*c >= 0.5, *m > 0.5);
        inter += (a && b) as usize;
        union += (a || b) as usize;
    }
    let iou_mask = if union == 0 { 1.0 } else { inter as f64 / union as f64 };

    let (paper, ink) = gray.levels();
    let span = (ink - paper).max(1e-3);
    let band = edge_band(mask, BAND_RADIUS);
    let whole = !band.iter().any(|&b| b);
    // Coverage has a 1 px ramp; the scan's is wider. Blur the rendering to the
    // scan's measured width before comparing, less the pixel's own share.
    let sigma = scan_sigma(gray, mask);
    let extra = (sigma * sigma - 1.0 / 12.0).max(0.0).sqrt() as f32;
    let blurred = Gray { width: w, height: h, ink: cov.clone() }.blur(extra).ink;
    let (mut scan_abs, mut scan_sq) = (0.0f64, 0.0f64);
    let tight = edge_band(mask, TIGHT_RADIUS);
    let (mut tight_n, mut tight_abs) = (0usize, 0.0f64);
    let (mut n, mut abs, mut sq, mut signed) = (0usize, 0.0f64, 0.0f64, 0.0f64);
    for i in 0..w * h {
        if !(whole || band[i]) {
            continue;
        }
        let scan = ((gray.ink[i] - paper) / span).clamp(0.0, 1.0);
        let d = (cov[i] - scan) as f64;
        n += 1;
        abs += d.abs();
        sq += d * d;
        signed += d;
        let b = (blurred[i] - scan) as f64;
        scan_abs += b.abs();
        scan_sq += b * b;
        if whole || tight[i] {
            tight_n += 1;
            tight_abs += d.abs();
        }
    }
    let n = n.max(1) as f64;

    let contours = contours(path);
    let (ext, hv) = (extrema_on_curve(&contours), hv_handles(&contours));
    let segs = || contours.iter().flatten();
    Metrics {
        iou_mask,
        gray_mae: abs / n,
        gray_rmse: (sq / n).sqrt(),
        edge_bias: signed / n,
        edge_tight: tight_abs / tight_n.max(1) as f64,
        scan_error: scan_abs / n,
        scan_rmse: (scan_sq / n).sqrt(),
        short_segments: segs().filter(|s| (s.end() - s.start()).hypot() < SHORT_SEGMENT).count(),
        contours: contours.len(),
        nodes: segs().count(),
        lines: segs().filter(|s| matches!(s, PathSeg::Line(_))).count(),
        curves: segs().filter(|s| !matches!(s, PathSeg::Line(_))).count(),
        extrema_on_curve: ext,
        hv_handles: hv,
    }
}

/// The width of the scan's edge ramp, as the sigma of the Gaussian that would
/// blur a hard edge into it, in pixels. Measured from the scan alone: at
/// pixels half way up the ramp next to the mask's edge, a blurred step's
/// slope is 1 / (sigma * sqrt(2 pi)); the median slope gives sigma. Clamped
/// to 0.4..2.5, and 1.0 when there is nothing to measure.
pub fn scan_sigma(gray: &Gray, mask: &Gray) -> f64 {
    let (w, h) = (gray.width as i64, gray.height as i64);
    let (paper, ink) = gray.levels();
    let span = (ink - paper).max(1e-3);
    let s = |x: i64, y: i64| ((gray.get(x.clamp(0, w - 1), y.clamp(0, h - 1)) - paper) / span).clamp(0.0, 1.0) as f64;
    let near = edge_band(mask, 1.0);
    let mut slopes: Vec<f64> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if !near[(y * w + x) as usize] {
                continue;
            }
            let v = s(x, y);
            if !(0.35..=0.65).contains(&v) {
                continue;
            }
            let (gx, gy) = ((s(x + 1, y) - s(x - 1, y)) / 2.0, (s(x, y + 1) - s(x, y - 1)) / 2.0);
            let g = gx.hypot(gy);
            if g > 1e-3 {
                slopes.push(g);
            }
        }
    }
    if slopes.len() < 8 {
        return 1.0;
    }
    slopes.sort_by(|a, b| a.total_cmp(b));
    let median = slopes[slopes.len() / 2];
    (1.0 / (median * (2.0 * std::f64::consts::PI).sqrt())).clamp(0.4, 2.5)
}

/// Pixels whose centre is within `radius` of a boundary pixel of the mask.
/// A boundary pixel is one whose ink state differs from a 4-neighbour's.
fn edge_band(mask: &Gray, radius: f64) -> Vec<bool> {
    let (w, h) = (mask.width as i64, mask.height as i64);
    let ink = |x: i64, y: i64| mask.ink[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize] > 0.5;
    let r = radius.floor() as i64;
    let mut band = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let v = ink(x, y);
            if v == ink(x - 1, y) && v == ink(x + 1, y) && v == ink(x, y - 1) && v == ink(x, y + 1) {
                continue;
            }
            for dy in -r..=r {
                for dx in -r..=r {
                    let (px, py) = (x + dx, y + dy);
                    if ((dx * dx + dy * dy) as f64) <= radius * radius && px >= 0 && py >= 0 && px < w && py < h {
                        band[(py * w + px) as usize] = true;
                    }
                }
            }
        }
    }
    band
}

/// The outline as closed contours of line and cubic segments. Every subpath
/// is closed (with a line, if its ends differ), zero-length segments are
/// dropped, and quadratics are raised to cubics. In a closed contour the
/// number of segments is the number of on-curve points.
fn contours(path: &BezPath) -> Vec<Vec<PathSeg>> {
    fn finish(cur: &mut Vec<PathSeg>, start: Point, last: Point, out: &mut Vec<Vec<PathSeg>>) {
        if !cur.is_empty() && (last - start).hypot() > 1e-9 {
            cur.push(PathSeg::Line(kurbo::Line::new(last, start)));
        }
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    }
    let mut out = Vec::new();
    let mut cur: Vec<PathSeg> = Vec::new();
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                finish(&mut cur, start, last, &mut out);
                start = p;
                last = p;
            }
            PathEl::LineTo(p) => {
                if (p - last).hypot() > 1e-9 {
                    cur.push(PathSeg::Line(kurbo::Line::new(last, p)));
                }
                last = p;
            }
            PathEl::QuadTo(a, p) => {
                let c = kurbo::QuadBez::new(last, a, p).raise();
                if (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot() > 1e-9 {
                    cur.push(PathSeg::Cubic(c));
                }
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                if (a - last).hypot() + (b - a).hypot() + (p - b).hypot() > 1e-9 {
                    cur.push(PathSeg::Cubic(CubicBez::new(last, a, b, p)));
                }
                last = p;
            }
            PathEl::ClosePath => {
                finish(&mut cur, start, last, &mut out);
                last = start;
            }
        }
    }
    finish(&mut cur, start, last, &mut out);
    out
}

fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    (len > 1e-9).then(|| v / len)
}

/// Unit tangent leaving the segment's start.
fn tangent_start(seg: &PathSeg) -> Option<Vec2> {
    match seg {
        PathSeg::Line(l) => unit(l.p1 - l.p0),
        PathSeg::Quad(q) => unit(q.p1 - q.p0).or_else(|| unit(q.p2 - q.p0)),
        PathSeg::Cubic(c) => unit(c.p1 - c.p0).or_else(|| unit(c.p2 - c.p0)).or_else(|| unit(c.p3 - c.p0)),
    }
}

/// Unit tangent arriving at the segment's end.
fn tangent_end(seg: &PathSeg) -> Option<Vec2> {
    match seg {
        PathSeg::Line(l) => unit(l.p1 - l.p0),
        PathSeg::Quad(q) => unit(q.p2 - q.p1).or_else(|| unit(q.p2 - q.p0)),
        PathSeg::Cubic(c) => unit(c.p3 - c.p2).or_else(|| unit(c.p3 - c.p1)).or_else(|| unit(c.p3 - c.p0)),
    }
}

/// How far the curve gets from the straight line through its ends.
fn bulge(c: &CubicBez) -> f64 {
    let chord = c.p3 - c.p0;
    let len = chord.hypot();
    (1..16)
        .map(|i| {
            let v = c.eval(i as f64 / 16.0) - c.p0;
            if len > 1e-9 { (chord.cross(v) / len).abs() } else { v.hypot() }
        })
        .fold(0.0, f64::max)
}

/// x/y extrema strictly inside cubic segments: the extrema that have no
/// on-curve point.
fn interior_extrema(contours: &[Vec<PathSeg>]) -> usize {
    let mut n = 0;
    for seg in contours.iter().flatten() {
        if let PathSeg::Cubic(c) = seg {
            if bulge(c) < MIN_BULGE {
                continue;
            }
            n += c.extrema().iter().filter(|&&t| t > EXTREMUM_END_T && t < 1.0 - EXTREMUM_END_T).count();
        }
    }
    n
}

/// On-curve points that sit at an x or y extremum: smooth nodes whose
/// tangent is horizontal or vertical and where the outline stays on one side.
fn node_extrema(contours: &[Vec<PathSeg>]) -> usize {
    let smooth_cos = SMOOTH_DEGREES.to_radians().cos();
    let axis_sin = NODE_EXTREMUM_DEGREES.to_radians().sin();
    let mut n = 0;
    for contour in contours {
        for (i, outgoing) in contour.iter().enumerate() {
            let incoming = &contour[(i + contour.len() - 1) % contour.len()];
            let (Some(t_in), Some(t_out)) = (tangent_end(incoming), tangent_start(outgoing)) else { continue };
            if t_in.dot(t_out) < smooth_cos {
                continue;
            }
            let Some(t) = unit(t_in + t_out) else { continue };
            let node = outgoing.start();
            let before = incoming.eval(0.9) - node;
            let after = outgoing.eval(0.1) - node;
            // The coordinate across the tangent must leave the node to the
            // same side both ways (or stay flat one way, as where a straight
            // stem meets a curve). Opposite sides is an inflection.
            let one_sided = |a: f64, b: f64| {
                let (lo, hi) = (a.abs().min(b.abs()), a.abs().max(b.abs()));
                hi > 0.05 && (a * b >= 0.0 || lo <= 0.25 * hi)
            };
            let horizontal = t.y.abs() <= axis_sin && one_sided(before.y, after.y);
            let vertical = t.x.abs() <= axis_sin && one_sided(before.x, after.x);
            if horizontal || vertical {
                n += 1;
            }
        }
    }
    n
}

fn extrema_on_curve(contours: &[Vec<PathSeg>]) -> f64 {
    let missing = interior_extrema(contours);
    let placed = node_extrema(contours);
    if missing + placed == 0 { f64::NAN } else { placed as f64 / (missing + placed) as f64 }
}

fn hv_handles(contours: &[Vec<PathSeg>]) -> f64 {
    let tol = HV_DEGREES.to_radians().sin();
    let (mut all, mut hv) = (0usize, 0usize);
    for seg in contours.iter().flatten() {
        if let PathSeg::Cubic(c) = seg {
            for handle in [c.p1 - c.p0, c.p2 - c.p3] {
                let len = handle.hypot();
                if len > MIN_HANDLE {
                    all += 1;
                    hv += (handle.x.abs() <= tol * len || handle.y.abs() <= tol * len) as usize;
                }
            }
        }
    }
    if all == 0 { f64::NAN } else { hv as f64 / all as f64 }
}

#[derive(Clone, Debug, Default)]
pub struct EvalOptions {
    pub trace: crate::TraceOptions,
    /// Only glyphs whose face name contains this.
    pub face: Option<String>,
    /// Stop after this many glyphs.
    pub limit: Option<usize>,
    /// Write per-glyph rows here as CSV.
    pub csv: Option<std::path::PathBuf>,
    /// Write a side-by-side HTML sheet (scan, glyph-tracer, potrace) here.
    pub sheet: Option<std::path::PathBuf>,
}

/// One row of the corpus's index.csv. Every column is kept as text; columns
/// the file lacks come out empty.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct IndexRow {
    #[serde(default)]
    pub face: String,
    #[serde(default)]
    pub glyph: String,
    pub dir: String,
    #[serde(default)]
    pub unicode: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub line: String,
    #[serde(default)]
    pub leaf: String,
    #[serde(default)]
    pub cap_px: String,
    #[serde(default)]
    pub threshold: String,
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub y: String,
    #[serde(default)]
    pub archive_id: String,
}

impl IndexRow {
    const COLUMNS: [&str; 12] =
        ["face", "glyph", "dir", "unicode", "category", "line", "leaf", "cap_px", "threshold", "x", "y", "archive_id"];

    fn values(&self) -> [&str; 12] {
        [
            &self.face,
            &self.glyph,
            &self.dir,
            &self.unicode,
            &self.category,
            &self.line,
            &self.leaf,
            &self.cap_px,
            &self.threshold,
            &self.x,
            &self.y,
            &self.archive_id,
        ]
    }

    pub fn cap_px(&self) -> Option<f64> {
        self.cap_px.trim().parse().ok()
    }
}

/// One engine's result on one glyph.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// None when the trace failed; `error` says why.
    pub metrics: Option<Metrics>,
    pub path: BezPath,
    /// Time spent tracing. None for potrace when its outline was read from
    /// the corpus's potrace.svg instead of being traced now.
    pub ms: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct GlyphResult {
    pub row: IndexRow,
    pub width: usize,
    pub height: usize,
    pub glyph_tracer: Outcome,
    pub potrace: Outcome,
}

/// Everything a corpus run produced.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub glyphs: Vec<GlyphResult>,
    /// Glyphs glyph-tracer panicked on or returned no outline for.
    pub glyph_tracer_failures: usize,
    pub potrace_failures: usize,
    /// The summary table `run` prints.
    pub summary: String,
}

/// The signature of [`crate::trace_glyph`]; `run_with` takes any such function.
pub type Tracer<'a> = &'a (dyn Fn(&Gray, Option<&Gray>, &TraceOptions) -> Trace + Sync);

/// Trace every glyph in a corpus (layout in agent_docs/corpus.md) with
/// glyph-tracer and with potrace, score both, and print a summary.
pub fn run(corpus: &Path, opts: &EvalOptions) -> Result<()> {
    let report = run_with(corpus, opts, &crate::trace_glyph)?;
    print!("{}", report.summary);
    Ok(())
}

/// [`run`] with the tracer passed in and the results returned instead of
/// printed. The CSV and the sheet are still written when `opts` asks.
pub fn run_with(corpus: &Path, opts: &EvalOptions, tracer: Tracer) -> Result<Report> {
    let index = corpus.join("index.csv");
    let mut reader = csv::Reader::from_path(&index).with_context(|| format!("reading {}", index.display()))?;
    let mut rows: Vec<IndexRow> = Vec::new();
    for row in reader.deserialize() {
        let row: IndexRow = row.with_context(|| format!("parsing {}", index.display()))?;
        if opts.face.as_ref().is_none_or(|f| row.face.contains(f.as_str())) {
            rows.push(row);
        }
        if opts.limit.is_some_and(|n| rows.len() >= n) {
            break;
        }
    }
    if rows.is_empty() {
        bail!("no glyphs to evaluate in {}", index.display());
    }

    let glyphs: Vec<GlyphResult> = rows.into_par_iter().map(|row| eval_glyph(corpus, row, &opts.trace, tracer)).collect();

    let mut report = Report {
        glyph_tracer_failures: glyphs.iter().filter(|g| g.glyph_tracer.metrics.is_none()).count(),
        potrace_failures: glyphs.iter().filter(|g| g.potrace.metrics.is_none()).count(),
        summary: String::new(),
        glyphs,
    };
    report.summary = summary(&report);
    if let Some(path) = &opts.csv {
        write_csv(path, &report.glyphs).with_context(|| format!("writing {}", path.display()))?;
    }
    if let Some(path) = &opts.sheet {
        let html = sheet(corpus, &report.glyphs);
        std::fs::write(path, html).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(report)
}

fn eval_glyph(corpus: &Path, row: IndexRow, opts: &TraceOptions, tracer: Tracer) -> GlyphResult {
    let dir = corpus.join(&row.dir);
    let loaded = Gray::load(&dir.join("gray.png")).and_then(|gray| {
        let mask = Gray::load(&dir.join("mask.png"))?;
        if (gray.width, gray.height) != (mask.width, mask.height) {
            bail!("gray.png is {}x{} but mask.png is {}x{}", gray.width, gray.height, mask.width, mask.height);
        }
        Ok((gray, mask))
    });
    let (gray, mask) = match loaded {
        Ok(v) => v,
        Err(e) => {
            let failed = Outcome { error: Some(format!("{e:#}")), ..Default::default() };
            return GlyphResult { row, width: 0, height: 0, glyph_tracer: failed.clone(), potrace: failed };
        }
    };

    let t0 = Instant::now();
    let traced = quiet_catch(|| tracer(&gray, Some(&mask), opts));
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    let glyph_tracer = match traced {
        Ok(t) if contours(&t.path).is_empty() => {
            Outcome { ms: Some(ms), error: Some("empty outline".into()), ..Default::default() }
        }
        Ok(t) => Outcome { metrics: Some(score(&t.path, &gray, &mask)), path: t.path, ms: Some(ms), error: None },
        Err(msg) => Outcome { ms: Some(ms), error: Some(format!("panicked: {msg}")), ..Default::default() },
    };

    let svg = dir.join("potrace.svg");
    let control = if svg.is_file() {
        std::fs::read_to_string(&svg)
            .with_context(|| format!("reading {}", svg.display()))
            .and_then(|s| potrace::parse_svg(&s))
            .map(|p| (p, None))
    } else {
        let t0 = Instant::now();
        potrace::trace(&mask).map(|p| (p, Some(t0.elapsed().as_secs_f64() * 1e3)))
    };
    let potrace = match control {
        Ok((path, ms)) => Outcome { metrics: Some(score(&path, &gray, &mask)), path, ms, error: None },
        Err(e) => Outcome { error: Some(format!("{e:#}")), ..Default::default() },
    };

    GlyphResult { row, width: gray.width, height: gray.height, glyph_tracer, potrace }
}

thread_local! {
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f`, turning a panic into its message. The panic is not printed: a
/// corpus run reports failures as a count, not as thousands of backtraces.
/// Panics on other threads, or outside this call, print as usual.
fn quiet_catch<T>(f: impl FnOnce() -> T) -> std::result::Result<T, String> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(|q| q.get()) {
                previous(info);
            }
        }));
    });
    QUIET.with(|q| q.set(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    QUIET.with(|q| q.set(false));
    result.map_err(|payload| {
        if let Some(s) = payload.downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".to_string()
        }
    })
}

/// (name, value, decimals) of the metrics the summary shows.
type Column = (&'static str, fn(&Metrics) -> f64, usize);
const SUMMARY_COLUMNS: [Column; 7] = [
    ("iou_mask", |m| m.iou_mask, 4),
    ("gray_mae", |m| m.gray_mae, 4),
    ("gray_rmse", |m| m.gray_rmse, 4),
    ("edge_bias", |m| m.edge_bias, 4),
    ("nodes", |m| m.nodes as f64, 1),
    ("extrema_on_curve", |m| m.extrema_on_curve, 3),
    ("hv_handles", |m| m.hv_handles, 3),
];

/// Mean and median of the finite values; None when there are none.
fn mean_median(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let mut v: Vec<f64> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let mid = v.len() / 2;
    let median = if v.len() % 2 == 1 { v[mid] } else { 0.5 * (v[mid - 1] + v[mid]) };
    Some((mean, median))
}

fn summary(report: &Report) -> String {
    let mut out = String::new();
    let all: Vec<&GlyphResult> = report.glyphs.iter().collect();
    let _ = writeln!(
        out,
        "glyphs {}   glyph-tracer failures {}   potrace failures {}",
        all.len(),
        report.glyph_tracer_failures,
        report.potrace_failures
    );
    if let Some(g) = all.iter().find(|g| g.glyph_tracer.error.is_some()) {
        let _ = writeln!(out, "first glyph-tracer failure: {}: {}", g.row.dir, g.glyph_tracer.error.as_deref().unwrap_or(""));
    }
    if let Some(g) = all.iter().find(|g| g.potrace.error.is_some()) {
        let _ = writeln!(out, "first potrace failure: {}: {}", g.row.dir, g.potrace.error.as_deref().unwrap_or(""));
    }
    let _ = writeln!(out, "cells are mean/median over the glyphs that engine traced; n is that count");
    summary_block(&mut out, "all sizes", &all);
    type Bucket = (&'static str, fn(f64) -> bool);
    let buckets: [Bucket; 3] = [
        ("cap_px < 150", |c| c < 150.0),
        ("cap_px 150-300", |c| (150.0..=300.0).contains(&c)),
        ("cap_px > 300", |c| c > 300.0),
    ];
    for (name, test) in buckets {
        let subset: Vec<&GlyphResult> = all.iter().copied().filter(|g| g.row.cap_px().is_some_and(test)).collect();
        summary_block(&mut out, name, &subset);
    }
    out
}

fn summary_block(out: &mut String, title: &str, glyphs: &[&GlyphResult]) {
    let _ = writeln!(out, "\n{title} ({} glyphs)", glyphs.len());
    if glyphs.is_empty() {
        return;
    }
    let _ = write!(out, "{:<13}{:>6}", "engine", "n");
    for (name, _, _) in SUMMARY_COLUMNS {
        let _ = write!(out, "  {name:>17}");
    }
    out.push('\n');
    type Engine = (&'static str, fn(&GlyphResult) -> &Outcome);
    let engines: [Engine; 2] = [("glyph-tracer", |g| &g.glyph_tracer), ("potrace", |g| &g.potrace)];
    for (name, pick) in engines {
        let traced: Vec<&Metrics> = glyphs.iter().filter_map(|g| pick(g).metrics.as_ref()).collect();
        let _ = write!(out, "{name:<13}{:>6}", traced.len());
        for (_, value, decimals) in SUMMARY_COLUMNS {
            let cell = match mean_median(traced.iter().map(|m| value(m))) {
                Some((mean, median)) => format!("{mean:.decimals$}/{median:.decimals$}"),
                None => "-".to_string(),
            };
            let _ = write!(out, "  {cell:>17}");
        }
        out.push('\n');
    }
    let pairs: Vec<(f64, f64)> = glyphs
        .iter()
        .filter_map(|g| Some((g.glyph_tracer.metrics.as_ref()?.gray_mae, g.potrace.metrics.as_ref()?.gray_mae)))
        .collect();
    if pairs.is_empty() {
        let _ = writeln!(out, "glyph-tracer beats potrace on gray_mae: - (no glyph traced by both)");
    } else {
        let wins = pairs.iter().filter(|(a, b)| a < b).count();
        let _ = writeln!(
            out,
            "glyph-tracer beats potrace on gray_mae: {wins}/{} ({:.1}%)",
            pairs.len(),
            100.0 * wins as f64 / pairs.len() as f64
        );
    }
}

fn write_csv(path: &Path, glyphs: &[GlyphResult]) -> Result<()> {
    let mut w = csv::Writer::from_path(path)?;
    let mut header: Vec<&str> = IndexRow::COLUMNS.to_vec();
    header.extend([
        "engine",
        "status",
        "iou_mask",
        "gray_mae",
        "gray_rmse",
        "edge_bias",
        "edge_tight",
        "scan_error",
        "scan_rmse",
        "short_segments",
        "contours",
        "nodes",
        "lines",
        "curves",
        "extrema_on_curve",
        "hv_handles",
        "trace_ms",
    ]);
    w.write_record(&header)?;
    let num = |v: f64| if v.is_finite() { format!("{v:.6}") } else { String::new() };
    for g in glyphs {
        for (engine, o) in [("glyph-tracer", &g.glyph_tracer), ("potrace", &g.potrace)] {
            let mut rec: Vec<String> = g.row.values().iter().map(|s| s.to_string()).collect();
            rec.push(engine.to_string());
            match &o.metrics {
                Some(m) => rec.extend([
                    "ok".to_string(),
                    num(m.iou_mask),
                    num(m.gray_mae),
                    num(m.gray_rmse),
                    num(m.edge_bias),
                    num(m.edge_tight),
                    num(m.scan_error),
                    num(m.scan_rmse),
                    m.short_segments.to_string(),
                    m.contours.to_string(),
                    m.nodes.to_string(),
                    m.lines.to_string(),
                    m.curves.to_string(),
                    num(m.extrema_on_curve),
                    num(m.hv_handles),
                ]),
                None => {
                    rec.push("failed".to_string());
                    rec.extend(std::iter::repeat_n(String::new(), 14));
                }
            }
            rec.push(o.ms.map(|v| format!("{v:.3}")).unwrap_or_default());
            w.write_record(&rec)?;
        }
    }
    w.flush()?;
    Ok(())
}

/// Most glyphs a sheet shows.
const SHEET_LIMIT: usize = 200;
/// Height each panel is drawn at, in CSS pixels.
const PANEL_HEIGHT: f64 = 260.0;

/// The side-by-side sheet: one self-contained HTML document. Glyphs that
/// glyph-tracer failed on come first, then the rest by its gray_mae, worst first.
fn sheet(corpus: &Path, glyphs: &[GlyphResult]) -> String {
    let mut order: Vec<&GlyphResult> = glyphs.iter().filter(|g| g.width > 0).collect();
    let key = |g: &GlyphResult| {
        let own = g.glyph_tracer.metrics.as_ref().map(|m| m.gray_mae);
        let control = g.potrace.metrics.as_ref().map_or(0.0, |m| m.gray_mae);
        (own.is_some(), own.unwrap_or(control))
    };
    order.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0).then(kb.1.total_cmp(&ka.1))
    });
    let shown = order.len().min(SHEET_LIMIT);

    let mut out = String::new();
    out.push_str(concat!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
        "<title>glyph-tracer eval</title>\n<style>\n",
        "body{margin:24px;font:14px/1.4 system-ui,sans-serif;color:#222;background:#fff}\n",
        "h1{font-size:18px;margin:0 0 4px}\n",
        "h2{font-size:14px;margin:0 0 8px}\n",
        "p{margin:0 0 16px;color:#555}\n",
        "section{border-top:1px solid #ddd;padding:16px 0}\n",
        ".panels{display:flex;flex-wrap:wrap;gap:16px;align-items:flex-start}\n",
        "figure{margin:0}\n",
        "figcaption{font-size:12px;color:#555;margin-bottom:4px}\n",
        "svg{display:block;background:#eee}\n",
        "image{image-rendering:pixelated}\n",
        "table{border-collapse:collapse;font-size:12px;font-variant-numeric:tabular-nums}\n",
        "th,td{padding:2px 8px;text-align:right}\n",
        "th:first-child,td:first-child{text-align:left}\n",
        "th{font-weight:600;border-bottom:1px solid #ccc}\n",
        ".failed{color:#b00020}\n",
        "</style>\n</head>\n<body>\n<h1>glyph-tracer eval</h1>\n",
    ));
    let _ = writeln!(
        out,
        "<p>{shown} of {} glyphs. Glyphs glyph-tracer failed on come first, then the rest by its gray_mae, worst first. \
         Squares are on-curve points; lines are handles.</p>",
        glyphs.len()
    );
    for (i, g) in order.iter().take(shown).enumerate() {
        sheet_glyph(&mut out, corpus, i, g);
    }
    out.push_str("</body>\n</html>\n");
    out
}

fn sheet_glyph(out: &mut String, corpus: &Path, i: usize, g: &GlyphResult) {
    let (w, h) = (g.width as f64, g.height as f64);
    let scale = PANEL_HEIGHT / h;
    let (css_w, css_h) = ((w * scale).round(), PANEL_HEIGHT);
    // One CSS pixel in the SVG's user units (scan pixels).
    let px = 1.0 / scale;
    let png = std::fs::read(corpus.join(&g.row.dir).join("gray.png")).unwrap_or_default();

    let _ = writeln!(out, "<section>");
    let _ = writeln!(
        out,
        "<h2>{} / {}{}</h2>",
        escape(&g.row.face),
        escape(&g.row.glyph),
        if g.row.cap_px.is_empty() { String::new() } else { format!(" (cap {} px)", escape(&g.row.cap_px)) }
    );
    let _ = writeln!(out, "<div class=\"panels\">");
    let open = format!("<svg width=\"{css_w}\" height=\"{css_h}\" viewBox=\"0 0 {w} {h}\">");
    let _ = writeln!(
        out,
        "<figure><figcaption>scan</figcaption>{open}<image id=\"scan{i}\" width=\"{w}\" height=\"{h}\" href=\"data:image/png;base64,{}\"/></svg></figure>",
        base64(&png)
    );
    for (name, color, o) in [("glyph-tracer", "#c2255c", &g.glyph_tracer), ("potrace", "#1864ab", &g.potrace)] {
        let _ = writeln!(
            out,
            "<figure><figcaption>{name}</figcaption>{open}<use href=\"#scan{i}\"/>{}</svg></figure>",
            overlay(&o.path, color, px)
        );
    }
    out.push_str("<table>\n<tr><th>engine</th><th>iou_mask</th><th>gray_mae</th><th>gray_rmse</th><th>edge_bias</th><th>contours</th><th>nodes</th><th>lines</th><th>curves</th><th>extrema_on_curve</th><th>hv_handles</th><th>ms</th></tr>\n");
    for (name, o) in [("glyph-tracer", &g.glyph_tracer), ("potrace", &g.potrace)] {
        let ms = o.ms.map(|v| format!("{v:.1}")).unwrap_or_default();
        match &o.metrics {
            Some(m) => {
                let share = |v: f64| if v.is_finite() { format!("{v:.2}") } else { "n/a".to_string() };
                let _ = writeln!(
                    out,
                    "<tr><td>{name}</td><td>{:.4}</td><td>{:.4}</td><td>{:.4}</td><td>{:+.4}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{ms}</td></tr>",
                    m.iou_mask,
                    m.gray_mae,
                    m.gray_rmse,
                    m.edge_bias,
                    m.contours,
                    m.nodes,
                    m.lines,
                    m.curves,
                    share(m.extrema_on_curve),
                    share(m.hv_handles),
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "<tr><td>{name}</td><td class=\"failed\" colspan=\"10\" style=\"text-align:left\">failed: {}</td><td>{ms}</td></tr>",
                    escape(o.error.as_deref().unwrap_or("unknown"))
                );
            }
        }
    }
    out.push_str("</table>\n</div>\n</section>\n");
}

/// The outline as SVG: a thin stroke, handles as lines, on-curve points as
/// squares. `px` is one CSS pixel in user units.
fn overlay(path: &BezPath, color: &str, px: f64) -> String {
    if path.is_empty() {
        return String::new();
    }
    let n = number;
    let (mut handles, mut squares) = (String::new(), String::new());
    let half = 2.0 * px;
    for seg in contours(path).iter().flatten() {
        let p = seg.start();
        let _ = write!(squares, "M{} {}h{}v{}h{}z", n(p.x - half), n(p.y - half), n(2.0 * half), n(2.0 * half), n(-2.0 * half));
        if let PathSeg::Cubic(c) = seg {
            let _ = write!(handles, "M{} {}L{} {}M{} {}L{} {}", n(c.p0.x), n(c.p0.y), n(c.p1.x), n(c.p1.y), n(c.p3.x), n(c.p3.y), n(c.p2.x), n(c.p2.y));
        }
    }
    format!(
        "<path d=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{}\"/>\
         <path d=\"{handles}\" fill=\"none\" stroke=\"{color}\" stroke-opacity=\"0.6\" stroke-width=\"{}\"/>\
         <path d=\"{squares}\" fill=\"#fff\" stroke=\"{color}\" stroke-width=\"{}\"/>",
        crate::svg::path_data(path, 2),
        n(1.25 * px),
        n(0.75 * px),
        n(px),
    )
}

/// A coordinate with two decimals at most and no trailing zeros.
fn number(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_string() } else { s.to_string() }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let v = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(ALPHABET[(v >> 18) as usize & 63] as char);
        out.push(ALPHABET[(v >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(v >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[v as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Affine, Circle, Rect, Shape};
    use std::path::PathBuf;

    /// A circle as four cubics with nodes at the compass points.
    fn compass_circle(cx: f64, cy: f64, r: f64) -> BezPath {
        let k = 0.552_284_749_831 * r;
        let mut p = BezPath::new();
        p.move_to((cx + r, cy));
        p.curve_to((cx + r, cy + k), (cx + k, cy + r), (cx, cy + r));
        p.curve_to((cx - k, cy + r), (cx - r, cy + k), (cx - r, cy));
        p.curve_to((cx - r, cy - k), (cx - k, cy - r), (cx, cy - r));
        p.curve_to((cx + k, cy - r), (cx + r, cy - k), (cx + r, cy));
        p.close_path();
        p
    }

    fn rotated(path: &BezPath, degrees: f64, about: (f64, f64)) -> BezPath {
        let mut p = path.clone();
        p.apply_affine(Affine::rotate_about(degrees.to_radians(), about));
        p
    }

    /// A scan of `path` as an ideal 1 px box-filter sensor would see it,
    /// with paper at 0.1 ink and ink at 0.9, and the matching mask.
    fn ideal_scan(path: &BezPath, w: usize, h: usize, blur: f32) -> (Gray, Gray) {
        let cov = raster::coverage(path, w, h);
        let sharp = Gray { width: w, height: h, ink: cov.clone() }.blur(blur);
        let gray = Gray { width: w, height: h, ink: sharp.ink.iter().map(|c| 0.1 + 0.8 * c).collect() };
        let mask = Gray { width: w, height: h, ink: sharp.ink.iter().map(|&c| if c > 0.5 { 1.0 } else { 0.0 }).collect() };
        (gray, mask)
    }

    #[test]
    fn circle_at_compass_points_has_all_extrema_on_curve() {
        let c = contours(&compass_circle(50.0, 50.0, 40.0));
        assert_eq!(interior_extrema(&c), 0);
        assert_eq!(node_extrema(&c), 4);
        assert_eq!(extrema_on_curve(&c), 1.0);
        assert_eq!(hv_handles(&c), 1.0);
    }

    #[test]
    fn circle_rotated_45_degrees_has_none() {
        let c = contours(&rotated(&compass_circle(50.0, 50.0, 40.0), 45.0, (50.0, 50.0)));
        assert_eq!(interior_extrema(&c), 4);
        assert_eq!(node_extrema(&c), 0);
        assert_eq!(extrema_on_curve(&c), 0.0);
        assert_eq!(hv_handles(&c), 0.0);
    }

    #[test]
    fn orientation_does_not_change_the_shape_metrics() {
        let p = compass_circle(50.0, 50.0, 40.0).reverse_subpaths();
        let c = contours(&p);
        assert_eq!(extrema_on_curve(&c), 1.0);
        assert_eq!(hv_handles(&c), 1.0);
    }

    #[test]
    fn slightly_rotated_circle_keeps_extrema_but_loses_hv_handles() {
        // 2 degrees off: the nodes are still (within tolerance) at the
        // extrema, but the handles are no longer axis-aligned.
        let c = contours(&rotated(&compass_circle(50.0, 50.0, 40.0), 2.0, (50.0, 50.0)));
        assert_eq!(hv_handles(&c), 0.0);
        // 15 degrees off: every extremum is now inside a segment.
        let c = contours(&rotated(&compass_circle(50.0, 50.0, 40.0), 15.0, (50.0, 50.0)));
        assert_eq!(extrema_on_curve(&c), 0.0);
    }

    #[test]
    fn stadium_counts_stem_to_curve_joins_as_extrema() {
        // Two vertical stems joined by half circles: 4 nodes where a stem
        // meets a curve (vertical tangent, x extremum) plus top and bottom.
        let k = 0.552_284_749_831 * 20.0;
        let mut p = BezPath::new();
        p.move_to((50.0, 30.0));
        p.line_to((50.0, 70.0));
        p.curve_to((50.0, 70.0 + k), (30.0 + k, 90.0), (30.0, 90.0));
        p.curve_to((30.0 - k, 90.0), (10.0, 70.0 + k), (10.0, 70.0));
        p.line_to((10.0, 30.0));
        p.curve_to((10.0, 30.0 - k), (30.0 - k, 10.0), (30.0, 10.0));
        p.curve_to((30.0 + k, 10.0), (50.0, 30.0 - k), (50.0, 30.0));
        p.close_path();
        let c = contours(&p);
        assert_eq!(interior_extrema(&c), 0);
        assert_eq!(node_extrema(&c), 6);
    }

    #[test]
    fn s_curve_inflection_is_not_an_extremum() {
        // Two cubics meeting with a horizontal tangent, one arriving from
        // above and one leaving below: a horizontal inflection, not an extremum.
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((0.0, 20.0), (20.0, 30.0), (40.0, 30.0));
        p.curve_to((60.0, 30.0), (80.0, 40.0), (80.0, 60.0));
        p.line_to((120.0, 60.0));
        p.line_to((120.0, 0.0));
        p.close_path();
        let c = contours(&p);
        // Node 0 (0,0) is a corner, the node at (40,30) is the inflection,
        // (80,60) is a corner.
        assert_eq!(node_extrema(&c), 0);
    }

    #[test]
    fn polygon_has_no_extrema_or_handles() {
        let p = Rect::new(2.0, 2.0, 10.0, 12.0).to_path(0.1);
        let c = contours(&p);
        assert!(extrema_on_curve(&c).is_nan());
        assert!(hv_handles(&c).is_nan());
    }

    #[test]
    fn structure_counts() {
        let mut p = compass_circle(50.0, 50.0, 40.0);
        for el in Rect::new(40.0, 40.0, 60.0, 60.0).to_path(0.1).reverse_subpaths().elements() {
            p.push(*el);
        }
        let (gray, mask) = ideal_scan(&p, 100, 100, 0.0);
        let m = score(&p, &gray, &mask);
        assert_eq!((m.contours, m.nodes, m.lines, m.curves), (2, 8, 4, 4));

        // A closing point that repeats the start is not counted twice, and
        // neither is one that needs an implicit closing line.
        let mut tri = BezPath::new();
        tri.move_to((10.0, 10.0));
        tri.line_to((60.0, 10.0));
        tri.line_to((10.0, 60.0));
        tri.line_to((10.0, 10.0));
        tri.close_path();
        let mut open = BezPath::new();
        open.move_to((10.0, 10.0));
        open.line_to((60.0, 10.0));
        open.line_to((10.0, 60.0));
        for t in [tri, open] {
            let m = score(&t, &gray, &mask);
            assert_eq!((m.contours, m.nodes, m.lines, m.curves), (1, 3, 3, 0));
        }
    }

    #[test]
    fn perfect_outline_on_an_ideal_scan() {
        let p = compass_circle(40.3, 39.6, 25.0);
        let (gray, mask) = ideal_scan(&p, 80, 80, 0.0);
        let m = score(&p, &gray, &mask);
        assert!(m.iou_mask > 0.999, "iou {}", m.iou_mask);
        // 8-bit levels are estimated from the crop, so not exactly zero.
        assert!(m.gray_mae < 0.01, "mae {}", m.gray_mae);
        assert!(m.gray_rmse < 0.02, "rmse {}", m.gray_rmse);
        assert!(m.edge_bias.abs() < 0.01, "bias {}", m.edge_bias);
    }

    #[test]
    fn edge_bias_has_the_right_sign_and_mae_ranks_outlines() {
        let truth = compass_circle(40.0, 40.0, 25.0);
        let (gray, mask) = ideal_scan(&truth, 80, 80, 0.8);
        let exact = score(&truth, &gray, &mask);
        let heavy = score(&compass_circle(40.0, 40.0, 26.0), &gray, &mask);
        let light = score(&compass_circle(40.0, 40.0, 24.0), &gray, &mask);
        assert!(heavy.edge_bias > 0.05, "heavy bias {}", heavy.edge_bias);
        assert!(light.edge_bias < -0.05, "light bias {}", light.edge_bias);
        assert!(exact.edge_bias.abs() < 0.02, "exact bias {}", exact.edge_bias);
        assert!(exact.gray_mae < heavy.gray_mae && exact.gray_mae < light.gray_mae);
        assert!(exact.gray_rmse < heavy.gray_rmse && exact.gray_rmse < light.gray_rmse);
        // Blur wider than a pixel leaves a floor even for the true outline.
        assert!(exact.gray_mae > 0.005);
    }

    #[test]
    fn band_ignores_ink_far_from_the_mask() {
        // A second blob in the scan, absent from the mask, 20 px away.
        let glyph = compass_circle(30.0, 40.0, 18.0);
        let (mut gray, mask) = ideal_scan(&glyph, 120, 80, 0.0);
        let alone = score(&glyph, &gray, &mask);
        let other = raster::coverage(&Circle::new((95.0, 40.0), 15.0).to_path(0.01), 120, 80);
        for (g, c) in gray.ink.iter_mut().zip(&other) {
            *g += 0.8 * c;
        }
        let crowded = score(&glyph, &gray, &mask);
        assert!((alone.gray_mae - crowded.gray_mae).abs() < 0.01, "{} vs {}", alone.gray_mae, crowded.gray_mae);
        assert_eq!(alone.iou_mask, crowded.iou_mask);
    }

    #[test]
    fn edge_band_width() {
        // A vertical edge between columns 9 and 10: boundary pixels are
        // columns 9 and 10, so the band is columns 6..=13.
        let mut mask = Gray::new(20, 5);
        for y in 0..5 {
            for x in 10..20 {
                mask.ink[y * 20 + x] = 1.0;
            }
        }
        let band = edge_band(&mask, BAND_RADIUS);
        let row: Vec<bool> = band[40..60].to_vec();
        let want: Vec<bool> = (0..20).map(|x| (6..=13).contains(&x)).collect();
        assert_eq!(row, want);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0xfc]), "//79/A==");
    }

    #[test]
    fn mean_and_median_skip_nan() {
        assert_eq!(mean_median([3.0, f64::NAN, 1.0, 2.0].into_iter()), Some((2.0, 2.0)));
        assert_eq!(mean_median([1.0, 2.0, 3.0, 10.0].into_iter()), Some((4.0, 2.5)));
        assert_eq!(mean_median([f64::NAN].into_iter()), None);
    }

    struct Fixture {
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A three-glyph corpus: a disc, an L and a ring. The ring has no
    /// potrace.svg, so the runner has to trace it itself.
    fn fixture(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("glyph-tracer-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut l = BezPath::new();
        for (i, p) in [(20.5, 14.2), (52.0, 14.2), (52.0, 150.3), (130.4, 150.3), (130.4, 181.0), (20.5, 181.0)].iter().enumerate() {
            if i == 0 { l.move_to(*p) } else { l.line_to(*p) }
        }
        l.close_path();
        let mut ring = Circle::new((100.0, 100.0), 80.0).to_path(1e-3);
        for el in Circle::new((100.0, 100.0), 45.0).to_path(1e-3).reverse_subpaths().elements() {
            ring.push(*el);
        }
        let glyphs: [(&str, &str, BezPath, usize, usize, bool); 3] = [
            ("alpha", "disc", Circle::new((90.3, 88.6), 70.0).to_path(1e-3), 180, 176, true),
            ("alpha", "L", l, 150, 196, true),
            ("beta", "ring", ring, 200, 200, false),
        ];
        let mut index = String::from("face,glyph,dir,unicode,category,line,leaf,cap_px,threshold,x,y,archive_id\n");
        for (face, glyph, path, w, h, with_svg) in glyphs {
            let rel = format!("{face}/{glyph}");
            let d = dir.join(&rel);
            std::fs::create_dir_all(&d).unwrap();
            let (gray, mask) = ideal_scan(&path, w, h, 0.9);
            gray.save(&d.join("gray.png")).unwrap();
            mask.save(&d.join("mask.png")).unwrap();
            if with_svg {
                std::fs::write(d.join("potrace.svg"), potrace::trace_svg(&mask).unwrap()).unwrap();
            }
            let cap = if glyph == "ring" { 320 } else { 140 };
            index += &format!("{face},{glyph},{rel},0041,cap,48pt,12,{cap},128,100,200,item\n");
        }
        std::fs::write(dir.join("index.csv"), index).unwrap();
        Fixture { dir }
    }

    fn panicking(_: &Gray, _: Option<&Gray>, _: &TraceOptions) -> Trace {
        panic!("tracer is not written yet")
    }

    #[test]
    fn corpus_run_counts_tracer_failures_and_scores_potrace() {
        if !potrace::available() {
            eprintln!("potrace not found; skipping");
            return;
        }
        let fx = fixture("failures");
        let csv = fx.dir.join("scores.csv");
        let html = fx.dir.join("sheet.html");
        let opts = EvalOptions { csv: Some(csv.clone()), sheet: Some(html.clone()), ..Default::default() };
        let report = run_with(&fx.dir, &opts, &panicking).unwrap();

        assert_eq!(report.glyphs.len(), 3);
        assert_eq!(report.glyph_tracer_failures, 3);
        assert_eq!(report.potrace_failures, 0);
        for g in &report.glyphs {
            let m = g.potrace.metrics.as_ref().unwrap();
            assert!(m.iou_mask > 0.97, "{}: potrace iou {}", g.row.dir, m.iou_mask);
            assert!(m.gray_mae < 0.1, "{}: potrace mae {}", g.row.dir, m.gray_mae);
            assert!(g.glyph_tracer.error.as_deref().unwrap().contains("not written yet"));
            // Traced here only where the corpus had no potrace.svg.
            assert_eq!(g.potrace.ms.is_some(), g.row.glyph == "ring");
        }
        let ring = report.glyphs.iter().find(|g| g.row.glyph == "ring").unwrap();
        assert_eq!(ring.potrace.metrics.as_ref().unwrap().contours, 2);
        assert!(report.summary.contains("glyphs 3   glyph-tracer failures 3   potrace failures 0"), "{}", report.summary);
        assert!(report.summary.contains("cap_px < 150 (2 glyphs)"));
        assert!(report.summary.contains("cap_px 150-300 (0 glyphs)"));
        assert!(report.summary.contains("cap_px > 300 (1 glyphs)"));

        let mut rows = csv::Reader::from_path(&csv).unwrap();
        let header = rows.headers().unwrap().clone();
        assert_eq!(header.len(), 29);
        let records: Vec<csv::StringRecord> = rows.records().map(|r| r.unwrap()).collect();
        assert_eq!(records.len(), 6);
        let col = |name: &str| header.iter().position(|h| h == name).unwrap();
        assert_eq!(records.iter().filter(|r| &r[col("status")] == "failed").count(), 3);
        for r in records.iter().filter(|r| &r[col("engine")] == "potrace") {
            assert_eq!(&r[col("status")], "ok");
            assert!(r[col("iou_mask")].parse::<f64>().unwrap() > 0.97);
        }

        let page = std::fs::read_to_string(&html).unwrap();
        assert_eq!(page.matches("<section>").count(), 3);
        assert_eq!(page.matches("data:image/png;base64,iVBOR").count(), 3);
        assert!(!page.contains("http://") && !page.contains("https://"), "the sheet must not reference anything external");

        // The public entry point runs the real tracer; whatever it does
        // must not abort the run.
        run(&fx.dir, &EvalOptions::default()).unwrap();
    }

    #[test]
    fn corpus_run_compares_engines_and_filters() {
        if !potrace::available() {
            eprintln!("potrace not found; skipping");
            return;
        }
        let fx = fixture("compare");
        // A stand-in tracer: the exact shape for the disc (which beats
        // potrace), nothing at all for anything else.
        let tracer = |img: &Gray, _: Option<&Gray>, _: &TraceOptions| {
            let path = if img.width == 180 { Circle::new((90.3, 88.6), 70.0).to_path(1e-3) } else { BezPath::new() };
            Trace { level: 0.5, path }
        };
        let report = run_with(&fx.dir, &EvalOptions::default(), &tracer).unwrap();
        assert_eq!(report.glyph_tracer_failures, 2, "empty outlines count as failures");
        let disc = report.glyphs.iter().find(|g| g.row.glyph == "disc").unwrap();
        let (own, control) = (disc.glyph_tracer.metrics.as_ref().unwrap(), disc.potrace.metrics.as_ref().unwrap());
        assert!(own.gray_mae < control.gray_mae, "{} vs {}", own.gray_mae, control.gray_mae);
        assert!(report.summary.contains("glyph-tracer beats potrace on gray_mae: 1/1 (100.0%)"), "{}", report.summary);

        let only_beta = EvalOptions { face: Some("bet".into()), ..Default::default() };
        let report = run_with(&fx.dir, &only_beta, &tracer).unwrap();
        assert_eq!(report.glyphs.iter().map(|g| g.row.glyph.as_str()).collect::<Vec<_>>(), ["ring"]);

        let first_two = EvalOptions { limit: Some(2), ..Default::default() };
        assert_eq!(run_with(&fx.dir, &first_two, &tracer).unwrap().glyphs.len(), 2);

        let nothing = EvalOptions { face: Some("zzz".into()), ..Default::default() };
        assert!(run_with(&fx.dir, &nothing, &tracer).is_err());
    }

    #[test]
    fn missing_files_fail_that_glyph_only() {
        if !potrace::available() {
            eprintln!("potrace not found; skipping");
            return;
        }
        let fx = fixture("missing");
        std::fs::remove_file(fx.dir.join("alpha/L/mask.png")).unwrap();
        let report = run_with(&fx.dir, &EvalOptions::default(), &panicking).unwrap();
        assert_eq!(report.potrace_failures, 1);
        assert_eq!(report.glyph_tracer_failures, 3);
    }
}
