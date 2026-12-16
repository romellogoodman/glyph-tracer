# glyph-tracer

A tracer for printed letters. It is a glyph version of
[potrace](https://potrace.sourceforge.net/): where potrace turns any
black-and-white bitmap into smooth outlines, glyph-tracer takes a grayscale
scan of one printed letter and returns an outline a type designer can pick up.

It is written for [Phantom Foundry](https://github.com/romellogoodman/phantom-foundry),
which traces type from scanned specimen books, and it is tested against that
project's scans with potrace as the control.

Status: early. The stages are being built.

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
glyph-tracer trace letter.png -o letter.svg
glyph-tracer eval corpus/ --csv scores.csv --sheet sheet.html
```

`eval` needs `potrace` on your PATH (`brew install potrace`).

## License

MIT. glyph-tracer shares no code with potrace.
