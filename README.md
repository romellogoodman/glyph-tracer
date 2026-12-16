# glyph-tracer

A tracer for printed letters. It is a glyph version of
[potrace](https://potrace.sourceforge.net/): where potrace turns any
black-and-white bitmap into smooth outlines, glyph-tracer takes a grayscale
scan of one printed letter and returns an outline a type designer can pick up.

It is written for [Phantom Foundry](https://github.com/romellogoodman/phantom-foundry),
which traces type from scanned specimen books, and it is tested against that
project's scans with potrace as the control.

Status: in use. Phantom Foundry's fonts are built from its traces, with
potrace kept beside it as the control. On the test corpus it is closer to the
scan than potrace with a third fewer points. See [Results](#results).

## What it looks like

Each figure is one letter from the test corpus: the scan, potrace's outline
and glyph-tracer's, drawn as a font editor shows them. Squares are corner
points, discs are smooth points, rings are handles. Scan error is how far the
outline is from the scan's gray values; lower is closer.

![Three panels of a bold sans-serif capital R. The scan; potrace's outline in orange with 36 points spread along the stems and curves; glyph-tracer's outline in blue with 17 points, the stems and leg drawn as straight lines between corner points and the bowl as curves with horizontal and vertical handles.](docs/figures/franklin-gothic-R.svg)

Franklin Gothic, 72 pt, from American Type Founders' 1906 specimen book
([americanlinetype00daysrich](https://archive.org/details/americanlinetype00daysrich)).

![Four panels of a small serif capital R whose scan is 108 by 132 pixels. The scan with a box around the foot of the stem; potrace's outline in orange, 33 points; glyph-tracer's in blue, 22 points; and the boxed foot enlarged until the scan's pixels are squares, with both outlines over it. They part by about a pixel at the tip of the serif and along the bracket.](docs/figures/modern-antique-R-18pt.svg)

Modern Antique, 18 pt, from American Type Founders' 1897 specimen book
([specimensoftypeb00amer](https://archive.org/details/specimensoftypeb00amer)).
The fourth panel is 30 scan pixels across.

![Four panels of a blackletter capital C. The scan with a box at the upper right corner of the letter; potrace's outline in orange, 69 points; glyph-tracer's in blue, 30 points; and the corner enlarged, where glyph-tracer's hard corner reaches about a pixel past the rounded tip of the ink and potrace's stops short of it.](docs/figures/tudor-black-C.svg)

Tudor Black, 48 pt, from the same 1897 book. Level on closeness (scan
error 0.0404 against potrace's 0.0406) with fewer than half the points.

`scripts/figures.sh` redraws these and six more in `docs/figures/`, and `scripts/png.sh docs/figures/*.svg` renders any of them to PNG.

## What it does differently

- **Reads the gray.** potrace needs a black-and-white image, so every edge is
  snapped to whole pixels by a threshold first. glyph-tracer finds the ink
  edge between pixels from the scan's gray values.
- **Draws like type.** On-curve points at extrema with horizontal and vertical
  handles, straight lines where the edge is straight, hard corners kept hard.
- **Checks itself against the page.** After the outline is drawn, its points
  and handle lengths are adjusted until its rendering matches the scan's gray
  values. No point is added or removed.
- **Traces what was printed.** No model, no idea of what the letter should
  look like. Worn sorts and ink spread are traced as they are.

## Use

```
cargo install --git https://github.com/romellogoodman/glyph-tracer
glyph-tracer trace letter.png --output letter.svg
glyph-tracer trace letter.png --mask letter-mask.png --json
glyph-tracer eval corpus --csv scores.csv --sheet sheet.html
glyph-tracer compare letter.png --detail 40,12,28,28 --output figure.svg
```

`trace` takes a grayscale PNG or JPEG of one letter and writes an SVG in the
scan's pixel coordinates. `--mask` says which ink belongs to the letter when a
neighbour pokes into the crop. `eval` traces a whole corpus with glyph-tracer
and potrace, scores both against the scans, and writes a side-by-side sheet.
`compare` draws one letter three ways in a single SVG: the scan, potrace's outline and glyph-tracer's.
Run `glyph-tracer <command> --help` for the options.

## Results

The test corpus is 1,462 letters from 29 Phantom Foundry faces, cut from 17
specimen books printed between 1889 and 1930: sans, old-style, modern, slab,
blackletter, script and wood type, from 30 pt to wood-type sizes.
`scripts/corpus.py` rebuilds it from the Internet Archive.

Scan error is how far the outline is from the page: the outline is rendered,
blurred as much as the scanner blurred the page, and compared with the scan's
gray values in a band around the letter's edge. Lower is closer.

| | Scan error | Points per letter | Extremes with a point | Closer to the scan |
| --- | --- | --- | --- | --- |
| glyph-tracer | 0.0357 | 23.9 | 96% | 99% of letters |
| potrace | 0.0442 | 35.1 | 20% | 1% of letters |

That is 19% closer to the page than potrace with 32% fewer points, and ahead
for every face in the corpus. The tracer is tuned on 21 of the faces and
checked on the 8 held out, where it does as well: scan error 0.0366 against
potrace's 0.0447, closer on 99% of letters, 21.4 points against 33.5.
`hillclimb/log.md` records every change that was tried, kept or thrown out.

In Phantom Foundry itself, all 87,279 letters of 1,179 built faces were
retraced on 16 December 2026. glyph-tracer's traces carry 21% fewer on-curve
points than potrace's across the library (2.58 million against 3.28 million)
and fewer on 90% of letters. Four cuts it found no letter in, slivers of
page-edge shadow, fall back to potrace there. That run measures points only:
closeness is scored on the test corpus above.

Tracing one letter takes about a millisecond on one core (the 1,462 letters
average 0.9 to 1.7 ms each depending on what else the machine is doing), so a
whole face is traced in well under a second.

Still wrong:

- Large letters with rough edges get more points than a designer would draw.
  Plymouth's B takes 65; by hand it would be about 25.
- Hairline faces (scripts, light faces) keep extra points at stroke ends and
  where a hairline meets a stem.
- A hard corner is placed where its two sides would meet, which on a worn
  sort can reach about a pixel past the rounded ink.
- The scores compare against potrace at one setting, on scans of one kind
  (400 ppi specimen books). Other material is untested.

## License

MIT. glyph-tracer shares no code with potrace.
