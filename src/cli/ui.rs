//! How the CLI talks: one place for mode detection, color, glyphs and layout.
//! stdout carries the answer, written with `answer`; everything written
//! through `Ui` goes to stderr.

use std::io::IsTerminal;

use super::error::{Class, CliError, cause};

#[derive(Clone, Copy, Debug)]
pub struct Stream {
    /// A terminal that can take glyphs and aligned layout.
    pub rich: bool,
    pub color: bool,
    pub tty: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Ui {
    pub out: Stream,
    pub err: Stream,
    pub json: bool,
}

impl Ui {
    /// Resolve presentation once per run. Color precedence: --no-color, then
    /// a nonempty NO_COLOR, then FORCE_COLOR (0 = off), then per-stream detection.
    pub fn resolve(no_color: bool, json: bool) -> Ui {
        let dumb = std::env::var("TERM").is_ok_and(|t| t == "dumb");
        let no_color_env = std::env::var("NO_COLOR").is_ok_and(|v| !v.is_empty());
        let force = std::env::var("FORCE_COLOR").ok();
        let stream = |tty: bool| {
            let rich = tty && !dumb;
            let color = if no_color || no_color_env {
                false
            } else {
                match force.as_deref() {
                    Some("0") => false,
                    Some(_) => true,
                    None => rich,
                }
            };
            Stream { rich, color, tty }
        };
        Ui { out: stream(std::io::stdout().is_terminal()), err: stream(std::io::stderr().is_terminal()), json }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.err.color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
    }

    /// The one completed result: `✓ Traced          letter.png`.
    pub fn done(&self, verb: &str, target: &str) {
        if self.json {
            return;
        }
        if self.err.rich {
            eprintln!("{} {}{}", self.paint("32", "✓"), self.paint("1", &format!("{verb:<16}")), target);
        } else {
            eprintln!("{verb} {target}");
        }
    }

    /// A supporting label/value row under a result or an error.
    pub fn row(&self, label: &str, value: &str) {
        if self.json {
            return;
        }
        if self.err.rich { eprintln!("  {label:<16}{value}") } else { eprintln!("{label}: {value}") }
    }

    /// A phase of slow work, printed once: `Tracing 1,462 glyphs…`.
    pub fn phase(&self, text: &str) {
        if self.json {
            return;
        }
        if self.err.rich { eprintln!("  {text}…") } else { eprintln!("{text}...") }
    }

    pub fn warn(&self, text: &str) {
        if self.json {
            return;
        }
        if self.err.rich {
            eprintln!("{} {text}", self.paint("33", "!"));
        } else {
            eprintln!("{} {text}", self.paint("33", "Warning:"));
        }
    }

    pub fn error_headline(&self, text: &str) {
        if self.err.rich {
            eprintln!("{} {text}", self.paint("31", "✗"));
        } else {
            eprintln!("{} {text}", self.paint("31", "Error:"));
        }
    }

    /// A next step: what it gets you, then the exact command on its own line.
    pub fn next(&self, benefit: &str, command: &str) {
        if self.json {
            return;
        }
        let pad = if self.err.rich { "  " } else { "" };
        eprintln!();
        eprintln!("{pad}{benefit}:");
        eprintln!("    {}", self.paint("36", command));
    }

    pub fn blank(&self) {
        if !self.json {
            eprintln!();
        }
    }
}

/// Write the answer to stdout: the one way anything gets there.
///
/// A reader that has gone away (`glyph-tracer eval corpus | head -1`) has
/// what it wanted, so a broken pipe ends the run quietly with exit 0. Any
/// other failure, a full disk behind a redirect for one, is a `write_failed`.
pub fn answer(text: &str) -> Result<(), CliError> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => Err(CliError::new(Class::Failed, "write_failed", format!("Failed to write to stdout. {}", cause(&e.into())))),
    }
}

/// `1462` -> `1,462`.
pub fn count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `1 glyph`, `3 glyphs`.
pub fn plural(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", count(n), if n == 1 { "" } else { "s" })
}

/// Compact duration: `42ms`, `3.4s`, `2m 10s`.
pub fn duration(seconds: f64) -> String {
    if seconds < 1.0 {
        format!("{}ms", (seconds * 1000.0).round() as u64)
    } else if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        format!("{}m {}s", (seconds / 60.0) as u64, (seconds % 60.0) as u64)
    }
}

/// A borderless table for stdout. On a terminal columns are padded; anywhere
/// else they are separated by one tab and never padded, so scripts can cut them.
pub fn table(out: &Stream, header: &[&str], rows: &[Vec<String>]) -> String {
    let mut text = String::new();
    if !out.tty {
        text += &header.join("\t");
        text.push('\n');
        for r in rows {
            text += &r.join("\t");
            text.push('\n');
        }
        return text;
    }
    let width = |s: &str| s.chars().count();
    let mut widths: Vec<usize> = header.iter().map(|h| width(h)).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(width(c));
        }
    }
    let mut line = |cells: Vec<&str>| {
        let mut l = String::new();
        for (i, c) in cells.iter().enumerate() {
            l += c;
            if i + 1 < cells.len() {
                l += &" ".repeat(widths[i] - width(c) + 2);
            }
        }
        text += l.trim_end();
        text.push('\n');
    };
    line(header.to_vec());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_durations() {
        assert_eq!(count(999), "999");
        assert_eq!(count(1462), "1,462");
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(plural(1, "glyph"), "1 glyph");
        assert_eq!(plural(2, "glyph"), "2 glyphs");
        assert_eq!(duration(0.042), "42ms");
        assert_eq!(duration(3.44), "3.4s");
        assert_eq!(duration(130.0), "2m 10s");
    }

    #[test]
    fn piped_tables_are_tab_separated() {
        let piped = Stream { rich: false, color: false, tty: false };
        let t = table(&piped, &["A", "B"], &[vec!["1".into(), "22".into()]]);
        assert_eq!(t, "A\tB\n1\t22\n");
        let tty = Stream { rich: true, color: false, tty: true };
        let t = table(&tty, &["Name", "B"], &[vec!["x".into(), "22".into()]]);
        assert_eq!(t, "Name  B\nx     22\n");
    }
}
