# glyph-tracer

A tracer for printed letters. It is a glyph version of
[potrace](https://potrace.sourceforge.net/): where potrace turns any
black-and-white bitmap into smooth outlines, glyph-tracer takes a grayscale
scan of one printed letter and returns an outline a type designer can pick up.

It is written for [Phantom Foundry](https://github.com/romellogoodman/phantom-foundry),
which traces type from scanned specimen books, and it is tested against that
project's scans with potrace as the control.

Status: early. It traces, and it is already closer to the scan than potrace,
but it still uses too many points on large letters and mishandles hairline
serifs. See [First results](#first-results).

## What it does differently

- **Reads the gray.** potrace needs a black-and-white image, so every edge is
  snapped to whole pixels by a threshold first. glyph-tracer finds the ink
  edge between pixels from the scan's gray values.
- **Draws like type.** On-curve points at extrema with horizontal and vertical
  handles, straight lines where the edge is straight, hard corners kept hard.
- **Traces what was printed.** No model, no idea of what the letter should
  look like. Worn sorts and ink spread are traced as they are.

## Use

```
cargo build --release
glyph-tracer trace letter.png --output letter.svg
glyph-tracer trace letter.png --mask letter-mask.png --json
glyph-tracer eval corpus --csv scores.csv --sheet sheet.html
```

`trace` takes a grayscale PNG or JPEG of one letter and writes an SVG in the
scan's pixel coordinates. `--mask` says which ink belongs to the letter when a
neighbour pokes into the crop. `eval` traces a whole corpus with glyph-tracer
and potrace, scores both against the scans, and writes a side-by-side sheet.
Run `glyph-tracer <command> --help` for the options.

## First results

The test corpus is 1,462 letters from 29 Phantom Foundry faces, cut from 17
specimen books printed between 1889 and 1930: sans, old-style, modern, slab,
blackletter, script and wood type, from 30 pt to wood-type sizes.
`scripts/corpus.py` rebuilds it from the Internet Archive.

Edge error is the mean difference between the outline's coverage and the
scan's gray values in a band around the letter's edge. Lower is closer.

| | Edge error | Points per letter | Closer to the scan |
| --- | --- | --- | --- |
| glyph-tracer's edge before fitting | 0.0762 | | 99% of letters |
| glyph-tracer | 0.0793 | 40.7 | 87% of letters |
| potrace | 0.0831 | 35.1 | |

That is the first full run, at commit `d3774f6`, before any tuning on real
scans. More than half of the edge error is paper texture and ink mottle that
no outline can change, so the gaps look smaller than they are.

Known problems at that commit: letters over 300 px tall get 65 points where
potrace uses 45; hairline serifs 3 to 4 px thick can collapse; only 59% of
curve extremes get a point.

## License

MIT. glyph-tracer shares no code with potrace.
