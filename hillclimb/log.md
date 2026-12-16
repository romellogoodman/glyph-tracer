# Hillclimb ledger

Target: glyph-tracer's tracing stages (`src/contour.rs`, `src/fit/`, and any
stage added after them). Eval: `glyph-tracer eval` over the Phantom Foundry
corpus (`agent_docs/corpus.md`), scored by `scripts/hillclimb.py`.

**Split.** `hillclimb/split.txt` names 8 test faces (358 glyphs); the other
21 (1,104 glyphs) are train. Split by face, not by glyph, because glyphs of
one face share a printer, a scan and a style. While tuning, only train
numbers and train sheets are read. Test is run for the keep/revert decision
and only its aggregate table is read.

**Noise.** The eval is deterministic: the same code gives the same CSV. What
varies is which glyphs happen to be in a set, so every change is judged by a
paired bootstrap over glyphs (95% interval). An interval that spans 0 is
noise. Speed is the median of three single-threaded runs.

**Objective.** Every stat, with an order for when they conflict:

1. Edge error (and `edge_tight`, the same residual over a 1 px band) must not
   get worse on test, overall or in any size bucket. No face may fall behind
   potrace. The both-ways tolerance invariant must hold (the ignored
   `corpus_invariant` test).
2. Then: fewer points, fewer short segments, more extremes marked, more H/V
   handles, more glyphs closer than potrace, faster.

**Keep rule.** Keep a round when at least one stat is better on both train and
test (interval excludes 0) and nothing in group 1 is worse on test. Up on
train and flat on test is overfitting: revert. Nothing from a test glyph ever
goes into the code, and nothing may be snapped, smoothed or regularised
toward an ideal letter to win a number.

**Known limits of the eval.**
- More than half of edge error is paper texture, ink mottle and blur tails
  that no outline changes. Read changes, not levels.
- `closer` computed on `edge_tight` is identical to `closer` on edge error for
  every glyph: two outlines only differ in the pixels the edge crosses.
- `iou_mask` favours potrace, which traces the mask. Sanity check only.
- There is no ground truth for where a designer would put points. `points`,
  `short_segments`, `extrema` and `hv_handles` are proxies; the sheet is the check.
- The corpus is 400 ppi letterpress specimens. Nothing here says how the
  tracer does on other material.

## Baseline (commit 4277020 + the two new eval columns)

| set | edge error | edge tight | closer | points | short segs | extrema | H/V | potrace edge error / points |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| train | 0.0809 | 0.1485 | 85.9% | 26.47 | 0.82 | 0.960 | 0.616 | 0.0844 / 35.59 |
| test | 0.0751 | 0.1359 | 91.3% | 23.05 | 0.76 | 0.938 | 0.561 | 0.0791 / 33.54 |

Speed: 1.66 ms per glyph single-threaded, 99th percentile 8.5 ms.
Full per-glyph rows: `hillclimb/base.csv`.

## Rounds

| # | hypothesis | commit | train | test | kept |
| --- | --- | --- | --- | --- | --- |
