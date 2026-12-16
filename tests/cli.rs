//! The command line's contract, as agent_docs/cli.md states it, checked on
//! the built binary: what goes to stdout, what goes to stderr, and the exit
//! code, each asserted on its own.
//!
//! Nothing here needs the corpus. Images are painted in the test; `eval`
//! runs on a two-glyph corpus built in a temp folder and is skipped when
//! `potrace` is not on PATH; the terminal tests run the binary under a
//! pseudo-terminal with `script` and are skipped where that is missing.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_glyph-tracer");

// ---------------------------------------------------------------- helpers

struct Out {
    stdout: String,
    stderr: String,
    code: i32,
}

/// A command with a known environment: none of the color variables, and a
/// TERM that is not `dumb`. Tests that are about those set them again.
fn command(args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.args(args).env_remove("NO_COLOR").env_remove("FORCE_COLOR").env("TERM", "xterm-256color");
    c
}

fn finish(mut c: Command, stdin: Option<&[u8]>) -> Out {
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().expect("the binary runs");
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let o = child.wait_with_output().unwrap();
    Out {
        stdout: String::from_utf8(o.stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(o.stderr).expect("stderr is UTF-8"),
        code: o.status.code().expect("the binary exits, it is not killed"),
    }
}

fn run(args: &[&str]) -> Out {
    finish(command(args), None)
}

fn run_env(args: &[&str], env: &[(&str, &str)]) -> Out {
    let mut c = command(args);
    for (k, v) in env {
        c.env(k, v);
    }
    finish(c, None)
}

/// A fresh folder for one test, under cargo's temp dir for this target.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Paint an image from a coverage function (1 = ink) with a soft,
/// anti-aliased edge, the way a scan has one.
fn paint(path: &Path, w: u32, h: u32, ink: impl Fn(f32, f32) -> f32) {
    let img = image::GrayImage::from_fn(w, h, |x, y| {
        let v = ink(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
        image::Luma([(255.0 * (1.0 - v)).round() as u8])
    });
    img.save(path).unwrap();
}

fn disc(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| r + 0.5 - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
}

fn ring(cx: f32, cy: f32, outer: f32, inner: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| {
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        (outer + 0.5 - d).min(d - inner + 0.5)
    }
}

/// A 64 x 64 scan of a disc, in a fresh folder.
fn disc_png(name: &str) -> (PathBuf, PathBuf) {
    let dir = scratch(name);
    let png = dir.join("disc.png");
    paint(&png, 64, 64, disc(32.0, 32.0, 20.0));
    (dir, png)
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn has_ansi(text: &str) -> bool {
    text.contains('\x1b')
}

/// Exactly one JSON document on one line.
fn one_json_line(text: &str) -> serde_json::Value {
    assert!(text.ends_with('\n'), "ends with a newline: {text:?}");
    assert_eq!(text.trim_end_matches('\n').lines().count(), 1, "one line: {text:?}");
    assert!(!has_ansi(text), "no ANSI in JSON: {text:?}");
    serde_json::from_str(text).unwrap_or_else(|e| panic!("valid JSON ({e}): {text:?}"))
}

/// The usage-error shape: nothing on stdout, exit 2, `Error:` headline,
/// a blank line, then one exact command to run.
fn assert_usage(o: &Out, headline: &str, recovery: &str) {
    assert_eq!(o.code, 2, "stderr: {}", o.stderr);
    assert_eq!(o.stdout, "");
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines[0], format!("Error: {headline}"));
    assert_eq!(lines[lines.len() - 3], "", "a blank line before the recovery: {:?}", o.stderr);
    assert!(lines[lines.len() - 2].ends_with(':'), "{:?}", o.stderr);
    assert_eq!(lines[lines.len() - 1], format!("    {recovery}"));
    assert!(!has_ansi(&o.stderr));
}

// ------------------------------------------------------------------- help

#[test]
fn every_way_to_ask_for_root_help_prints_the_same_screen() {
    let reference = run(&["--help"]);
    assert_eq!(reference.code, 0);
    assert_eq!(reference.stderr, "");
    for args in [&["-h"][..], &["help"], &[], &["help", "help"], &["--no-color", "help"]] {
        let o = run(args);
        assert_eq!(o.code, 0, "{args:?}");
        assert_eq!(o.stderr, "", "{args:?}");
        assert_eq!(o.stdout, reference.stdout, "{args:?}");
    }
}

#[test]
fn root_help_has_its_sections_in_order_and_no_ansi_when_piped() {
    let o = run(&["--help"]);
    let text = &o.stdout;
    assert!(!has_ansi(text), "piped help has no escape codes");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "glyph-tracer <command> [options]");
    assert_eq!(lines[1], "Trace printed letters from grayscale scans into type-ready outlines");
    let mut at = 0;
    for heading in ["Commands:", "Global Options:", "Examples:", "Learn more:"] {
        let found = lines.iter().position(|l| *l == heading).unwrap_or_else(|| panic!("{heading} in {text}"));
        assert!(found > at, "{heading} is out of order");
        assert_eq!(lines[found - 1], "", "a blank line before {heading}");
        at = found;
    }
    assert!(text.ends_with("https://github.com/romellogoodman/glyph-tracer\n"));
}

#[test]
fn commands_are_listed_alphabetically_with_imperative_summaries() {
    let o = run(&["--help"]);
    let lines: Vec<&str> = o.stdout.lines().collect();
    let from = lines.iter().position(|l| *l == "Commands:").unwrap() + 1;
    let listed: Vec<(&str, &str)> = lines[from..]
        .iter()
        .take_while(|l| !l.is_empty())
        .map(|l| {
            let l = l.trim_start();
            let (name, summary) = l.split_once(' ').unwrap();
            (name, summary.trim_start())
        })
        .collect();
    let names: Vec<&str> = listed.iter().map(|(n, _)| *n).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    for name in ["eval", "help", "trace"] {
        assert!(names.contains(&name), "{name} is listed");
    }
    for (name, summary) in listed {
        assert!(summary.chars().next().unwrap().is_uppercase(), "{name}: {summary}");
        assert!(!summary.ends_with('.'), "{name}: no period: {summary}");
        assert!(!summary.contains("subcommand"), "{name}: clap's stock wording: {summary}");
    }
}

#[test]
fn command_help_is_the_same_from_either_side() {
    for command in ["trace", "eval"] {
        let reference = run(&[command, "--help"]);
        assert_eq!(reference.code, 0);
        assert_eq!(reference.stderr, "");
        for args in [&["help", command][..], &[command, "-h"], &["help", command, "--no-color"]] {
            let o = run(args);
            assert_eq!((o.code, o.stderr.as_str()), (0, ""), "{args:?}");
            assert_eq!(o.stdout, reference.stdout, "{args:?}");
        }
    }
}

#[test]
fn trace_help_lists_options_alphabetically_then_global_options() {
    let o = run(&["trace", "--help"]);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines[0], "glyph-tracer trace <FILE> [options]");
    let mut at = 0;
    for heading in ["Arguments:", "Options:", "Global Options:", "Examples:", "Notes:"] {
        let found = lines.iter().position(|l| *l == heading).unwrap_or_else(|| panic!("{heading} in {}", o.stdout));
        assert!(found > at, "{heading} is out of order");
        at = found;
    }
    let long_names = |heading: &str| -> Vec<String> {
        let from = lines.iter().position(|l| *l == heading).unwrap() + 1;
        lines[from..]
            .iter()
            .take_while(|l| !l.is_empty())
            .filter_map(|l| l.split_whitespace().find(|w| w.starts_with("--")).map(|w| w.to_string()))
            .collect()
    };
    let options = long_names("Options:");
    let mut sorted = options.clone();
    sorted.sort();
    assert_eq!(options, sorted);
    for o in ["--blur", "--json", "--mask", "--output", "--tolerance"] {
        assert!(options.iter().any(|n| n == o), "{o} in {options:?}");
    }
    assert_eq!(long_names("Global Options:"), ["--help", "--no-color", "--version"]);
    // The only short options are the standard ones.
    let shorts: Vec<&str> = lines.iter().filter_map(|l| l.trim_start().strip_prefix('-')).filter(|l| !l.starts_with('-')).map(|l| &l[..1]).collect();
    assert_eq!(shorts, ["o", "h", "v"]);
    let before_examples = o.stdout.split("Examples:").next().unwrap();
    for hint in before_examples.split('<').skip(1).map(|h| h.split('>').next().unwrap()) {
        assert!(["FILE", "DIR", "PATH", "NUMBER", "NAME"].contains(&hint), "value hint <{hint}>");
    }
}

#[test]
fn version_prints_only_the_version() {
    let version = env!("CARGO_PKG_VERSION");
    for args in [&["--version"][..], &["-v"], &["trace", "--version"]] {
        let o = run(args);
        assert_eq!((o.code, o.stderr.as_str()), (0, ""), "{args:?}");
        assert_eq!(o.stdout, format!("{version}\n"), "{args:?}");
    }
    let o = run(&["--version", "--json"]);
    assert_eq!((o.code, o.stderr.as_str()), (0, ""));
    assert_eq!(one_json_line(&o.stdout), serde_json::json!({ "version": version }));
}

// ----------------------------------------------------------- usage errors

#[test]
fn unknown_option_offers_one_suggestion() {
    let o = run(&["trace", "x.png", "--blurr", "1"]);
    assert_usage(&o, "Unknown option --blurr for glyph-tracer trace. Did you mean --blur?", "glyph-tracer trace --help");
    assert_eq!(o.stderr.matches("Did you mean").count(), 1);

    let o = run(&["trace", "x.png", "--zzz"]);
    assert_usage(&o, "Unknown option --zzz for glyph-tracer trace.", "glyph-tracer trace --help");
}

#[test]
fn unknown_command() {
    let o = run(&["nope"]);
    assert_usage(&o, "Unknown command nope for glyph-tracer.", "glyph-tracer --help");
    let o = run(&["help", "nope"]);
    assert_usage(&o, "Unknown command nope for glyph-tracer.", "glyph-tracer --help");
    let o = run(&["trac"]);
    assert_usage(&o, "Unknown command trac for glyph-tracer. Did you mean trace?", "glyph-tracer --help");
}

#[test]
fn missing_file_argument() {
    let o = run(&["trace"]);
    assert_usage(&o, "Can't run glyph-tracer trace without <FILE>.", "glyph-tracer trace --help");
    let o = run(&["eval"]);
    assert_usage(&o, "Can't run glyph-tracer eval without <DIR>.", "glyph-tracer eval --help");
}

#[test]
fn bad_values() {
    let o = run(&["trace", "x.png", "--blur", "abc"]);
    assert_usage(&o, "Can't use abc for --blur. It isn't a valid value.", "glyph-tracer trace --help");
    let o = run(&["trace", "x.png", "--blur"]);
    assert_usage(&o, "Can't use --blur without a value.", "glyph-tracer trace --help");
    let o = run(&["trace", "x.png", "extra.png"]);
    assert_usage(&o, "Unexpected argument extra.png for glyph-tracer trace.", "glyph-tracer trace --help");
}

#[test]
fn every_invalid_option_is_reported_at_once_before_any_work() {
    // The file doesn't exist: validation comes first, so that is not what is reported.
    let o = run(&["trace", "no-such-file.png", "--blur", "-1", "--level", "3", "--corner-angle", "200", "--tolerance", "0"]);
    assert_usage(&o, "Can't run trace. 4 options are invalid.", "glyph-tracer trace --help");
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(
        &lines[1..5],
        ["--blur: -1 is not 0 or more", "--corner-angle: 200 is not between 0 and 180", "--level: 3 is not between 0 and 1", "--tolerance: 0 is not more than 0"]
    );

    let o = run(&["trace", "no-such-file.png", "--min-area", "-2"]);
    assert_usage(&o, "Can't run trace. 1 option is invalid.", "glyph-tracer trace --help");
}

#[test]
fn numbers_that_are_not_finite_are_refused() {
    let o = run(&["trace", "x.png", "--blur", "nan", "--level", "nan", "--tolerance", "inf", "--line-tolerance", "inf", "--min-area", "inf", "--corner-angle", "nan"]);
    assert_usage(&o, "Can't run trace. 6 options are invalid.", "glyph-tracer trace --help");
    for name in ["--blur", "--corner-angle", "--level", "--line-tolerance", "--min-area", "--tolerance"] {
        assert!(o.stderr.lines().any(|l| l.starts_with(&format!("{name}: ")) && l.ends_with("is not a number")), "{name} in {}", o.stderr);
    }
}

#[test]
fn usage_errors_with_json_are_one_document_on_stderr() {
    let o = run(&["trace", "x.png", "--bogus", "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!(doc["status"], "action_required");
    assert_eq!(doc["reason"], "unknown_option");
    assert_eq!(doc["message"], "Unknown option --bogus for glyph-tracer trace.");
    assert_eq!(doc["next"][0]["command"], "glyph-tracer trace --help");

    let o = run(&["trace", "x.png", "--json", "--blur", "-1", "--level", "3"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!(doc["status"], "action_required");
    assert_eq!(doc["reason"], "invalid_arguments");
    assert_eq!(doc["message"], "Can't run trace. 2 options are invalid.");
    assert_eq!(doc["data"]["--blur"], "-1 is not 0 or more");
    assert_eq!(doc["data"]["--level"], "3 is not between 0 and 1");

    let o = run(&["eval", "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    assert_eq!(one_json_line(&o.stderr)["reason"], "invalid_arguments");

    let o = run(&["nope", "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    assert_eq!(one_json_line(&o.stderr)["reason"], "unknown_command");
}

// ------------------------------------------------------------------ trace

#[test]
fn trace_prints_the_svg_alone_on_stdout() {
    let (_dir, png) = disc_png("svg-stdout");
    let o = run(&["trace", s(&png)]);
    assert_eq!(o.code, 0);
    assert_eq!(o.stderr, "", "no receipt when the SVG is the answer");
    assert!(o.stdout.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 64 64\">\n"));
    assert!(o.stdout.ends_with("</svg>\n"));
    assert_eq!(o.stdout.matches("<path ").count(), 1);
    assert_eq!(o.stdout.matches('Z').count(), 1, "a disc is one closed contour");

    // `--output -` is stdout too.
    let dash = run(&["trace", s(&png), "--output", "-"]);
    assert_eq!((dash.code, dash.stderr.as_str()), (0, ""));
    assert_eq!(dash.stdout, o.stdout);
}

#[test]
fn trace_to_a_file_puts_the_receipt_on_stderr_and_the_path_on_stdout() {
    let (dir, png) = disc_png("svg-file");
    let svg = dir.join("disc.svg");
    let o = run(&["trace", s(&png), "--output", s(&svg)]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout, format!("{}\n", svg.display()), "a piped stdout gets the bare path");

    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines[0], format!("Traced {}", png.display()));
    assert_eq!(lines[1], format!("Output: {}", svg.display()));
    assert_eq!(lines[2], "Size: 64 x 64 px");
    let labels: Vec<&str> = lines.iter().skip(1).map(|l| l.split(": ").next().unwrap()).collect();
    assert_eq!(labels, ["Output", "Size", "Level", "Contours", "Points", "Time"]);
    assert_eq!(lines[4], "Contours: 1");
    assert!(!has_ansi(&o.stderr));

    let written = std::fs::read_to_string(&svg).unwrap();
    assert_eq!(written, run(&["trace", s(&png)]).stdout, "the file holds what stdout would have");

    // -o is the same option.
    let short = dir.join("short.svg");
    let o = run(&["trace", s(&png), "-o", s(&short)]);
    assert_eq!(o.code, 0);
    assert_eq!(std::fs::read_to_string(&short).unwrap(), written);
}

#[test]
fn trace_replaces_an_existing_output_and_leaves_no_temp_file() {
    let (dir, png) = disc_png("replace");
    let svg = dir.join("out.svg");
    std::fs::write(&svg, "old contents").unwrap();
    let o = run(&["trace", s(&png), "--output", s(&svg)]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(std::fs::read_to_string(&svg).unwrap().starts_with("<svg"));
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    assert_eq!(names, ["disc.png", "out.svg"]);
}

#[test]
fn trace_that_cannot_write_fails_with_write_failed() {
    let (dir, png) = disc_png("unwritable");
    let svg = dir.join("no-such-folder").join("out.svg");
    let o = run(&["trace", s(&png), "--output", s(&svg), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!(doc["status"], "error");
    assert_eq!(doc["reason"], "write_failed");
    assert!(doc["message"].as_str().unwrap().starts_with(&format!("Failed to write {}.", svg.display())));
}

#[test]
fn trace_json_is_one_document_with_the_documented_keys() {
    let (dir, png) = disc_png("json");
    let o = run(&["trace", s(&png), "--json"]);
    assert_eq!((o.code, o.stderr.as_str()), (0, ""));
    let doc = one_json_line(&o.stdout);
    assert_eq!(doc["outcome"], "traced");
    let t = doc["trace"].as_object().unwrap();
    let mut keys: Vec<&str> = t.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, ["contours", "curves", "height", "input", "level", "lines", "nodes", "output", "path", "width"]);
    assert_eq!(t["input"], s(&png));
    assert!(t["output"].is_null());
    assert_eq!((t["width"].as_u64(), t["height"].as_u64()), (Some(64), Some(64)));
    assert_eq!(t["contours"], 1);
    assert_eq!(t["nodes"].as_u64().unwrap(), t["lines"].as_u64().unwrap() + t["curves"].as_u64().unwrap());
    let level = t["level"].as_f64().unwrap();
    assert!(level > 0.3 && level < 0.7, "{level}");
    let path = t["path"].as_str().unwrap();
    assert!(path.starts_with('M') && path.ends_with('Z'));

    // With --output the document names the file and nothing else is printed.
    let svg = dir.join("disc.svg");
    let o = run(&["trace", s(&png), "--json", "--output", s(&svg)]);
    assert_eq!((o.code, o.stderr.as_str()), (0, ""));
    assert_eq!(one_json_line(&o.stdout)["trace"]["output"], s(&svg));
    assert!(svg.exists());

    // Color settings never reach JSON.
    let forced = run_env(&["trace", s(&png), "--json"], &[("FORCE_COLOR", "1")]);
    one_json_line(&forced.stdout);
}

#[test]
fn trace_reads_stdin() {
    let (_dir, png) = disc_png("stdin");
    let bytes = std::fs::read(&png).unwrap();
    let from_file = run(&["trace", s(&png)]);
    let o = finish(command(&["trace", "-"]), Some(&bytes));
    assert_eq!((o.code, o.stderr.as_str()), (0, ""));
    assert_eq!(o.stdout, from_file.stdout);

    let o = finish(command(&["trace", "-"]), Some(b"not an image"));
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(o.stderr, "Error: Couldn't read the image from stdin. It isn't a PNG or JPEG image.\n");
}

#[test]
fn a_reader_that_goes_away_is_not_an_error() {
    // `glyph-tracer trace - | head -1`: stdout is closed before the answer
    // is written. That ends the run quietly; it is not a bug to report.
    let (_dir, png) = disc_png("closed-stdout");
    let bytes = std::fs::read(&png).unwrap();
    for args in [&["trace", "-"][..], &["trace", "-", "--json"]] {
        let mut c = command(args);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        drop(child.stdout.take()); // close the reading end first
        child.stdin.take().unwrap().write_all(&bytes).unwrap(); // then let it trace
        let o = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stderr), "", "{args:?}");
        assert_eq!(o.status.code(), Some(0), "{args:?}");
    }
}

#[test]
fn trace_of_a_missing_file_is_not_found() {
    let dir = scratch("missing");
    let png = dir.join("nope.png");
    let o = run(&["trace", s(&png)]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(o.stderr, format!("Error: Couldn't find {}.\n", png.display()));

    let o = run(&["trace", s(&png), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!((doc["status"].as_str(), doc["reason"].as_str()), (Some("error"), Some("not_found")));
    assert_eq!(doc["message"], format!("Couldn't find {}.", png.display()));
}

#[test]
fn trace_of_something_that_is_not_an_image_is_invalid_image() {
    let dir = scratch("not-image");
    let fake = dir.join("fake.png");
    std::fs::write(&fake, "this is text").unwrap();
    let o = run(&["trace", s(&fake)]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(o.stderr, format!("Error: Couldn't read {}. It isn't a PNG or JPEG image.\n", fake.display()));
    let o = run(&["trace", s(&fake), "--json"]);
    assert_eq!(one_json_line(&o.stderr)["reason"], "invalid_image");

    // A folder is not an image either, and is not a crash.
    let o = run(&["trace", s(&dir), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(one_json_line(&o.stderr)["reason"], "invalid_image");

    // A PNG cut short.
    let (_d, png) = disc_png("truncated");
    let bytes = std::fs::read(&png).unwrap();
    let cut = dir.join("cut.png");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    let o = run(&["trace", s(&cut), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(one_json_line(&o.stderr)["reason"], "invalid_image");
}

#[test]
fn trace_of_a_blank_image_is_no_ink_with_a_way_forward() {
    let dir = scratch("blank");
    let png = dir.join("blank.png");
    paint(&png, 40, 30, |_, _| 0.0);
    let o = run(&["trace", s(&png)]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines[0], format!("Error: Couldn't find a letter in {}. Nothing in it is darker than the level.", png.display()));
    assert!(lines[1].starts_with("Level: "));
    assert_eq!(lines[2], "");
    assert_eq!(*lines.last().unwrap(), format!("    glyph-tracer trace {} --level 0.3", png.display()));

    let o = run(&["trace", s(&png), "--json", "--output", s(&dir.join("blank.svg"))]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!((doc["status"].as_str(), doc["reason"].as_str()), (Some("error"), Some("no_ink")));
    assert!(doc["data"]["Level"].is_string());
    assert!(doc["next"][0]["command"].as_str().unwrap().ends_with("--level 0.3"));
    assert!(!dir.join("blank.svg").exists(), "a failed trace writes nothing");
}

#[test]
fn trace_with_a_mask_of_another_size_is_a_usage_error() {
    let (dir, png) = disc_png("mask-size");
    let mask = dir.join("mask.png");
    paint(&mask, 32, 64, |_, _| 1.0);
    let o = run(&["trace", s(&png), "--mask", s(&mask)]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    assert_eq!(
        o.stderr,
        format!("Error: Can't use --mask {} with {}. They are different sizes.\nImage: 64 x 64 px\nMask: 32 x 64 px\n", mask.display(), png.display())
    );
    let o = run(&["trace", s(&png), "--mask", s(&mask), "--json"]);
    let doc = one_json_line(&o.stderr);
    assert_eq!((doc["status"].as_str(), doc["reason"].as_str()), (Some("action_required"), Some("invalid_arguments")));

    let o = run(&["trace", s(&png), "--mask", s(&dir.join("nope.png"))]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert!(o.stderr.starts_with("Error: Couldn't find "));
}

#[test]
fn trace_with_a_mask_keeps_only_the_masked_letter() {
    // Two discs in the crop; the mask covers the left one.
    let dir = scratch("mask");
    let png = dir.join("two.png");
    let left = disc(30.0, 32.0, 18.0);
    let right = disc(90.0, 32.0, 18.0);
    paint(&png, 120, 64, |x, y| left(x, y).max(right(x, y)));
    let mask = dir.join("mask.png");
    paint(&mask, 120, 64, disc(30.0, 32.0, 18.0));

    let both = run(&["trace", s(&png), "--json"]);
    assert_eq!(one_json_line(&both.stdout)["trace"]["contours"], 2);
    let one = run(&["trace", s(&png), "--mask", s(&mask), "--json"]);
    assert_eq!((one.code, one.stderr.as_str()), (0, ""));
    assert_eq!(one_json_line(&one.stdout)["trace"]["contours"], 1);
}

#[test]
fn trace_options_change_the_outline() {
    let dir = scratch("options");
    let png = dir.join("ring.png");
    paint(&png, 96, 96, ring(48.0, 48.0, 36.0, 20.0));
    let default = run(&["trace", s(&png), "--json"]);
    let doc = one_json_line(&default.stdout);
    assert_eq!(doc["trace"]["contours"], 2, "a ring is an outside and a hole");
    // A level set by hand is the level reported.
    let o = run(&["trace", s(&png), "--json", "--level", "0.25"]);
    assert_eq!(one_json_line(&o.stdout)["trace"]["level"], 0.25);
    // Everything smaller than a huge --min-area is dropped: no letter left.
    let o = run(&["trace", s(&png), "--json", "--min-area", "100000"]);
    assert_eq!(o.code, 1);
    assert_eq!(one_json_line(&o.stderr)["reason"], "no_ink");
}

// ------------------------------------------------------------------- eval

fn potrace_available() -> bool {
    Command::new("potrace").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// A corpus of two glyphs in two faces, in the layout of agent_docs/corpus.md.
/// There is no potrace.svg, so `eval` runs potrace itself.
fn tiny_corpus(name: &str) -> PathBuf {
    let dir = scratch(name);
    let mut index = String::from("face,glyph,dir,unicode,category,line,leaf,cap_px,threshold,x,y,archive_id\n");
    let glyphs: [(&str, &str, u32, u32); 2] = [("alpha", "disc", 140, 120), ("beta", "ring", 320, 200)];
    for (face, glyph, cap, size) in glyphs {
        let rel = format!("{face}/{glyph}");
        let d = dir.join(&rel);
        std::fs::create_dir_all(&d).unwrap();
        let c = size as f32 / 2.0;
        if glyph == "disc" {
            paint(&d.join("gray.png"), size, size, |x, y| 0.9 * disc(c, c, c - 12.0)(x, y).clamp(0.0, 1.0));
            paint(&d.join("mask.png"), size, size, |x, y| if disc(c, c, c - 12.0)(x, y) > 0.5 { 1.0 } else { 0.0 });
        } else {
            paint(&d.join("gray.png"), size, size, |x, y| 0.9 * ring(c, c, c - 12.0, c - 50.0)(x, y).clamp(0.0, 1.0));
            paint(&d.join("mask.png"), size, size, |x, y| if ring(c, c, c - 12.0, c - 50.0)(x, y) > 0.5 { 1.0 } else { 0.0 });
        }
        index += &format!("{face},{glyph},{rel},0041,cap,48pt,12,{cap},128,100,200,item\n");
    }
    std::fs::write(dir.join("index.csv"), index).unwrap();
    dir
}

const EVAL_HEADER: [&str; 12] =
    ["Size", "Tracer", "Glyphs", "Scan Error", "Edge Error", "Edge RMSE", "Edge Bias", "Mask IoU", "Points", "Extrema", "H/V Handles", "Closer"];

#[test]
fn eval_prints_a_tab_separated_table_on_stdout() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("eval-table");
    let o = run(&["eval", s(&corpus)]);
    assert_eq!(o.code, 0, "{}", o.stderr);

    let rows: Vec<Vec<&str>> = o.stdout.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows[0], EVAL_HEADER);
    let shape: Vec<(&str, &str, &str)> = rows[1..].iter().map(|r| (r[0], r[1], r[2])).collect();
    assert_eq!(
        shape,
        [
            ("All", "glyph-tracer", "2"),
            ("All", "potrace", "2"),
            ("Under 150 px", "glyph-tracer", "1"),
            ("Under 150 px", "potrace", "1"),
            ("Over 300 px", "glyph-tracer", "1"),
            ("Over 300 px", "potrace", "1"),
        ]
    );
    for r in &rows {
        assert_eq!(r.len(), EVAL_HEADER.len(), "{r:?}");
        for cell in r {
            assert_eq!(cell.trim(), *cell, "cells are never padded: {cell:?}");
        }
    }
    for r in &rows[1..] {
        assert!(r[3].parse::<f64>().unwrap() < 0.1, "scan error {r:?}");
        assert!(r[4].parse::<f64>().unwrap() < 0.1, "edge error {r:?}");
        assert!(r[7].parse::<f64>().unwrap() > 0.97, "mask IoU {r:?}");
        assert!(r[11].ends_with('%'));
    }
    assert!(!has_ansi(&o.stdout));

    // The receipt and the next step are on stderr, in plain rows.
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines[0], format!("Tracing {} with glyph-tracer and potrace...", corpus.display()));
    assert_eq!(lines[1], format!("Scored 2 glyphs in 2 faces from {}", corpus.display()));
    assert!(lines[2].starts_with("Time: "));
    assert_eq!(*lines.last().unwrap(), format!("    glyph-tracer eval {} --sheet sheet.html", corpus.display()));
    assert!(!has_ansi(&o.stderr));
}

#[test]
fn eval_filters_and_limits() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("eval-filter");
    let o = run(&["eval", s(&corpus), "--face", "bet"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("Scored 1 glyph in 1 face from"));
    assert_eq!(o.stdout.lines().count(), 5, "header, All x 2, Over 300 px x 2:\n{}", o.stdout);

    for limit in [&["--limit", "1"][..], &["-n", "1"]] {
        let o = run(&[&["eval", s(&corpus)], limit].concat());
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(o.stderr.contains("Scored 1 glyph in 1 face from"), "{}", o.stderr);
    }

    let o = run(&["eval", s(&corpus), "--face", "zzz"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert!(o.stderr.contains(&format!("Error: No glyphs in {} match this filter.\nFace: zzz\n", corpus.display())), "{}", o.stderr);
}

#[test]
fn eval_json_is_one_document() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("eval-json");
    let o = run(&["eval", s(&corpus), "--json"]);
    assert_eq!((o.code, o.stderr.as_str()), (0, ""), "with --json nothing is written to stderr");
    let doc = one_json_line(&o.stdout);
    assert_eq!(doc["outcome"], "scored");
    let e = &doc["eval"];
    assert_eq!(e["corpus"], s(&corpus));
    assert_eq!((e["glyphs"].as_u64(), e["faces"].as_u64()), (Some(2), Some(2)));
    assert!(e["seconds"].as_f64().unwrap() >= 0.0);
    assert!(e["csv"].is_null() && e["sheet"].is_null());
    assert_eq!(e["failures"].as_array().unwrap().len(), 0);
    let summary = e["summary"].as_array().unwrap();
    assert_eq!(summary.len(), 6);
    for line in summary {
        let mut keys: Vec<&str> = line.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        // camelCase, as the rules say.
        assert_eq!(keys, ["closer", "edgeBias", "edgeError", "edgeRmse", "engine", "extrema", "glyphs", "hvHandles", "maskIou", "nodes", "scanError", "size"]);
    }
    assert_eq!(summary[0]["engine"], "glyph-tracer");
    assert_eq!(summary[1]["engine"], "potrace");
}

#[test]
fn eval_writes_the_csv_and_the_sheet() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("eval-files");
    let out = scratch("eval-files-out");
    let (csv, sheet) = (out.join("scores.csv"), out.join("sheet.html"));
    let o = run(&["eval", s(&corpus), "--csv", s(&csv), "--sheet", s(&sheet)]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains(&format!("CSV: {}\n", csv.display())));
    assert!(o.stderr.contains(&format!("Sheet: {}\n", sheet.display())));
    assert!(!o.stderr.contains("--sheet sheet.html"), "no hint for a sheet that was just written");

    let text = std::fs::read_to_string(&csv).unwrap();
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    for column in ["face", "glyph", "engine", "status", "gray_mae", "nodes", "trace_ms"] {
        assert!(header.contains(&column), "{column} in {header:?}");
    }
    let rows: Vec<&str> = lines.collect();
    assert_eq!(rows.len(), 4, "one row per glyph and tracer");
    let page = std::fs::read_to_string(&sheet).unwrap();
    assert!(page.to_lowercase().contains("<!doctype html") || page.contains("<html"));
    assert_eq!(page.matches("<section>").count(), 2);

    let o = run(&["eval", s(&corpus), "--json", "--csv", s(&csv)]);
    assert_eq!(one_json_line(&o.stdout)["eval"]["csv"], s(&csv));
}

#[test]
fn eval_usage_and_missing_corpus_errors() {
    let dir = scratch("eval-errors");
    let o = run(&["eval", s(&dir), "--limit", "0"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    assert_eq!(o.stderr.lines().next().unwrap(), "Error: Can't use 0 for --limit. It takes 1 or more.");
    let o = run(&["eval", s(&dir), "--limit", "0", "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (2, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!((doc["status"].as_str(), doc["reason"].as_str()), (Some("action_required"), Some("invalid_arguments")));

    let o = run(&["eval", s(&dir), "--limit", "-1"]);
    assert_usage(&o, "Can't use -1 for --limit. It isn't a valid value.", "glyph-tracer eval --help");
    let o = run(&["eval", s(&dir), "--limit", "many"]);
    assert_usage(&o, "Can't use many for --limit. It isn't a valid value.", "glyph-tracer eval --help");

    // No index.csv: the error ends with the command that builds a corpus.
    let o = run(&["eval", s(&dir)]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(
        o.stderr,
        format!(
            "Error: Couldn't find index.csv in {}.\n\nBuild the corpus from a Phantom Foundry checkout:\n    uv run scripts/corpus.py --foundry <DIR> --out corpus\n",
            dir.display()
        )
    );
    let o = run(&["eval", s(&dir), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    let doc = one_json_line(&o.stderr);
    assert_eq!((doc["status"].as_str(), doc["reason"].as_str()), (Some("error"), Some("not_found")));
    assert_eq!(doc["next"][0]["command"], "uv run scripts/corpus.py --foundry <DIR> --out corpus");

    // An index that isn't one.
    std::fs::write(dir.join("index.csv"), "nothing,useful\n1,2\n").unwrap();
    let o = run(&["eval", s(&dir), "--json"]);
    assert_eq!((o.code, o.stdout.as_str()), (1, ""));
    assert_eq!(one_json_line(&o.stderr)["reason"], "invalid_corpus");
}

#[test]
fn eval_with_a_glyph_that_fails_prints_the_table_and_exits_1() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("eval-partial");
    std::fs::remove_file(corpus.join("alpha/disc/gray.png")).unwrap();
    let o = run(&["eval", s(&corpus)]);
    assert_eq!(o.code, 1);
    assert_eq!(o.stdout.lines().next().unwrap().split('\t').collect::<Vec<_>>(), EVAL_HEADER, "the table is still printed");
    assert!(o.stderr.contains("Error: Traced 1 of 2 glyphs. 1 failed.\n"), "{}", o.stderr);
    assert!(o.stderr.contains("alpha/disc: "), "{}", o.stderr);
    assert!(o.stderr.ends_with(&format!("    glyph-tracer eval {} --json\n", corpus.display())));

    let o = run(&["eval", s(&corpus), "--json"]);
    assert_eq!((o.code, o.stderr.as_str()), (1, ""), "the document on stdout says it all");
    let doc = one_json_line(&o.stdout);
    assert_eq!(doc["outcome"], "partial");
    assert_eq!(doc["eval"]["failures"][0]["glyph"], "disc");
}

// ------------------------------------------------------------------ color

#[test]
fn color_follows_the_documented_precedence() {
    let dir = scratch("color");
    let missing = dir.join("nope.png");
    let args = ["trace", s(&missing)];
    let plain = run(&args);
    assert_eq!(plain.code, 1);
    assert!(!has_ansi(&plain.stderr), "a pipe gets no color by default");

    // FORCE_COLOR turns color on for a pipe; the text is otherwise the same.
    let forced = run_env(&args, &[("FORCE_COLOR", "1")]);
    assert_eq!(forced.code, 1);
    assert!(forced.stderr.starts_with("\x1b[31mError:\x1b[0m "), "{:?}", forced.stderr);
    assert_eq!(strip_ansi(&forced.stderr), plain.stderr);

    // FORCE_COLOR=0 is off.
    assert_eq!(run_env(&args, &[("FORCE_COLOR", "0")]).stderr, plain.stderr);
    // NO_COLOR beats FORCE_COLOR; an empty NO_COLOR is not set.
    assert_eq!(run_env(&args, &[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]).stderr, plain.stderr);
    assert!(has_ansi(&run_env(&args, &[("FORCE_COLOR", "1"), ("NO_COLOR", "")]).stderr));
    // --no-color beats everything, wherever it is written.
    for with_flag in [["--no-color", "trace", s(&missing)], ["trace", s(&missing), "--no-color"]] {
        assert_eq!(run_env(&with_flag, &[("FORCE_COLOR", "1")]).stderr, plain.stderr);
    }
    // TERM=dumb and NO_COLOR change nothing for a pipe.
    assert_eq!(run_env(&args, &[("TERM", "dumb")]).stderr, plain.stderr);
    assert_eq!(run_env(&args, &[("NO_COLOR", "1")]).stderr, plain.stderr);
    // Forced color still wins over TERM=dumb: dumb only says what a terminal can't do.
    assert_eq!(strip_ansi(&run_env(&args, &[("TERM", "dumb"), ("FORCE_COLOR", "1")]).stderr), plain.stderr);
}

#[test]
fn forced_color_never_changes_the_text() {
    let (dir, png) = disc_png("color-text");
    let svg = dir.join("out.svg");
    let force = [("FORCE_COLOR", "1")];

    // Help: the same screen with color stripped, and the headings are what is colored.
    for args in [&["--help"][..], &["trace", "--help"], &["eval", "--help"], &[]] {
        let plain = run(args);
        let colored = run_env(args, &force);
        assert!(has_ansi(&colored.stdout), "{args:?}");
        assert_eq!(strip_ansi(&colored.stdout), plain.stdout, "{args:?}");
        assert!(!has_ansi(&run_env(args, &[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]).stdout));
        assert!(!has_ansi(&run_env(&[args, &["--no-color"]].concat(), &force).stdout));
    }

    // The receipt. Time varies from run to run, so it is left out of the comparison.
    let without_time = |text: &str| text.lines().filter(|l| !l.starts_with("Time")).collect::<Vec<_>>().join("\n");
    let plain = run(&["trace", s(&png), "-o", s(&svg)]);
    let colored = run_env(&["trace", s(&png), "-o", s(&svg)], &force);
    assert_eq!(without_time(&strip_ansi(&colored.stderr)), without_time(&plain.stderr));
    assert_eq!(colored.stdout, plain.stdout, "stdout carries a path, never color");

    // The SVG and usage errors.
    assert!(!has_ansi(&run_env(&["trace", s(&png)], &force).stdout));
    let plain = run(&["trace", s(&png), "--blur", "-1"]);
    let colored = run_env(&["trace", s(&png), "--blur", "-1"], &force);
    assert!(has_ansi(&colored.stderr));
    assert_eq!(strip_ansi(&colored.stderr), plain.stderr);
}

// --------------------------------------------------------------- terminal

/// Run a shell command line under a pseudo-terminal, so the binary sees
/// stdout and stderr as terminals. Returns what the terminal showed and the
/// exit code, or None where `script` can't do this.
fn on_terminal(line: &str, env: &[(&str, &str)]) -> Option<(String, i32)> {
    let script = |line: &str| {
        let mut c = Command::new("script");
        if cfg!(target_os = "linux") {
            c.args(["-qec", line, "/dev/null"]);
        } else {
            c.args(["-q", "/dev/null", "sh", "-c", line]);
        }
        c.env_remove("NO_COLOR").env_remove("FORCE_COLOR").env("TERM", "xterm-256color");
        c.stdin(Stdio::null());
        c
    };
    // `script` must give both streams a terminal and pass the exit code on.
    let probe = script("test -t 1 && test -t 2 && echo is-a-terminal; exit 7").output().ok()?;
    if !String::from_utf8_lossy(&probe.stdout).contains("is-a-terminal") || probe.status.code() != Some(7) {
        return None;
    }
    let mut c = script(line);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().ok()?;
    // A terminal turns \n into \r\n, and macOS's script echoes an
    // end-of-file marker (^D and two backspaces) first.
    let text = String::from_utf8_lossy(&o.stdout).replace('\r', "").replace("^D\u{8}\u{8}", "");
    Some((text, o.status.code()?))
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn shell(args: &[&str]) -> String {
    std::iter::once(BIN).chain(args.iter().copied()).map(quote).collect::<Vec<_>>().join(" ")
}

/// The column (in characters) at which `needle` starts.
fn column(line: &str, needle: &str) -> usize {
    let at = line.find(needle).unwrap_or_else(|| panic!("{needle:?} in {line:?}"));
    line[..at].chars().count()
}

macro_rules! terminal {
    ($line:expr, $env:expr) => {
        match on_terminal($line, $env) {
            Some(result) => result,
            None => {
                eprintln!("no pseudo-terminal from `script`; skipping");
                return;
            }
        }
    };
}

#[test]
fn on_a_terminal_the_receipt_is_laid_out_in_the_gutter() {
    let (dir, png) = disc_png("tty-receipt");
    let svg = dir.join("out.svg");
    let (shown, code) = terminal!(&shell(&["trace", s(&png), "--output", s(&svg)]), &[]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("\x1b[32m✓\x1b[0m "), "the check mark is green: {shown:?}");
    let text = strip_ansi(&shown);
    let lines: Vec<&str> = text.lines().collect();

    assert!(lines[0].starts_with("✓ Traced"), "the result glyph is at column 0: {:?}", lines[0]);
    assert_eq!(column(lines[0], s(&png)), 18);
    let labels = ["Output", "Size", "Level", "Contours", "Points", "Time"];
    assert_eq!(lines.len(), 1 + labels.len(), "{text}");
    for (line, label) in lines[1..].iter().zip(labels) {
        assert!(line.starts_with(&format!("  {label} ")), "{line:?}");
        assert!(!line.contains(&format!("{label}:")), "no colon after a label on a terminal: {line:?}");
        let value = line[2 + label.len()..].trim_start();
        assert_eq!(column(line, value), 18, "values start at column 18: {line:?}");
        assert_eq!(line.chars().take(18).count(), 18);
    }
    assert_eq!(lines[1], format!("  {:<16}{}", "Output", svg.display()));
    assert_eq!(lines[2], format!("  {:<16}{}", "Size", "64 x 64 px"));
    // Both streams are the terminal, so the bare path is not printed again.
    assert_eq!(text.matches(s(&svg)).count(), 1);
}

#[test]
fn on_a_terminal_with_stdout_piped_the_path_still_goes_to_stdout() {
    let (dir, png) = disc_png("tty-split");
    let (svg, captured) = (dir.join("out.svg"), dir.join("stdout.txt"));
    let line = format!("{} > {}", shell(&["trace", s(&png), "--output", s(&svg)]), quote(s(&captured)));
    let (shown, code) = terminal!(&line, &[]);
    assert_eq!(code, 0, "{shown}");
    assert!(strip_ansi(&shown).starts_with("✓ Traced"), "stderr is still a terminal: {shown:?}");
    assert_eq!(std::fs::read_to_string(&captured).unwrap(), format!("{}\n", svg.display()));

    // And the SVG itself, redirected, leaves the terminal silent.
    let line = format!("{} > {}", shell(&["trace", s(&png)]), quote(s(&captured)));
    let (shown, code) = terminal!(&line, &[]);
    assert_eq!((code, shown.as_str()), (0, ""));
    assert!(std::fs::read_to_string(&captured).unwrap().starts_with("<svg"));
}

#[test]
fn on_a_terminal_errors_lead_with_a_cross() {
    let dir = scratch("tty-error");
    let missing = dir.join("nope.png");
    let (shown, code) = terminal!(&shell(&["trace", s(&missing)]), &[]);
    assert_eq!(code, 1);
    assert_eq!(shown, format!("\x1b[31m✗\x1b[0m Couldn't find {}.\n", missing.display()));

    let (shown, code) = terminal!(&shell(&["trace", s(&missing), "--blur", "-1", "--level", "3"]), &[]);
    assert_eq!(code, 2);
    let text = strip_ansi(&shown);
    assert_eq!(
        text,
        format!(
            "✗ Can't run trace. 2 options are invalid.\n  {:<16}-1 is not 0 or more\n  {:<16}3 is not between 0 and 1\n\n  See what each option accepts:\n    glyph-tracer trace --help\n",
            "--blur", "--level"
        )
    );
    assert!(shown.contains("\x1b[36mglyph-tracer trace --help\x1b[0m"), "the command to run is highlighted: {shown:?}");
    assert!(!text.contains("Error:"), "the word is for output without glyphs");
}

#[test]
fn on_a_terminal_color_can_be_turned_off_and_layout_stays() {
    let (dir, png) = disc_png("tty-no-color");
    let svg = dir.join("out.svg");
    let args = ["trace", s(&png), "--output", s(&svg)];
    let (colored, _) = terminal!(&shell(&args), &[]);
    let without_time = |text: &str| text.lines().filter(|l| !l.contains("Time")).collect::<Vec<_>>().join("\n");

    let (shown, code) = terminal!(&shell(&args), &[("NO_COLOR", "1")]);
    assert_eq!(code, 0);
    assert!(!has_ansi(&shown), "NO_COLOR: {shown:?}");
    assert!(shown.starts_with("✓ Traced"), "glyphs and layout don't depend on color: {shown:?}");
    assert_eq!(without_time(&shown), without_time(&strip_ansi(&colored)));

    let (shown, _) = terminal!(&shell(&[&args[..], &["--no-color"]].concat()), &[]);
    assert!(!has_ansi(&shown) && shown.starts_with("✓ Traced"), "--no-color: {shown:?}");
    let (shown, _) = terminal!(&shell(&args), &[("FORCE_COLOR", "0")]);
    assert!(!has_ansi(&shown) && shown.starts_with("✓ Traced"), "FORCE_COLOR=0: {shown:?}");

    // A dumb terminal gets neither color nor glyphs nor alignment.
    let (shown, code) = terminal!(&shell(&args), &[("TERM", "dumb")]);
    assert_eq!(code, 0);
    assert!(!has_ansi(&shown));
    assert!(shown.starts_with(&format!("Traced {}\nOutput: {}\n", png.display(), svg.display())), "{shown:?}");

    // Help on a terminal is colored, and is the piped help once stripped.
    let (shown, code) = terminal!(&shell(&["trace", "--help"]), &[]);
    assert_eq!(code, 0);
    assert!(has_ansi(&shown));
    assert_eq!(strip_ansi(&shown), run(&["trace", "--help"]).stdout);
    let (shown, _) = terminal!(&shell(&["trace", "--help"]), &[("NO_COLOR", "1")]);
    assert_eq!(shown, run(&["trace", "--help"]).stdout);
}

#[test]
fn on_a_terminal_json_is_pretty_and_plain() {
    let (_dir, png) = disc_png("tty-json");
    let (shown, code) = terminal!(&shell(&["trace", s(&png), "--json"]), &[]);
    assert_eq!(code, 0);
    assert!(!has_ansi(&shown));
    assert!(shown.starts_with("{\n  \""), "indented for a person: {shown:?}");
    let doc: serde_json::Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(doc, one_json_line(&run(&["trace", s(&png), "--json"]).stdout), "the same document as when piped");

    // An error document is one line even on a terminal.
    let (shown, code) = terminal!(&shell(&["trace", "nope.png", "--json"]), &[]);
    assert_eq!(code, 1);
    assert_eq!(one_json_line(&shown)["reason"], "not_found");
}

#[test]
fn on_a_terminal_the_eval_table_is_padded_with_two_spaces() {
    if !potrace_available() {
        eprintln!("potrace not found; skipping");
        return;
    }
    let corpus = tiny_corpus("tty-eval");
    let (shown, code) = terminal!(&shell(&["eval", s(&corpus)]), &[]);
    assert_eq!(code, 0, "{shown}");
    let text = strip_ansi(&shown);
    assert!(!text.contains('\t'), "no tabs on a terminal");
    let lines: Vec<&str> = text.lines().collect();

    // Progress, then the result and its rows, in the gutter.
    assert_eq!(lines[0], format!("  Tracing {} with glyph-tracer and potrace…", corpus.display()));
    assert!(lines[1].starts_with("✓ Scored"));
    assert_eq!(column(lines[1], "2 glyphs in 2 faces"), 18);
    assert!(lines[2].starts_with(&format!("  {:<16}", "Time")));
    assert_eq!(lines[3], "");

    // The table: columns line up, with two spaces after the widest cell.
    let header = lines.iter().position(|l| l.starts_with("Size ")).expect("a header row");
    let table = &lines[header..header + 7];
    let starts: Vec<usize> = EVAL_HEADER.iter().map(|h| column(table[0], h)).collect();
    assert_eq!(starts[0], 0);
    assert_eq!(starts[1], "Under 150 px".len() + 2, "the widest Size cell plus two spaces");
    assert_eq!(starts[2], starts[1] + "glyph-tracer".len() + 2);
    for row in &table[1..] {
        let chars: Vec<char> = row.chars().collect();
        for &at in &starts[1..] {
            assert_eq!(chars[at - 1], ' ', "{row:?}");
            assert_eq!(chars[at - 2], ' ', "{row:?}");
            assert_ne!(chars[at], ' ', "a cell starts at column {at}: {row:?}");
        }
        assert_eq!(row.trim_end(), *row, "no trailing spaces");
    }
    assert!(table[1].starts_with("All "));
    assert_eq!(lines[header + 7], "");
    assert_eq!(lines[header + 8], "  See the worst glyphs side by side:");
    assert_eq!(lines[header + 9], format!("    glyph-tracer eval {} --sheet sheet.html", corpus.display()));
}
