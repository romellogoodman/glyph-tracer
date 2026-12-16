//! Where the time goes: every stage of the tracer timed on its own over a
//! corpus, single-threaded, image loading left out.
//!
//! ```sh
//! cargo run --release --features stage-timing --example bench -- corpus/
//! ```
//!
//! Each glyph is traced `--repeats` times (default 7) and the fastest run of
//! each stage is kept, which is what stands up on a busy machine. The
//! columns are the mean over the corpus, the share of the whole trace, and
//! the 99th percentile. `--paths FILE` also writes every outline to the last
//! bit (one line per glyph, coordinates as hex), to check that a change made
//! for speed changed nothing else: the two files must be identical.

use glyph_tracer::kurbo::PathEl;
use glyph_tracer::{TraceOptions, contour, fit, gray::Gray, refine, trace_glyph};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Glyph {
    name: String,
    img: Gray,
    mask: Option<Gray>,
}

fn load(corpus: &Path) -> Vec<Glyph> {
    let index = std::fs::read_to_string(corpus.join("index.csv")).expect("corpus/index.csv (see agent_docs/corpus.md)");
    let mut rows = index.lines();
    let header: Vec<&str> = rows.next().unwrap_or("").split(',').collect();
    let col = |name: &str| header.iter().position(|h| *h == name).unwrap_or_else(|| panic!("no {name} column"));
    let (face, glyph, dir) = (col("face"), col("glyph"), col("dir"));
    rows.filter(|row| !row.is_empty())
        .map(|row| {
            // No field of the index is quoted.
            let f: Vec<&str> = row.split(',').collect();
            let d = corpus.join(f[dir]);
            Glyph {
                name: format!("{}/{}", f[face], f[glyph]),
                img: Gray::load(&d.join("gray.png")).expect("gray.png"),
                mask: Gray::load(&d.join("mask.png")).ok(),
            }
        })
        .collect()
}

/// The fastest of the runs so far.
fn keep(best: &mut Duration, run: Duration) {
    *best = (*best).min(run);
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let out = std::hint::black_box(f());
    (out, start.elapsed())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut corpus, mut repeats, mut paths) = (std::env::var_os("GLYPH_CORPUS").map(PathBuf::from), 7usize, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--repeats" => repeats = args.next().and_then(|v| v.parse().ok()).expect("--repeats N"),
            "--paths" => paths = Some(PathBuf::from(args.next().expect("--paths FILE"))),
            _ => corpus = Some(PathBuf::from(a)),
        }
    }
    let corpus = corpus.unwrap_or_else(|| PathBuf::from("corpus"));
    let glyphs = load(&corpus);
    let opts = TraceOptions::default();
    let unrefined = TraceOptions { refine: refine::RefineOptions { enabled: false, ..opts.refine.clone() }, ..opts.clone() };

    const STAGES: usize = 3 + fit::PASSES.len() + 2;
    let mut names = vec!["levels".to_string(), "blur".to_string(), "marching squares".to_string()];
    names.extend(fit::PASSES.iter().map(|p| format!("fit: {p:?}").to_lowercase()));
    names.push("refine".to_string());
    names.push("mask filter, assembly".to_string());

    // Per glyph: every stage, then the whole trace.
    let mut table: Vec<[Duration; STAGES + 1]> = Vec::with_capacity(glyphs.len());
    let mut dump = String::new();
    for g in &glyphs {
        let mut best = [Duration::MAX; STAGES + 1];
        let fitted = trace_glyph(&g.img, g.mask.as_ref(), &unrefined);
        for _ in 0..repeats.max(1) {
            let (_, levels) = timed(|| g.img.levels());
            let (_, blur) = timed(|| g.img.blur(opts.contour.blur_sigma));
            let (_, contour) = timed(|| contour::trace(&g.img, &opts.contour));
            fit::pass_times();
            let (_, whole) = timed(|| trace_glyph(&g.img, g.mask.as_ref(), &opts));
            let passes = fit::pass_times();
            let (_, refining) =
                timed(|| refine::refine(&fitted.path, &g.img, g.mask.as_ref(), fitted.level, &opts.refine));
            let mut run = [Duration::ZERO; STAGES + 1];
            run[0] = levels;
            run[1] = blur;
            run[2] = contour.saturating_sub(levels + blur);
            let mut fitting = Duration::ZERO;
            for (k, p) in fit::PASSES.iter().enumerate() {
                run[3 + k] = passes[*p as usize];
                fitting += passes[*p as usize];
            }
            run[STAGES - 2] = refining;
            run[STAGES - 1] = whole.saturating_sub(contour + fitting + refining);
            run[STAGES] = whole;
            for (b, r) in best.iter_mut().zip(run) {
                keep(b, r);
            }
        }
        table.push(best);
        if paths.is_some() {
            let trace = trace_glyph(&g.img, g.mask.as_ref(), &opts);
            write!(dump, "{} {:08x}", g.name, trace.level.to_bits()).unwrap();
            for el in trace.path.elements() {
                let (op, pts): (char, &[_]) = match el {
                    PathEl::MoveTo(p) => ('M', std::slice::from_ref(p)),
                    PathEl::LineTo(p) => ('L', std::slice::from_ref(p)),
                    PathEl::QuadTo(a, b) => ('Q', &[*a, *b]),
                    PathEl::CurveTo(a, b, c) => ('C', &[*a, *b, *c]),
                    PathEl::ClosePath => ('Z', &[]),
                };
                write!(dump, " {op}").unwrap();
                for p in pts {
                    write!(dump, " {:016x} {:016x}", p.x.to_bits(), p.y.to_bits()).unwrap();
                }
            }
            dump.push('\n');
        }
    }
    if let Some(file) = &paths {
        std::fs::write(file, dump).expect("writing --paths");
    }

    let n = table.len().max(1);
    let column = |k: usize| {
        let mut v: Vec<f64> = table.iter().map(|row| ms(row[k])).collect();
        v.sort_by(f64::total_cmp);
        let mean = v.iter().sum::<f64>() / n as f64;
        (mean, v.get(v.len() / 2).copied().unwrap_or(0.0), v.get(v.len() * 99 / 100).copied().unwrap_or(0.0))
    };
    let (whole, median, p99) = column(STAGES);
    println!("{} glyphs, fastest of {repeats} runs each, single-threaded, ms per glyph\n", table.len());
    println!("{:<24}{:>9}{:>8}{:>9}", "stage", "mean", "share", "p99");
    for (k, name) in names.iter().enumerate() {
        let (mean, _, p99) = column(k);
        println!("{name:<24}{mean:>9.3}{:>7.1}%{p99:>9.3}", 100.0 * mean / whole);
    }
    println!("{:<24}{whole:>9.3}{:>7.1}%{p99:>9.3}   median {median:.3}", "whole trace", 100.0);

    let mut slow: Vec<usize> = (0..table.len()).collect();
    slow.sort_by_key(|&i| std::cmp::Reverse(table[i][STAGES]));
    println!("\nslowest:");
    for &i in slow.iter().take(5) {
        let g = &glyphs[i];
        println!("  {:>7.2} ms  {} ({} x {})", ms(table[i][STAGES]), g.name, g.img.width, g.img.height);
    }
}
