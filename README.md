# glyph-tracer

A tracer for printed letters. It is a glyph version of
[potrace](https://potrace.sourceforge.net/): where potrace turns any
black-and-white bitmap into smooth outlines, glyph-tracer takes a grayscale
scan of one printed letter and returns an outline a type designer can pick up.

It is written for [Phantom Foundry](https://github.com/romellogoodman/phantom-foundry),
which traces type from scanned specimen books, and it is tested against that
project's scans with potrace as the control.

Status: early, and it works. On the test corpus it is closer to the scan
than potrace and uses fewer points. See [First results](#first-results).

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

| | Edge error | Points per letter | Extremes with a point | Closer to the scan |
| --- | --- | --- | --- | --- |
| glyph-tracer | 0.0795 | 25.6 | 96% | 87% of letters |
| potrace | 0.0831 | 35.1 | 20% | 13% of letters |

So far: closer to the page than potrace with about a quarter fewer points,
for every face in the corpus. More than half of the edge error is paper
texture and ink mottle that no outline can change, so the gap looks smaller
than it is. The curve fitting was tuned on 21 of the faces; on the 8 held
out it did the same or better, except that 94% of extremes got a point.

Still wrong:

- Large letters with rough edges get more points than a designer would draw.
  Plymouth's 120 pt D takes about 56; by hand it would be about 20.
- A corner the scan rounded is often drawn as line, curve, line.
- Flat tops and round hairline ends sometimes keep two or three close points.

## License

MIT. glyph-tracer shares no code with potrace.
