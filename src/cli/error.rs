//! Every failure the CLI can report: one class, one stable reason, one exit code.

use serde_json::json;

use super::ui::Ui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    /// Bad or missing input on the command line. Exit 2.
    Usage,
    /// A file or tool the command needs isn't there. Exit 1 (missing tool: 2).
    NotFound,
    /// Reading, decoding or writing failed. Exit 1.
    Failed,
    /// Some items of a bulk run failed. Exit 1.
    Partial,
    /// A bug in glyph-tracer. Exit 1.
    Bug,
}

#[derive(Clone, Debug)]
pub struct CliError {
    pub class: Class,
    /// Stable snake_case code; scripts match on this, never on the headline.
    pub reason: &'static str,
    /// What failed and why, as one or two short sentences.
    pub headline: String,
    /// Label/value rows under the headline.
    pub rows: Vec<(String, String)>,
    /// What to do next: (benefit, exact command).
    pub recovery: Option<(String, String)>,
}

impl CliError {
    pub fn new(class: Class, reason: &'static str, headline: impl Into<String>) -> Self {
        CliError { class, reason, headline: headline.into(), rows: Vec::new(), recovery: None }
    }

    pub fn usage(reason: &'static str, headline: impl Into<String>) -> Self {
        Self::new(Class::Usage, reason, headline)
    }

    pub fn row(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.rows.push((label.into(), value.into()));
        self
    }

    pub fn recover(mut self, benefit: impl Into<String>, command: impl Into<String>) -> Self {
        self.recovery = Some((benefit.into(), command.into()));
        self
    }

    pub fn exit_code(&self) -> i32 {
        match self.class {
            Class::Usage => 2,
            Class::NotFound if self.reason == "missing_command" => 2,
            _ => 1,
        }
    }

    /// Human: headline, rows, blank line, recovery. With --json: exactly one
    /// single-line JSON document. Both on stderr.
    pub fn report(&self, ui: &Ui) {
        if self.reason == "partial_failure_reported" {
            return;
        }
        if ui.json {
            let mut doc = json!({
                "status": if self.class == Class::Usage { "action_required" } else { "error" },
                "reason": self.reason,
                "message": self.headline,
            });
            if !self.rows.is_empty() {
                doc["data"] = self.rows.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<_, _>>().into();
            }
            if let Some((when, command)) = &self.recovery {
                doc["next"] = json!([{ "command": command, "when": when }]);
            }
            eprintln!("{doc}");
            return;
        }
        ui.error_headline(&self.headline);
        for (label, value) in &self.rows {
            ui.row(label, value);
        }
        if let Some((benefit, command)) = &self.recovery {
            ui.next(benefit, command);
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.headline)
    }
}

impl std::error::Error for CliError {}

pub type Result<T> = std::result::Result<T, CliError>;

/// The last, most specific cause in an anyhow chain, as a sentence.
pub fn cause(err: &anyhow::Error) -> String {
    let text = err.root_cause().to_string();
    let text = text.split(" (os error").next().unwrap_or(&text).trim().trim_end_matches('.').to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => format!("{}{}.", c.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}
