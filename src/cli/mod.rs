//! The command line: arguments, help, and dispatch. Presentation rules are
//! in agent_docs/cli.md; `ui` and `error` are the only places that print.

pub mod compare;
pub mod error;
pub mod eval;
pub mod trace;
pub mod ui;

use clap::builder::styling::{AnsiColor, Effects, Style, Styles};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand};
use std::path::PathBuf;

use error::{Class, CliError};
use glyph_tracer::{TraceOptions, fit};
use ui::Ui;

const STYLES: Styles = Styles::plain()
    .header(AnsiColor::Magenta.on_default().effects(Effects::BOLD))
    .literal(Style::new().bold())
    .usage(Style::new().bold());

const TEMPLATE: &str = "{usage}\n{about}\n\n{all-args}{after-help}";

const ROOT_AFTER: &str = "\x1b[1;35mExamples:\x1b[0m
    glyph-tracer trace letter.png --output letter.svg

    glyph-tracer eval corpus --sheet sheet.html

    glyph-tracer compare letter.png --output figure.svg

\x1b[1;35mLearn more:\x1b[0m
  https://github.com/romellogoodman/glyph-tracer";

const TRACE_AFTER: &str = "\x1b[1;35mExamples:\x1b[0m
    glyph-tracer trace letter.png --output letter.svg

    glyph-tracer trace letter.png --mask letter-mask.png --json

    glyph-tracer trace - < letter.png > letter.svg

\x1b[1;35mNotes:\x1b[0m
  Without --output the SVG goes to stdout and nothing else is printed.
  --output replaces an existing file.
  A FILE of - reads the image from stdin.";

const EVAL_AFTER: &str = "\x1b[1;35mExamples:\x1b[0m
    glyph-tracer eval corpus

    glyph-tracer eval corpus --face plymouth --sheet sheet.html

    glyph-tracer eval corpus --csv scores.csv --json

\x1b[1;35mNotes:\x1b[0m
  The table goes to stdout, tab-separated when stdout is not a terminal.
  Exits 1 when glyph-tracer fails on any glyph; the table is still printed.
  Uses each glyph's potrace.svg, and runs potrace only where one is missing.";

const COMPARE_AFTER: &str = "\x1b[1;35mExamples:\x1b[0m
    glyph-tracer compare letter.png --output figure.svg

    glyph-tracer compare letter.png --mask letter-mask.png --detail 40,12,28,28 --output figure.svg

    glyph-tracer compare letter.png --fill > figure.svg

\x1b[1;35mNotes:\x1b[0m
  The figure has three panels at one scale: the scan, potrace's outline, glyph-tracer's outline.
  --detail takes a box in scan pixels, from the top left corner: X,Y,W,H.
  Without --mask, potrace traces FILE cut to black and white at its Otsu level.
  Without --output the SVG goes to stdout and nothing else is printed.
  Needs potrace on PATH.";

#[derive(Parser)]
#[command(
    name = "glyph-tracer",
    version,
    about = "Trace printed letters from grayscale scans into type-ready outlines",
    override_usage = "glyph-tracer <command> [options]",
    help_template = TEMPLATE,
    after_help = ROOT_AFTER,
    styles = STYLES,
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = false,
    next_display_order = None,
    subcommand_help_heading = "Commands",
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Show help
    #[arg(short = 'h', long, action = ArgAction::Help, global = true, help_heading = "Global Options")]
    help: Option<bool>,

    /// Turn color off
    #[arg(long, global = true, help_heading = "Global Options")]
    pub no_color: bool,

    /// Print the version
    #[arg(short = 'v', long, action = ArgAction::Version, global = true, help_heading = "Global Options")]
    version: Option<bool>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Trace one letter from a scan crop to an SVG outline
    #[command(
        override_usage = "glyph-tracer trace <FILE> [options]",
        help_template = TEMPLATE,
        after_help = TRACE_AFTER,
        next_display_order = None,
    )]
    Trace(trace::TraceArgs),

    /// Score glyph-tracer against potrace on a corpus of scanned letters
    #[command(
        override_usage = "glyph-tracer eval <DIR> [options]",
        help_template = TEMPLATE,
        after_help = EVAL_AFTER,
        next_display_order = None,
    )]
    Eval(eval::EvalArgs),

    /// Draw a figure of one letter: the scan, potrace's outline and glyph-tracer's
    #[command(
        override_usage = "glyph-tracer compare <FILE> [options]",
        help_template = TEMPLATE,
        after_help = COMPARE_AFTER,
        next_display_order = None,
    )]
    Compare(compare::CompareArgs),
}

/// The tracer's settings, shared by `trace` and `eval`.
#[derive(Args, Clone, Debug)]
pub struct Tuning {
    /// Blur the scan by this many pixels before finding the edge
    #[arg(long, value_name = "NUMBER", default_value_t = TraceOptions::default().contour.blur_sigma)]
    blur: f32,

    /// Keep turns sharper than this many degrees as hard corners
    #[arg(long, value_name = "NUMBER", default_value_t = TraceOptions::default().fit.corner_angle)]
    corner_angle: f64,

    /// Where on the ramp from paper (0) to ink (1) the edge is taken (default: halfway, measured per image)
    #[arg(long, value_name = "NUMBER")]
    level: Option<f32>,

    /// Draw a straight line where the edge stays within this many pixels of one
    #[arg(long, value_name = "NUMBER", help = line_tolerance_help())]
    line_tolerance: Option<f64>,

    /// Drop shapes smaller than this many square pixels
    #[arg(long, value_name = "NUMBER", default_value_t = TraceOptions::default().contour.min_area)]
    min_area: f64,

    /// Don't add points at the extremes of curves
    #[arg(long)]
    no_extrema: bool,

    /// Keep the outline within this many pixels of the scan's edge
    #[arg(long, value_name = "NUMBER", help = tolerance_help())]
    tolerance: Option<f64>,
}

/// The automatic tolerances are worked out per letter, so their help text
/// states the rule, generated from the constants so it can't go stale.
fn tolerance_help() -> String {
    format!(
        "Keep the outline within this many pixels of the scan's edge [default: {}% of the letter's size, from {} to {}]",
        fit::TOLERANCE_PER_SIZE * 100.0,
        fit::TOLERANCE_MIN,
        fit::TOLERANCE_MAX
    )
}

fn line_tolerance_help() -> String {
    format!(
        "Draw a straight line where the edge stays within this many pixels of one [default: {} of --tolerance]",
        fit::LINE_TOLERANCE_RATIO
    )
}

impl Tuning {
    /// Validate every setting before any work, and report every problem at once.
    pub fn options(&self, command: &str) -> error::Result<TraceOptions> {
        let mut issues: Vec<(String, String)> = Vec::new();
        let mut check = |ok: bool, name: &str, value: String, rule: &str| {
            if !ok {
                issues.push((name.to_string(), format!("{value} is not {rule}")));
            }
        };
        check(self.blur >= 0.0 && self.blur.is_finite(), "--blur", self.blur.to_string(), "0 or more");
        check(
            self.corner_angle > 0.0 && self.corner_angle < 180.0,
            "--corner-angle",
            self.corner_angle.to_string(),
            "between 0 and 180",
        );
        if let Some(l) = self.level {
            check(l > 0.0 && l < 1.0, "--level", l.to_string(), "between 0 and 1");
        }
        if let Some(t) = self.line_tolerance {
            check(t >= 0.0, "--line-tolerance", t.to_string(), "0 or more");
        }
        check(self.min_area >= 0.0, "--min-area", self.min_area.to_string(), "0 or more");
        if let Some(t) = self.tolerance {
            check(t > 0.0, "--tolerance", t.to_string(), "more than 0");
        }
        if !issues.is_empty() {
            let n = issues.len();
            let mut err = CliError::usage(
                "invalid_arguments",
                format!("Can't run {command}. {} {} invalid.", n, if n == 1 { "option is" } else { "options are" }),
            );
            err.rows = issues;
            return Err(err.recover("See what each option accepts", format!("glyph-tracer {command} --help")));
        }
        let mut o = TraceOptions::default();
        o.contour.blur_sigma = self.blur;
        o.contour.level = self.level;
        o.contour.min_area = self.min_area;
        o.fit.corner_angle = self.corner_angle;
        o.fit.line_tolerance = self.line_tolerance;
        o.fit.tolerance = self.tolerance;
        o.fit.extrema = !self.no_extrema;
        Ok(o)
    }
}

/// Parse, run, report. Returns the process exit code.
pub fn run() -> i32 {
    let raw: Vec<String> = std::env::args().collect();
    // Format and color are needed to report a parse failure, so read them
    // straight from argv; clap validates them again on a successful parse.
    let json = raw.iter().any(|a| a == "--json");
    let no_color = raw.iter().any(|a| a == "--no-color");
    let ui = Ui::resolve(no_color, json);

    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => match e.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
                print_help(&e, &ui);
                return 0;
            }
            ErrorKind::DisplayVersion => {
                if json {
                    println!("{}", serde_json::json!({ "version": env!("CARGO_PKG_VERSION") }));
                } else {
                    println!("{}", env!("CARGO_PKG_VERSION"));
                }
                return 0;
            }
            _ => {
                let err = usage_error(&e, &raw);
                err.report(&ui);
                return err.exit_code();
            }
        },
    };

    let result = match cli.command {
        None => {
            // A bare `glyph-tracer` shows help and succeeds.
            let help = Cli::command().render_help();
            print!("{}", if ui.out.color { help.ansi().to_string() } else { strip_ansi(&help.ansi().to_string()) });
            return 0;
        }
        Some(Command::Trace(args)) => guard("trace", || trace::run(&args, &ui)),
        Some(Command::Eval(args)) => guard("eval", || eval::run(&args, &ui)),
        Some(Command::Compare(args)) => guard("compare", || compare::run(&args, &ui)),
    };
    match result {
        Ok(()) => 0,
        Err(err) => {
            err.report(&ui);
            err.exit_code()
        }
    }
}

/// Help goes to stdout. clap colors its own parts by stream; the section
/// headings we wrote into the after-help text are stripped when color is off.
fn print_help(e: &clap::Error, ui: &Ui) {
    let text = e.render().ansi().to_string();
    print!("{}", if ui.out.color { text } else { strip_ansi(&text) });
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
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

/// A panic inside a command is a bug in glyph-tracer; say so instead of dumping a trace.
fn guard(command: &str, f: impl FnOnce() -> error::Result<()> + std::panic::UnwindSafe) -> error::Result<()> {
    let hook = std::panic::take_hook();
    let message = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let sink = message.clone();
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut m) = sink.lock() {
            if m.is_empty() {
                *m = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            }
        }
    }));
    let result = std::panic::catch_unwind(f);
    std::panic::set_hook(hook);
    match result {
        Ok(r) => r,
        Err(_) => Err(CliError::new(
            Class::Bug,
            "internal_error",
            format!("Unexpected error in glyph-tracer {command}. This is a bug in glyph-tracer."),
        )
        .row("Where", message.lock().map(|m| m.clone()).unwrap_or_default())
        .row("Version", env!("CARGO_PKG_VERSION"))
        .row("Report", "https://github.com/romellogoodman/glyph-tracer/issues")),
    }
}

/// Turn a clap parse failure into a usage error in the house format: name
/// the token, offer at most one close alternative, point to help.
fn usage_error(e: &clap::Error, raw: &[String]) -> CliError {
    let command = raw.iter().skip(1).find(|a| matches!(a.as_str(), "trace" | "eval" | "compare"));
    let path = match command {
        Some(c) => format!("glyph-tracer {c}"),
        None => "glyph-tracer".to_string(),
    };
    let text = |kind: ContextKind| match e.get(kind) {
        Some(ContextValue::String(s)) => Some(s.clone()),
        Some(ContextValue::Strings(v)) => v.first().cloned(),
        Some(other) => Some(other.to_string()),
        None => None,
    };
    let (reason, mut headline) = match e.kind() {
        ErrorKind::UnknownArgument => {
            let arg = text(ContextKind::InvalidArg).unwrap_or_default();
            if arg.starts_with('-') {
                ("unknown_option", format!("Unknown option {arg} for {path}."))
            } else {
                ("invalid_arguments", format!("Unexpected argument {arg} for {path}."))
            }
        }
        ErrorKind::InvalidSubcommand => {
            let sub = text(ContextKind::InvalidSubcommand).unwrap_or_default();
            ("unknown_command", format!("Unknown command {sub} for glyph-tracer."))
        }
        ErrorKind::MissingRequiredArgument => {
            let what = text(ContextKind::InvalidArg).unwrap_or_else(|| "a required argument".into());
            ("invalid_arguments", format!("Can't run {path} without {what}."))
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            let arg = text(ContextKind::InvalidArg).unwrap_or_default();
            let arg = arg.split_whitespace().next().unwrap_or_default().to_string();
            let value = text(ContextKind::InvalidValue).unwrap_or_default();
            if value.is_empty() {
                ("invalid_arguments", format!("Can't use {arg} without a value."))
            } else {
                ("invalid_arguments", format!("Can't use {value} for {arg}. It isn't a valid value."))
            }
        }
        ErrorKind::ArgumentConflict => {
            let a = text(ContextKind::InvalidArg).unwrap_or_default();
            let b = text(ContextKind::PriorArg).unwrap_or_default();
            ("invalid_arguments", format!("Can't use {a} with {b}."))
        }
        _ => {
            let first = e.to_string();
            let first = first.lines().next().unwrap_or_default().trim_start_matches("error: ").to_string();
            ("invalid_arguments", format!("Can't run {path}. {first}."))
        }
    };
    if let Some(s) = text(ContextKind::SuggestedArg).or_else(|| text(ContextKind::SuggestedSubcommand)) {
        headline += &format!(" Did you mean {s}?");
    }
    CliError::usage(reason, headline).recover("See what it accepts", format!("{path} --help"))
}

/// Write a file by way of a temporary file in the same folder, so a failed
/// run never leaves half an output behind.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
