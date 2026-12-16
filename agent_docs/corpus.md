# The test corpus

`corpus/` (not committed) holds glyph crops cut from Phantom Foundry's source
scans. `scripts/corpus.py` builds it; `glyph-tracer eval corpus/` reads it.

```
corpus/
  index.csv
  <face>/<glyph_file>/gray.png      the scan: 8-bit grayscale crop, lossless from the page JP2
  <face>/<glyph_file>/mask.png      same size; black (0) where Phantom Foundry's `cut` says this
                                    glyph's ink is, white (255) elsewhere
  <face>/<glyph_file>/potrace.svg   potrace on mask.png with Phantom Foundry's settings
                                    (--turdsize 2 --alphamax 1.0 --opttolerance 0.2)
```

`gray.png` is the glyph's tight ink box padded by 8 px on every side. It is
the page as scanned: a neighbouring letter or a speck inside the box is still
there. `mask.png` says which ink belongs to the glyph.

`index.csv` has one row per glyph, with a header:

| column | meaning |
| --- | --- |
| `face` | Phantom Foundry face name, e.g. `plymouth` |
| `glyph` | glyph name from the manifest, e.g. `E.48pt_2` |
| `dir` | path of the glyph's folder, relative to the corpus root |
| `unicode` | hex code point, may be empty |
| `category` | `cap`, `lower`, `figure`, … as in the manifest |
| `line` | the manifest's line (size) name, e.g. `48pt` |
| `leaf` | leaf number in the Internet Archive item |
| `cap_px` | cap height of that line in scan pixels |
| `threshold` | the 8-bit Otsu threshold `cut` used |
| `x`, `y` | page pixel coordinates of gray.png's top-left corner |
| `archive_id` | the Internet Archive item |
