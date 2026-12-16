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

Changes are against the previous kept state, with the 95% interval.

| # | hypothesis | commit | train | test | kept |
| --- | --- | --- | --- | --- | --- |
| 1 | Runs of nearly straight segments (lines included) can be replaced by one line or one cubic, when the replacement is no more than 1.2x as far (rms) from the edge as what it replaces | `cf9d5ba` | points -0.48 [-0.54, -0.43]; short segments -0.085; H/V +0.002; edge error better in the fifth decimal | points -0.41 [-0.51, -0.32]; short segments -0.070 [-0.098, -0.045]; H/V +0.003; edge error better over 300 px; extrema 150-300 px -0.002 (worse, group 2) | kept |
| 2 | Right-angle corners stay round because the invariant's extra room faded from the knot, not because the allowance is too small | `8f95820` | points -0.41 [-0.47, -0.36]; edge error -0.0001; edge tight -0.0001 | points -0.46 [-0.56, -0.35]; edge error -0.0001 [-0.0002, -0.0000]; edge tight -0.0002; H/V +0.004 | kept |
| 3 | Sharpen a corner as far as the scan's blur predicts (a blurred 90 degree wedge retreats 0.771 sigma; measured sigma is 0.9 to 1.5 px) | `3e801f0`, reverted `4dc59b5` | at 1.2x the prediction: nothing moves. At 2x: points -0.10, H/V worse | not run | reverted |
| 4 | An extremum within 3 px of a corner becomes the corner's H/V handle | `74022bb`, reverted `e4c4b01` | short segments -0.05, points -0.05, extrema worse; without a no-worse-fit rule edge error is worse everywhere | not run | reverted |
| 5 | A short bend between two lines is a corner | `9738ff6`, reverted `d25317c` | points -0.04; edge error worse overall and under 150 px | not run | reverted |

Rounds 3 to 5 failed on train, so test was not spent on them.

What they taught: blur explains about 0.93 px of the 1.25 px median rounding
at a right-angle corner, and the existing allowance already covers that. The
rest is ink, and acute crotches fill with ink by 2 to 4 px. Every attempt to
square those off made edge error worse: on these pages the corners are round.
Plymouth-class stems ripple by more than the tolerance; fewer points there
means leaving the tolerance. Most short segments are an extremum 1 to 2 px
from a corner or line end.

## State after rounds 1 and 2 (commit `d445b3c`)

| set | edge error | edge tight | closer | points | short segs | extrema | H/V |
| --- | --- | --- | --- | --- | --- | --- | --- |
| train | 0.0808 | 0.1483 | 86.1% | 25.58 | 0.71 | 0.962 | 0.618 |
| test | 0.0749 | 0.1356 | 93.0% | 22.18 | 0.67 | 0.938 | 0.568 |

Speed: the release profile changed to fat LTO and one codegen unit in
`cb8c7ca` (about 9% faster by itself), so timings before and after it are not
comparable. After it and these rounds: 1.57 to 1.62 ms per glyph.

## Eval change: scan_error (2026-12-16)

Reflection found a grader error. `gray_mae` compares 1 px coverage with a
scan whose edges ramp over 2 to 3 px, so it rewards moving straight edges
toward pixel centres (details in `agent_docs/eval.md`). A refine stage that
minimised it snapped stems to the grid and scored 0.0760, below the unfitted
contour's 0.0762, which had been taken for the ceiling. `scan_error` blurs
the rendering to the scan's measured width first. It is now the first
group-1 stat; `closer` is computed on it. The change was applied by rule to
both sets and both were re-baselined: `hillclimb/base2.csv` is the tree
after rounds 1 and 2, without refine.

| set | scan error | potrace | closer (scan) | edge error | points |
| --- | --- | --- | --- | --- | --- |
| train | 0.0384 | 0.0440 | 88.8% | 0.0808 | 25.58 |
| test | 0.0389 | 0.0447 | 93.9% | 0.0749 | 22.18 |

## Rounds after the eval change

| # | hypothesis | commit | train | test | kept |
| --- | --- | --- | --- | --- | --- |
| 6 | Refine: with the structure fixed, moving points and handle lengths to match the scan (ramp-corrected, so no grid snapping) recovers what the polyline fit gave away | `fbea4ab` | scan error -0.0027 [-0.0028, -0.0027]; closer +9.9 pts to 98.6%; points identical; H/V +0.005; abs bias +0.0009 (worse, group 2) | scan error -0.0020 [-0.0022, -0.0018], better in every bucket; closer +5.0 pts to 98.9%; extrema +0.007; abs bias +0.0021 (worse, group 2) | kept |

Round 6 notes. The bias moves because refine lands on the unblurred level,
which the contour's 0.6 px blur had eroded by about 0.008 px. Refine could
not hold ink running off the crop: fixed by bounding every point to the crop
(stretched to hold where fit left it). No face is behind potrace on scan
error. Speed with refine: about 2.0 ms per glyph on a loaded machine;
refine itself is about 0.4 ms.

| 7 | With refine recovering closeness, the tolerance ceiling can go from 0.8 px to 1.0 or 1.25 and save points for free | none (a setting, `--tolerance`) | at 1.0: points -1.66 but scan error +0.0012 [+0.0011, +0.0013] and closer -4.7 pts, worse in every bucket; at 1.25: points -2.47, scan error +0.0024, closer -13.7 pts; over 300 px closer falls to 82% and 65% | not run | rejected |

Round 7 notes. On edge error (the biased measure) tolerance 1.0 with refine
had looked free. On scan error it is not: every loosening costs closeness in
every size bucket. The 0.8 px ceiling stays. Points have to come from better
structure, not a looser fit.

Leak closed: `scripts/figures.sh` drew one glyph of a test face
(wood-627-class-o), and its one-line score was printed when the figures were
redrawn. Nothing was tuned on it. The figure is now from a train face
(wood-266-class-l), and figures are drawn from train faces only.

## Second wave on the fit (refine on, judged on scan error)

| # | hypothesis | commit | train | test | kept |
| --- | --- | --- | --- | --- | --- |
| 8 | The doubled point beside a corner comes from the rounded bit of polyline: read the curve from beyond the rounding zone and put the corner where it meets the other side | `a189f8f` | points -0.90 [-1.01, -0.79]; short segments -0.16; scan error -0.0002, better in every bucket; H/V +0.004; abs bias +0.0001 (worse, group 2) | points -0.74 [-0.88, -0.60], better in every bucket; short segments -0.22 [-0.28, -0.16]; scan error -0.0002 [-0.0003, -0.0002], better in every bucket; abs bias +0.0001 (worse, group 2) | kept |
| 9 | A line that fails mid-run should be cut around the failing stretch | `5745bed`, reverted `1823d0a` | 6 glyphs change, noise; the one-sided form is worse on points and short segments | not run | reverted |
| 10 | Line end or corner to extremum slivers (four options) | `b91d276`, reverted `dbd1d85` | skipping the knot costs extrema -0.015; refitting corners buys points -0.04 and fails scan error under 150 px by 5e-6; a sub-degree kink buys nothing | not run | reverted |
| 11 | The thin-stroke cap, applied per vertex, forces cuts at hairline ends | `fc13b28`, reverted `d126ca4` | every relaxation trades points for scan error (floor 0.45: points -0.22, scan error +0.00003) | not run | reverted |
| 12 | A hairline end that turns 150 degrees within the window is round, not a corner | `96e0c61`, reverted `cb4c588` | short segments worse | not run | reverted |

Round 8 lets a corner with a curve side sit up to tolerance + 0.6 px off the
polyline, as line/line corners already could. On worn faces (plymouth E.36pt
top-left serif, woodward-outline m crotch) it reaches about a pixel past
rounded ink. Scan error is better on both sets; the lever, if the look is
wrong, is a smaller allowance for curve corners.

State after round 8, all with refine:

| set | scan error | potrace | closer (scan) | points | short segs | extrema | H/V |
| --- | --- | --- | --- | --- | --- | --- | --- |
| train | 0.0355 | 0.0440 | 99.0% | 24.68 | 0.54 | 0.963 | 0.627 |
| test | 0.0366 | 0.0447 | 99.4% | 21.44 | 0.47 | 0.957 | 0.573 |

The fit has stalled: four rounds in a row bought nothing. What is left
(623 short segments on train): ends of 2 to 3 px strokes where nothing pins
the edge well enough to extrapolate, true line-end slivers that only go away
by giving up an extremum, and hairline faces where the thin-stroke cap holds
the points.

## Speed pass (output byte-identical)

Merged in `2cf1d91`. Ten mechanical changes (a dense grid for neighbour
lookups, a blur that vectorises, a cache of curve fits the merge pass asks for
again, one counting pass for gray levels, and others; one commit each on the
branch). Every outline is bit-for-bit what it was: the eval CSV matches the
pre-merge one in all 2,924 rows outside `trace_ms`.

Old and new binaries interleaved, single-threaded, best of 3, on a machine
under heavy load (so read the ratio, not the absolute numbers):

| | mean per glyph | 99th percentile |
| --- | --- | --- |
| before | 2.99 ms | 12.5 ms |
| after | 1.70 ms | 6.9 ms |

That is 43% less time. The speed agent measured 1.82 to 0.91 ms on a quieter
machine before the last fit round went in. Also fixed: a huge `--tolerance`
no longer hangs (`Neighbours::across` clamps its window to the grid).
`cargo run --release --features stage-timing --example bench -- corpus/`
prints time per stage. Refine is now the largest stage, about a third.
