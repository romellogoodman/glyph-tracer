use super::*;
use kurbo::{PathEl, Point};

/// Train-corpus probe for tuning. Not part of `cargo test`:
/// `GLYPH_CORPUS=corpus cargo test --release refine_probe -- --ignored --nocapture`
#[test]
#[ignore]
fn refine_probe() {
    let Ok(root) = std::env::var("GLYPH_CORPUS") else { return };
    let root = std::path::Path::new(&root);
    let held: Vec<String> = std::fs::read_to_string("hillclimb/split.txt")
        .expect("split")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .collect();
    let index = std::fs::read_to_string(root.join("index.csv")).expect("index.csv");
    let mut base = crate::TraceOptions::default();
    base.refine.enabled = false;
    let mut sigmas = Vec::new();
    // phase histograms: [variant][bin]
    let mut hist = [[0usize; 10]; 3];
    for line in index.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let (face, dir) = (cols[0], cols[2]);
        if held.iter().any(|f| f == face) {
            continue;
        }
        let Ok(gray) = Gray::load(&root.join(dir).join("gray.png")) else { continue };
        let Ok(mask) = Gray::load(&root.join(dir).join("mask.png")) else { continue };
        let t = crate::trace_glyph(&gray, Some(&mask), &base);
        let raw = RefineOptions { blur: Some(0.0), ..RefineOptions::default() };
        let lin = RefineOptions::default();
        let (p_raw, _) = refine_with_stats(&t.path, &gray, Some(&mask), t.level, &raw);
        let (p_lin, st) = refine_with_stats(&t.path, &gray, Some(&mask), t.level, &lin);
        sigmas.push(st.sigma);
        for (v, path) in [&t.path, &p_raw, &p_lin].into_iter().enumerate() {
            let mut cur = Point::ZERO;
            for (k, el) in path.elements().iter().enumerate() {
                match *el {
                    PathEl::MoveTo(p) => cur = p,
                    PathEl::LineTo(p) => {
                        // judge by the fitted line, so all variants use the same set
                        let (PathEl::LineTo(q) | PathEl::CurveTo(_, _, q) | PathEl::MoveTo(q)) = t.path.elements()[k - 1] else { cur = p; continue };
                        let PathEl::LineTo(r) = t.path.elements()[k] else { unreachable!() };
                        let d = r - q;
                        if d.y.abs() > 20.0 && d.x.abs() < 0.1 {
                            let x = 0.5 * (cur.x + p.x);
                            hist[v][((x - x.floor()) * 10.0) as usize % 10] += 1;
                        } else if d.x.abs() > 20.0 && d.y.abs() < 0.1 {
                            let y = 0.5 * (cur.y + p.y);
                            hist[v][((y - y.floor()) * 10.0) as usize % 10] += 1;
                        }
                        cur = p;
                    }
                    PathEl::CurveTo(_, _, p) => cur = p,
                    _ => {}
                }
            }
        }
    }
    sigmas.sort_by(|a, b| a.total_cmp(b));
    let q = |f: f64| sigmas[((sigmas.len() - 1) as f64 * f) as usize];
    eprintln!("sigma: min {:.2} p10 {:.2} p50 {:.2} p90 {:.2} max {:.2}", q(0.0), q(0.1), q(0.5), q(0.9), q(1.0));
    for (name, h) in ["fit", "raw", "linearised"].iter().zip(hist) {
        eprintln!("{name:11} phase of axis-aligned lines (0 = pixel boundary, 0.5 = pixel centre): {h:?}");
    }
}

#[test]
#[ignore]
fn extrema_probe() {
    use kurbo::{CubicBez, ParamCurve, ParamCurveExtrema};
    let Ok(root) = std::env::var("GLYPH_CORPUS") else { return };
    let root = std::path::Path::new(&root);
    let held: Vec<String> = std::fs::read_to_string("hillclimb/split.txt").unwrap().lines().map(|l| l.trim().to_string()).collect();
    let index = std::fs::read_to_string(root.join("index.csv")).expect("index.csv");
    let mut base = crate::TraceOptions::default();
    base.refine.enabled = false;
    let cubics = |p: &BezPath| -> Vec<Option<CubicBez>> {
        let mut out = Vec::new();
        let mut cur = Point::ZERO;
        for el in p.elements() {
            match *el {
                PathEl::MoveTo(q) => { cur = q; out.push(None) }
                PathEl::LineTo(q) => { cur = q; out.push(None) }
                PathEl::CurveTo(a, b, q) => { out.push(Some(CubicBez::new(cur, a, b, q))); cur = q }
                _ => out.push(None),
            }
        }
        out
    };
    let bulge = |c: &CubicBez| {
        let chord = c.p3 - c.p0;
        let len = chord.hypot();
        (1..16).map(|i| { let v = c.eval(i as f64 / 16.0) - c.p0; (chord.cross(v) / len).abs() }).fold(0.0, f64::max)
    };
    let inner = |c: &CubicBez| if bulge(c) < 0.5 { 0 } else { c.extrema().iter().filter(|&&t| t > 0.02 && t < 0.98).count() };
    let (mut b_tot, mut a_tot, mut grew, mut shown) = (0, 0, 0, 0);
    for line in index.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let (face, dir) = (cols[0], cols[2]);
        if held.iter().any(|f| f == face) { continue }
        let Ok(gray) = Gray::load(&root.join(dir).join("gray.png")) else { continue };
        let Ok(mask) = Gray::load(&root.join(dir).join("mask.png")) else { continue };
        let t = crate::trace_glyph(&gray, Some(&mask), &base);
        let (p, _) = refine_with_stats(&t.path, &gray, Some(&mask), t.level, &RefineOptions::default());
        for (cb, ca) in cubics(&t.path).iter().zip(cubics(&p)) {
            let (Some(cb), Some(ca)) = (cb, ca) else { continue };
            let (nb, na) = (inner(cb), inner(&ca));
            b_tot += nb; a_tot += na;
            if na > nb {
                let all = |c: &CubicBez| c.extrema().len();
                let kind = if all(cb) == all(&ca) && bulge(cb) < 0.5 { "bulge" } else if all(cb) == all(&ca) { "end_t" } else { "new" };
                eprintln!("KIND {kind}");
                grew += 1;
                if shown < 40 && kind != "bulge" { shown += 1; eprintln!("{dir}\n  before {cb:?} bulge {:.2} ext {:?}\n  after  {ca:?} bulge {:.2} ext {:?}", bulge(cb), cb.extrema(), bulge(&ca), ca.extrema()); }
            }
        }
    }
    eprintln!("interior extrema before {b_tot} after {a_tot}; cubics that gained one: {grew}");
}
