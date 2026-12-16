# Architecture

glyph-tracer turns a grayscale crop of one printed letter into a closed
Bézier outline. It replaces two steps of Phantom Foundry's pipeline: the
Otsu threshold in `cut` and the potrace run in `cast`.

## Stages

| module | in → out | what it decides |
| --- | --- | --- |
| `gray` | PNG/JPEG → ink field (0 paper, 1 ink) | nothing |
| `contour` | ink field → closed sub-pixel polylines | where the ink edge is |
| `fit` | polyline → lines and cubics | where the points go |
| `svg` | outline → SVG | nothing |
| `raster` | outline → per-pixel coverage | nothing (exact area) |
| `potrace` | mask → potrace's outline | nothing (the control) |
| `eval` | outlines + scan → scores | nothing |

`contour` and `fit` hold every judgment the tracer makes. The rest is
plumbing or measurement.

## Decisions

1. **Gray in, not black and white.** potrace traces a thresholded bitmap, so
   its edges start on whole pixels. `contour` runs marching squares on the
   gray ink field and interpolates each crossing, so the edge lands between
   pixels where the scan says it is.
2. **The level is the one edge decision.** A printed edge scanned at 400 ppi
   is a ramp from paper to ink a few pixels wide. The contour is taken at one
   iso-level of that ramp. Moving the level makes every stroke heavier or
   lighter, exactly as the threshold did for potrace. It is returned in
   `Trace.level` so a caller can record it.
3. **Type conventions belong to `fit`.** Corners, straight runs and extrema
   are found on the polyline before any curve is fitted, and curves are fitted
   between those points. One pass runs afterwards: a cubic left with an x/y
   extremum inside it is cut there exactly, so every extremum is a point with
   horizontal or vertical handles, and cuts the outline can do without are
   merged away.
4. **Heuristics propose, the polyline disposes.** Every line and curve `fit`
   emits is within tolerance of the polyline both ways (each vertex near the
   outline, each point of the outline near the polyline), and where a stroke
   is thin the tolerance is at most 15% of its thickness. A proposed line or
   corner that breaks this is refitted locally, never emitted. The only
   exception is a corner put back sharp: up to 0.6 px beyond the tolerance,
   and no more than a quarter of the room around it. Hairline serifs were
   collapsed before this was enforced. The rule is at the top of
   `src/fit/mod.rs`; `corpus_invariant` in `src/fit/tests.rs` checks it on
   the corpus.
5. **Tolerance comes from the glyph, with a ceiling the corpus set.**
   `trace_glyph` fits all contours of a glyph together; the default tolerance
   is 0.8% of the glyph's larger side, between 0.4 and 0.8 px. Sweeping the
   corpus by size showed no gain in fidelity from letting it grow with large
   letters: past 0.8 px glyph-tracer loses to potrace at every size. An
   explicit `--tolerance` wins.
6. **Measured, not snapped.** A stem two-tenths of a degree off vertical stays
   that way. The scan may be rotated; correcting it is another tool's job.
7. **potrace is the control.** Every corpus run traces each glyph with both
   and scores both the same way. The gap between them is the result.
8. **One glyph at a time, for now.** A trace uses nothing but its own crop.

## Left out on purpose

- **A face layer**: shared stem widths, serif shapes and overshoot across the
  glyphs of a strike. This is where a tracer starts deciding what the face is
  supposed to be. If it is built, it is a separate, logged pass, never part of
  `trace_glyph`.
- **Isolating the glyph.** Which ink in a crop belongs to the letter comes in
  as a mask (Phantom Foundry's `cut` makes it). Without a mask, everything in
  the crop is traced.
- **Font output.** The tracer writes SVG in scan pixels. Baselines, scale and
  UFO are Phantom Foundry's `sort`.
