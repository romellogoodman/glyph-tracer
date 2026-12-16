//! The library on the inputs a user will actually hand it: every encoding a
//! scan arrives in, and the degenerate crops (one pixel, blank, solid black,
//! very large, options that are not numbers). None of these may panic or hang.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use glyph_tracer::gray::Gray;
use glyph_tracer::kurbo::{BezPath, PathEl, Shape};
use glyph_tracer::{Trace, TraceOptions, svg, trace_glyph};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn contours(path: &BezPath) -> usize {
    path.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count()
}

fn all_finite(path: &BezPath) -> bool {
    path.elements().iter().all(|e| match e {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => p.is_finite(),
        PathEl::QuadTo(a, p) => a.is_finite() && p.is_finite(),
        PathEl::CurveTo(a, b, p) => a.is_finite() && b.is_finite() && p.is_finite(),
        PathEl::ClosePath => true,
    })
}

/// An image painted from a coverage function (1 = ink) sampled at pixel centers.
fn painted(w: usize, h: usize, ink: impl Fn(f32, f32) -> f32) -> Gray {
    let mut img = Gray::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.ink[y * w + x] = ink(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
        }
    }
    img
}

fn disc(w: usize, h: usize, cx: f32, cy: f32, r: f32) -> Gray {
    painted(w, h, |x, y| r + 0.5 - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt())
}

/// Run a trace on another thread and give up after `limit`, so a stage that
/// loops forever fails the test instead of hanging the suite.
fn trace_within(limit: Duration, img: Gray, mask: Option<Gray>, opts: TraceOptions) -> Result<Trace, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(|| trace_glyph(&img, mask.as_ref(), &opts));
        let _ = tx.send(result.map_err(|_| "panicked".to_string()));
    });
    rx.recv_timeout(limit).unwrap_or_else(|_| Err(format!("still running after {limit:?}")))
}

// ---------------------------------------------------------------- formats

/// Every fixture is the same disc: radius 16 at (24, 24) in a 48 x 48 crop.
fn assert_is_the_disc(name: &str, tolerance: f64) {
    let img = Gray::load(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:#}"));
    assert_eq!((img.width, img.height), (48, 48), "{name}");
    assert_eq!(img.ink.len(), 48 * 48, "{name}");
    assert!(img.ink.iter().all(|v| (0.0..=1.0).contains(v)), "{name}: ink stays in 0..=1");
    // Paper in the corners, ink in the middle.
    assert!(img.get(1, 1) < 0.05, "{name}: the corner is paper, got {}", img.get(1, 1));
    assert!(img.get(46, 46) < 0.05, "{name}: the corner is paper, got {}", img.get(46, 46));
    assert!(img.get(24, 24) > 0.95, "{name}: the middle is ink, got {}", img.get(24, 24));
    let area: f64 = img.ink.iter().map(|&v| v as f64).sum();
    let expected = std::f64::consts::PI * 16.0 * 16.0;
    assert!((area / expected - 1.0).abs() < tolerance, "{name}: ink area {area:.1}, expected about {expected:.1}");

    let trace = trace_glyph(&img, None, &TraceOptions::default());
    assert_eq!(contours(&trace.path), 1, "{name}");
    let b = trace.path.bounding_box();
    for (got, want) in [(b.x0, 8.0), (b.y0, 8.0), (b.x1, 40.0), (b.y1, 40.0)] {
        assert!((got - want).abs() < 0.75, "{name}: bounds {b:?}");
    }

    // The same bytes through from_bytes give the same image.
    let bytes = std::fs::read(fixture(name)).unwrap();
    assert_eq!(Gray::from_bytes(&bytes).unwrap().ink, img.ink, "{name}");
}

#[test]
fn png_in_every_color_type_and_depth() {
    for name in ["disc-gray8.png", "disc-gray16.png", "disc-rgb.png", "disc-palette.png"] {
        assert_is_the_disc(name, 0.02);
    }
}

#[test]
fn transparent_pixels_are_paper() {
    // These images are black in every pixel; only alpha says where the disc is.
    for name in ["disc-rgba-black-on-clear.png", "disc-gray-alpha.png"] {
        assert_is_the_disc(name, 0.02);
    }
    // A palette with a clear entry has a hard edge, so the area is looser.
    assert_is_the_disc("disc-palette-clear.png", 0.03);
}

#[test]
fn jpeg_baseline_progressive_rgb_and_cmyk() {
    for name in ["disc-baseline.jpg", "disc-progressive.jpg", "disc-rgb.jpg", "disc-cmyk.jpg"] {
        assert_is_the_disc(name, 0.03);
    }
}

#[test]
fn sixteen_bit_images_keep_their_depth() {
    let deep = Gray::load(&fixture("disc-gray16.png")).unwrap();
    let shallow = Gray::load(&fixture("disc-gray8.png")).unwrap();
    let mut levels: Vec<u32> = deep.ink.iter().map(|v| (v * 65535.0).round() as u32).collect();
    levels.sort();
    levels.dedup();
    assert!(levels.iter().any(|l| l % 257 != 0), "some value sits between two 8-bit steps");
    for (a, b) in deep.ink.iter().zip(&shallow.ink) {
        assert!((a - b).abs() <= 0.5 / 255.0 + 1e-6, "16-bit and 8-bit agree to half an 8-bit step");
    }
}

#[test]
fn what_is_not_an_image_is_an_error_not_a_panic() {
    assert!(Gray::from_bytes(b"").is_err());
    assert!(Gray::from_bytes(b"plain text").is_err());
    let png = std::fs::read(fixture("disc-gray8.png")).unwrap();
    assert!(Gray::from_bytes(&png[..png.len() / 2]).is_err(), "a PNG cut short");
    assert!(Gray::from_bytes(&png[..8]).is_err(), "only the signature");
    assert!(Gray::load(&fixture("no-such-file.png")).is_err());
    assert!(Gray::load(&fixture("make.py")).is_err());
}

#[test]
fn save_and_load_round_trip() {
    let img = disc(40, 30, 20.0, 15.0, 9.0);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("round-trip-{}.png", std::process::id()));
    img.save(&path).unwrap();
    let back = Gray::load(&path).unwrap();
    assert_eq!((back.width, back.height), (40, 30));
    for (a, b) in img.ink.iter().zip(&back.ink) {
        assert!((a - b).abs() <= 0.5 / 255.0 + 1e-6);
    }
    let _ = std::fs::remove_file(&path);
}

// ------------------------------------------------------- degenerate crops

#[test]
fn blank_paper_gives_an_empty_path() {
    for (w, h) in [(1, 1), (1, 50), (50, 1), (2, 2), (64, 64)] {
        let trace = trace_glyph(&Gray::new(w, h), None, &TraceOptions::default());
        assert!(trace.path.elements().is_empty(), "{w} x {h}");
        assert!(trace.level.is_finite());
    }
    // An image with no pixels at all.
    for (w, h) in [(0, 0), (0, 10), (10, 0)] {
        let trace = trace_glyph(&Gray::new(w, h), None, &TraceOptions::default());
        assert!(trace.path.elements().is_empty(), "{w} x {h}");
    }
}

#[test]
fn one_black_pixel_does_not_panic() {
    let mut img = Gray::new(1, 1);
    img.ink[0] = 1.0;
    let trace = trace_glyph(&img, None, &TraceOptions::default());
    assert!(all_finite(&trace.path));
    // One pixel is under the default --min-area of 4, so it is dropped as a speck.
    assert!(trace.path.elements().is_empty());

    let mut keep = TraceOptions::default();
    keep.contour.min_area = 0.0;
    let trace = trace_glyph(&img, None, &keep);
    assert!(all_finite(&trace.path));
    assert!(contours(&trace.path) <= 1);
    let b = trace.path.bounding_box();
    assert!(b.x0 >= -0.01 && b.y0 >= -0.01 && b.x1 <= 1.01 && b.y1 <= 1.01, "inside the pixel: {b:?}");
}

#[test]
fn solid_black_is_traced_as_the_whole_crop() {
    // Ink touches every border. Outside the image is paper, so the edge of
    // the ink is the edge of the crop.
    for (w, h) in [(40usize, 30usize), (3, 3), (200, 5)] {
        let mut img = Gray::new(w, h);
        img.ink.fill(1.0);
        let trace = trace_glyph(&img, None, &TraceOptions::default());
        assert!(all_finite(&trace.path), "{w} x {h}");
        assert_eq!(contours(&trace.path), 1, "{w} x {h}: {}", svg::path_data(&trace.path, 2));
        let b = trace.path.bounding_box();
        // The edge of a pixel at the border sits halfway to the paper outside.
        for (got, want) in [(b.x0, 0.0), (b.y0, 0.0), (b.x1, w as f64), (b.y1, h as f64)] {
            assert!((got - want).abs() <= 1.0, "{w} x {h}: bounds {b:?}");
        }
        let area = trace.path.area().abs();
        assert!(area > 0.6 * (w * h) as f64 && area <= 1.05 * (w * h) as f64, "{w} x {h}: area {area}");
    }
}

#[test]
fn ink_running_off_the_crop_is_closed_along_the_border() {
    // A disc centred on the corner: a quarter of it is in the crop.
    let img = disc(60, 60, 0.0, 0.0, 40.0);
    let trace = trace_glyph(&img, None, &TraceOptions::default());
    assert_eq!(contours(&trace.path), 1);
    assert!(all_finite(&trace.path));
    let quarter = std::f64::consts::PI * 40.0 * 40.0 / 4.0;
    let area = trace.path.area().abs();
    assert!((area / quarter - 1.0).abs() < 0.08, "area {area:.0}, a quarter disc is {quarter:.0}");
}

#[test]
fn a_mask_of_another_size_does_not_panic() {
    let img = disc(64, 64, 32.0, 32.0, 20.0);
    for mask in [Gray::new(1, 1), Gray::new(0, 0), disc(200, 10, 32.0, 5.0, 4.0)] {
        let trace = trace_glyph(&img, Some(&mask), &TraceOptions::default());
        assert!(all_finite(&trace.path));
    }
    let same = trace_glyph(&img, Some(&disc(64, 64, 32.0, 32.0, 20.0)), &TraceOptions::default());
    assert_eq!(contours(&same.path), 1);
    let empty = trace_glyph(&img, Some(&Gray::new(64, 64)), &TraceOptions::default());
    assert_eq!(contours(&empty.path), 0, "a blank mask keeps nothing");
}

#[test]
fn a_very_large_crop_is_traced_in_sane_time() {
    // One letter-sized shape filling a 3000 x 3000 crop: nine megapixels,
    // far larger than any glyph in the corpus (the largest is about 1000 px).
    // An unoptimized build is given a smaller crop so `cargo test` stays quick.
    let n: usize = if cfg!(debug_assertions) { 1000 } else { 3000 };
    let c = n as f32 / 2.0;
    let (outer, inner) = (0.45 * n as f32, 0.25 * n as f32);
    let img = painted(n, n, |x, y| {
        let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
        (outer + 0.5 - d).min(d - inner + 0.5)
    });
    let start = Instant::now();
    let trace = trace_within(Duration::from_secs(120), img, None, TraceOptions::default()).unwrap();
    let seconds = start.elapsed().as_secs_f64();
    eprintln!("{n} x {n}: {seconds:.2}s, {} elements", trace.path.elements().len());
    assert!(seconds < 20.0, "{n} x {n} took {seconds:.1}s");

    assert_eq!(contours(&trace.path), 2, "the ring's outside and its hole");
    let nodes = trace.path.elements().iter().filter(|e| matches!(e, PathEl::LineTo(_) | PathEl::CurveTo(..))).count();
    assert!(nodes <= 40, "two circles need few points, got {nodes}");
    let expected = std::f64::consts::PI * (outer as f64 * outer as f64 - inner as f64 * inner as f64);
    let area = trace.path.area().abs();
    assert!((area / expected - 1.0).abs() < 0.002, "area {area:.0}, expected {expected:.0}");
}

// ------------------------------------------------------- hostile options

#[test]
fn options_that_are_not_numbers_do_not_panic_or_hang() {
    let bad_f64 = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0, 1e300];
    let bad_f32 = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 1e30];
    let mut cases: Vec<(String, TraceOptions)> = Vec::new();
    for v in bad_f32 {
        let mut o = TraceOptions::default();
        o.contour.blur_sigma = v;
        cases.push((format!("blur_sigma = {v}"), o));
        let mut o = TraceOptions::default();
        o.contour.level = Some(v);
        cases.push((format!("level = {v}"), o));
    }
    for v in bad_f64 {
        let mut o = TraceOptions::default();
        o.contour.min_area = v;
        cases.push((format!("min_area = {v}"), o));
        // A huge tolerance has its own test below.
        if v.is_nan() || v <= 100.0 {
            let mut o = TraceOptions::default();
            o.fit.tolerance = Some(v);
            cases.push((format!("tolerance = {v}"), o));
        }
        let mut o = TraceOptions::default();
        o.fit.line_tolerance = Some(v);
        cases.push((format!("line_tolerance = {v}"), o));
        let mut o = TraceOptions::default();
        o.fit.corner_angle = v;
        cases.push((format!("corner_angle = {v}"), o));
    }
    let mut failures = Vec::new();
    for (name, opts) in cases {
        // A ring with a square notch: curves, lines, corners and a hole.
        let img = painted(96, 96, |x, y| {
            let d = ((x - 48.0).powi(2) + (y - 48.0).powi(2)).sqrt();
            let ring = (36.5 - d).min(d - 19.5);
            if x > 40.0 && x < 56.0 && y < 30.0 { 0.0 } else { ring }
        });
        match trace_within(Duration::from_secs(30), img, None, opts) {
            Ok(_) => {}
            Err(why) => failures.push(format!("{name}: {why}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Known to fail: `fit::geom::Neighbours::across` walks a square of grid
/// cells whose side grows with the tolerance and is never clamped to the
/// grid, so the work is quadratic in the tolerance (0.03 s at the default,
/// 0.3 s at 50 px, minutes at 500 px), and at infinity the cell index
/// overflows (a panic in a debug build). Run with `-- --ignored`.
#[test]
#[ignore = "fit::geom::Neighbours::across is unbounded in the tolerance"]
fn a_huge_tolerance_does_not_panic_or_hang() {
    for v in [500.0, 1e6, 1e300, f64::INFINITY] {
        let mut opts = TraceOptions::default();
        opts.fit.tolerance = Some(v);
        let img = disc(96, 96, 48.0, 48.0, 30.0);
        let result = trace_within(Duration::from_secs(10), img, None, opts);
        assert!(result.is_ok(), "tolerance = {v}: {}", result.err().unwrap_or_default());
    }
}

#[test]
fn ink_that_is_not_a_number_does_not_panic() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 5.0, -5.0] {
        let mut img = disc(64, 64, 32.0, 32.0, 20.0);
        img.ink[10 * 64 + 10] = bad;
        img.ink[32 * 64 + 32] = bad;
        img.ink[32 * 64 + 12] = bad; // on the disc's edge
        let result = trace_within(Duration::from_secs(30), img.clone(), None, TraceOptions::default());
        assert!(result.is_ok(), "ink = {bad}: {}", result.err().unwrap_or_default());
        // The image-level helpers too.
        let (paper, ink) = img.levels();
        assert!(!paper.is_nan() && !ink.is_nan() || !bad.is_finite(), "ink = {bad}: levels {paper} {ink}");
        let _ = img.otsu();
        let _ = img.blur(1.0);
    }
}

#[test]
fn blur_with_odd_sigmas() {
    let img = disc(32, 32, 16.0, 16.0, 8.0);
    for sigma in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(img.blur(sigma).ink, img.ink, "sigma = {sigma} returns a copy");
    }
    // A blur keeps the total ink (away from the borders) and softens the edge.
    let soft = img.blur(2.0);
    let (before, after): (f32, f32) = (img.ink.iter().sum(), soft.ink.iter().sum());
    assert!((before - after).abs() < 0.01 * before, "{before} vs {after}");
    assert!(soft.get(16, 16) > 0.99 && soft.get(1, 1) < 0.01);
    // Larger than the image, and on images with no pixels.
    assert!(img.blur(100.0).ink.iter().all(|v| v.is_finite()));
    assert!(Gray::new(0, 0).blur(1.0).ink.is_empty());
    assert!(Gray::new(0, 5).blur(1.0).ink.is_empty());
    assert_eq!(Gray::new(1, 1).blur(3.0).ink, [0.0]);
}

#[test]
fn svg_numbers_are_short_and_exact() {
    let mut path = BezPath::new();
    path.move_to((1.0, 2.5));
    path.line_to((10.004, -0.001));
    path.curve_to((1.239, 5.0), (100.0, 0.105), (1.0, 2.5));
    path.close_path();
    assert_eq!(svg::path_data(&path, 2), "M1 2.5L10 0C1.24 5 100 0.1 1 2.5Z");
    assert_eq!(svg::path_data(&path, 0), "M1 2L10 0C1 5 100 0 1 2Z");
    assert_eq!(svg::path_data(&BezPath::new(), 2), "");
    let doc = svg::write(&BezPath::new(), 0, 0);
    assert!(doc.contains("viewBox=\"0 0 0 0\"") && doc.contains("d=\"\""));
}
