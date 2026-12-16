# Evaluation

`glyph-tracer eval <corpus>` traces every glyph in a corpus
([corpus.md](corpus.md)) with glyph-tracer and takes potrace as the control,
then scores both outlines against the scan. Code: `src/eval.rs` (scoring,
runner, CSV, sheet), `src/raster.rs` (coverage), `src/potrace.rs` (control).

```
glyph-tracer eval corpus/ [--face NAME] [--limit N] [--csv scores.csv] [--sheet sheet.html]
```

- glyph-tracer side: `trace_glyph(&gray, Some(&mask), &opts)`. A panic or an
  empty outline is a failure for that glyph: it is counted, the run goes on.
- potrace side: the corpus's `potrace.svg`, parsed. If the file is missing,
  the `potrace` binary is run on `mask.png` with Phantom Foundry's arguments.
- A glyph whose `gray.png` or `mask.png` cannot be read fails for both engines.

## Metrics (`eval::Metrics`, from `eval::score(path, gray, mask)`)

The outline is rendered to exact per-pixel area coverage (`raster::coverage`,
nonzero rule, orientation-independent). All comparisons are per pixel.

| field | definition |
| --- | --- |
| `iou_mask` | Intersection over union of (coverage >= 0.5) and (mask ink > 0.5), whole crop. |
| `gray_mae` | Mean of \|coverage - scan\| over the edge band. Lower is better. |
| `gray_rmse` | Root mean square of the same difference, same band. Weights large misses more. |
| `edge_bias` | Mean of (coverage - scan) over the band. Positive: the outline is heavier (bolder) than the scan. |
| `contours` | Closed subpaths. |
| `nodes` | On-curve points. A closing point that repeats the start is not counted twice. |
| `lines`, `curves` | Segments by kind (`lines + curves = nodes`). A closing line is counted when the subpath's ends differ. |
| `extrema_on_curve` | Share of the outline's x/y extrema that have an on-curve point, 0..1. See below. |
| `hv_handles` | Of all cubic handles longer than 0.5 px, the share within 1 degree of horizontal or vertical. |

**scan** is the scan normalized to expected coverage:
`clamp((v - paper) / (ink - paper), 0, 1)` with `(paper, ink)` from
`Gray::levels()` on the crop.

**The edge band** is every pixel within 3 px (centre to centre) of a boundary
pixel of the mask, a boundary pixel being one whose ink state differs from a
4-neighbour's. That is about 3.5 px to each side of the mask's edge. Interiors
and far paper are trivially right and would only dilute the number, and
staying near the mask keeps a neighbouring letter in the crop out of it. If
the mask has no edge at all, the whole crop is used.

**`extrema_on_curve`** is `placed / (placed + missing)`:

- *missing*: x or y extrema inside a cubic segment (kurbo's `extrema()`),
  ignoring those within t = 0.02 of an end and any on a curve that bulges less
  than 0.5 px off its chord.
- *placed*: on-curve points that are extrema. The node must be smooth
  (incoming and outgoing tangents within 10 degrees), its tangent within 3
  degrees of horizontal or vertical, and the outline must leave it to the same
  side both ways (or stay flat one way, as where a straight stem meets a
  bowl). A horizontal inflection is not an extremum.

A circle of four cubics split at the compass points scores 1.0; the same
circle rotated 45 degrees scores 0.0.

`extrema_on_curve` and `hv_handles` are NaN when there is nothing to measure
(an outline of straight lines only). The summary skips NaN; the CSV leaves the
cell empty.

## Reading the numbers

- `gray_mae` and `gray_rmse` compare tracers on the same crop. They are not
  absolute. A scan's optical blur is wider than the 1 px box filter that
  coverage models, and paper texture and uneven ink add to it, so there is a
  floor no outline can get under. On the Phantom Foundry corpus potrace
  scores about 0.08, and more than half of that comes from band pixels the
  outline covers fully or not at all, where no tracer can do anything.
- `iou_mask` favours potrace by construction: potrace traces the mask.
  A tracer that follows the gray edge more faithfully than the threshold does
  will score a little under 1 here. It is a sanity check (is this the same
  shape?), not the target.
- `edge_bias` near 0 with a lower `gray_mae` is the goal: the right weight,
  in the right place.
- `gray_mae` pulls axis-aligned edges toward pixel centres. Coverage ramps
  over one pixel and the scan over two or three, so for a vertical edge the
  score is best with the edge about 0.4 of its true distance from the centre
  of the pixel it crosses, and worst with it on a pixel boundary even when
  that is where the scan's edge is. Slanted and curved edges average this
  out. Measured on the train faces: refining against the raw scan gains
  three times as much `gray_mae` as refining against the ramp-corrected
  target, and leaves 80% of long horizontal and vertical lines in the middle
  four tenths of a pixel (`refine_probe` in `src/refine/tests.rs`). A stage
  can win this number by snapping stems to the pixel grid; check the probe.
- `edge_bias` has the same root: its zero is where coverage and scan have
  equal sums over the band, which is the contour's iso-level only if the
  ramp is symmetric. `refine` moves the outline about 0.01 px outward, onto
  the unblurred iso-level, and `edge_bias` reads that as heavier.

## Output

The summary on stdout has one block for all glyphs and one per size bucket
(`cap_px` < 150, 150-300, > 300). Each cell is `mean/median` over the glyphs
that engine traced; `n` is that count. Under each block is the share of
glyphs, among those both engines traced, where glyph-tracer's `gray_mae` is
lower.

`--csv` writes one row per glyph and engine: the index columns, `engine`,
`status` (`ok` or `failed`), the metrics, and `trace_ms`. `trace_ms` is empty
for potrace when its outline came from `potrace.svg`.

`--sheet` writes one self-contained HTML file: per glyph the scan, each
engine's outline over the scan (squares are on-curve points, lines are
handles) and the numbers. Glyphs glyph-tracer failed on come first, then the
rest by its `gray_mae`, worst first; at most 200 glyphs.

## Tests

`cargo test` needs the `potrace` binary on PATH for the tests that run it;
they skip themselves, with a note on stderr, when it is missing.
`eval::run_with` takes the tracer as an argument, which is how the tests run a
corpus with a tracer that panics.
