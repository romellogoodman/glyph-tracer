# glyph-tracer

A Rust CLI that traces one printed letter from a grayscale scan crop into a
Bézier outline a type designer can pick up. It is a glyph version of
[potrace](https://potrace.sourceforge.net/), written for
[Phantom Foundry](https://github.com/romellogoodman/phantom-foundry) and tested
against that project's scans with potrace as the control.

## Why

potrace only sees black and white, knows nothing about type, and places points
wherever its polygon fell. glyph-tracer reads the ink edge from the gray values
and draws the way type is drawn: points at extrema, horizontal and vertical
handles, straight stems as lines, hard corners kept hard.

One rule outranks every metric: **trace what was printed.** No model draws a
letterform, and no stage decides what a letter is supposed to look like. Worn
sorts, ink spread and broken hairlines are traced as they are. A change that
improves a score by smoothing the page into an ideal letter is a regression.

## What

One crate, a library plus the `glyph-tracer` binary. Each stage is a module
whose contract is in its doc comments; `src/lib.rs` lists them and fixes the
coordinate system (image space, y down, pixel centers at +0.5).

```
gray → contour → fit → refine → svg   trace: scan crop to outline
              raster, potrace → eval  scoring: both tracers against the scan
```

- `src/lib.rs` — `trace_glyph`, the whole pipeline in one call.
- `src/cli/` — the CLI: `trace` (one crop), `compare` (a scan / potrace / glyph-tracer figure) and `eval` (a corpus). The library never prints.
- `scripts/corpus.py` — builds the test corpus from a Phantom Foundry checkout.
- `corpus/` — the test set. Not committed; rebuilt by the script.

## How

- Build and test: `cargo build --release`, `cargo test`.
- Judge a tracing change on the corpus, never on unit tests alone:
  `cargo run --release -- eval corpus/ --csv out/scores.csv --sheet out/sheet.html`.
  Read the summary against the potrace rows, then open the sheet and look at
  the worst glyphs. Numbers can improve while letters get worse.
- Where the time goes, stage by stage and pass by pass over the corpus:
  `cargo run --release --features stage-timing --example bench -- corpus/`
  (`--paths FILE` writes every outline to the last bit, to show that a change
  made for speed changed nothing else).
- A change is kept only if it is better on the held-out faces too. `hillclimb/log.md` has the
  method, the split and every round; `scripts/hillclimb.py` scores a run. Never look at a test face.
- Phantom Foundry builds every font from this tracer's output, so a change to any outline is a
  change to those fonts: say so, and bump the version in `Cargo.toml`.
- `eval` needs `potrace` on PATH (`brew install potrace`).
- No code from potrace or any other GPL source goes into this repo. It is MIT.
- Not published to crates.io or npm.

## Read when relevant

- `agent_docs/architecture.md` — the stages, the design decisions behind them,
  and what is deliberately left out. Read before changing `contour` or `fit`.
- `agent_docs/cli.md` — output, errors, exit codes and naming. Read before adding
  a command or option, or changing anything the CLI prints.
- `agent_docs/corpus.md` — the corpus layout and how to build it.
- `agent_docs/eval.md` — what each metric measures and what it can't tell you.
