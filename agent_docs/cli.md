# The command line

The CLI follows Vercel's [CLI design guidelines](https://vercel.com/design/cli)
where they apply to a local tool with no accounts, network or prompts. Read
this before adding a command, an option, or anything that prints.

All of it lives in `src/cli/`. The library (`src/*.rs`) never prints.

- `mod.rs` — arguments, help text, dispatch, and the mapping from clap's
  parse errors to our format.
- `ui.rs` — the only place that decides color, glyphs and layout, and the
  only way to write to stderr.
- `error.rs` — `CliError`: one class, one stable `reason`, one exit code.
- `trace.rs`, `eval.rs`, `compare.rs` — one file per command.

`tests/cli.rs` holds every rule below as a test on the built binary: stdout,
stderr and exit code apart, piped and on a pseudo-terminal. A change to what
the CLI prints is a change to a test there.

## Rules that hold everywhere

1. **stdout is the answer; everything else is stderr.** `trace` without
   `--output` prints the SVG and nothing else. With `--output` the receipt
   goes to stderr, and a stdout that isn't a terminal gets the bare output
   path. `eval` prints its table on stdout. `compare` follows `trace`: its
   SVG figure is the answer.
   Write to stdout with `ui::answer`, never `print!`: a reader that has gone
   away (`| head -1`) ends the run quietly with exit 0 instead of a panic.
2. **`--json` is the only format switch.** It puts exactly one JSON document
   on stdout (pretty on a terminal, one line otherwise). On failure stdout
   stays empty and stderr gets one single-line error document with `status`,
   `reason`, `message`, and `data` / `next` when they apply. Keys are camelCase.
3. **Piping changes presentation only.** A stdout that isn't a terminal gets
   tab-separated tables with a header and no padding. It never switches to JSON.
4. **Exit codes: 0** done (help and version included), **1** the work failed,
   **2** the command line was wrong. A partial `eval` (some glyphs failed)
   prints its table and exits 1.
5. **Validate everything before any work** and report every bad option at once.
   Numbers must be finite. A `<NUMBER>` option takes a negative value
   (`--blur -1`), so the range check answers, not "unknown option -1".
6. **Human output uses a two-column gutter.** Column 0 is `✓` (the one
   result), `!` (warning), `✗` (error) or a space; labels are 16 wide; values
   start at column 18. Without a terminal, glyphs become words (`Error:`,
   `Warning:`) and rows become `Label: value`. Use `Ui::done`, `row`, `warn`,
   `next`; never pad by hand.
7. **Color** follows `--no-color`, then `NO_COLOR`, then `FORCE_COLOR`, then
   whether each stream is a terminal. Nothing may depend on it.
8. **Errors** say what failed and on what, then why: `Can't …` for a blocker
   known up front, `Couldn't …` for an attempt that failed, `Failed to …` for
   a write. When there is a way forward, end with one exact command. A panic
   is reported as a bug in glyph-tracer, without a backtrace.
9. **Wording.** Help summaries are imperative with no period. Labels are
   Title Case with no colon. Progress is a present participle and `…`.
   No exclamation marks, no "successfully", no "please".

## Help

`--help`, `-h`, `help` and a bare `glyph-tracer` print the same screen;
`help <command>` is `<command> --help`. `help` is not a clap subcommand that
runs: `command()` in `mod.rs` lists it with our summary and `rewrite_help`
turns it into `--help` before parsing. Build the command tree with
`command()`, never `Cli::command()`, or the stock help text comes back.

## Names

- Value hints: `<FILE>`, `<DIR>`, `<PATH>`, `<NUMBER>`, `<NAME>`.
  One exception: `compare --detail <X,Y,W,H>`, a box in scan pixels, which
  no single-word hint describes.
- Standard options keep their standard meaning: `-o, --output` (`-` is
  stdout), `-n, --limit`, `--json`, `--no-color`, `-h, --help`, `-v, --version`.
  No other short options.
- Options are listed alphabetically; that is `next_display_order = None`.
- A new `reason` goes in `error.rs`'s callers as a snake_case literal. Current
  ones: `unknown_option`, `unknown_command`, `invalid_arguments`, `not_found`,
  `invalid_image`, `invalid_corpus`, `no_ink`, `read_failed`, `write_failed`,
  `partial_failure`, `internal_error`, `missing_command` (potrace isn't
  installed; exit 2, recovery `brew install potrace`), `potrace_failed`.

## Where we differ from the guideline, on purpose

- `--output` replaces an existing file without `--force`. The file is named
  on the command line and the tool is re-run constantly in a pipeline.
- Defaults read `[default: 35]` (clap's form), so they are generated from
  `TraceOptions::default()` and can't go stale. `--tolerance` and
  `--line-tolerance` have no fixed default (they follow the letter's size);
  their help states the rule in the same form, built from the constants in
  `src/fit/mod.rs`.
- Global options are listed in full in every help screen.
- `trace` with the SVG on stdout prints no receipt on stderr.
