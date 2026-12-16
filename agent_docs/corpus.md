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

A glyph's folder name is Phantom Foundry's `fname(glyph)` (the UFO file-name
convention: an underscore after every capital, so `E` is `E_` and `E.48pt_2`
is `E_.48pt_2`), which keeps `e` and `E` apart on a case-insensitive disk.
Always take the folder from `dir`, never from `glyph`. Rows are sorted by
`face`, then `dir`. `cap_px` can be fractional (`532.5`).

## Building it

```
uv run scripts/corpus.py --foundry <phantom-foundry checkout> --out corpus \
    --faces-file scripts/corpus-faces.txt
```

Needs `uv`, `potrace` (`brew install potrace`) and a clone of
https://github.com/romellogoodman/phantom-foundry. Python dependencies are in
the script's inline metadata. Other flags: `--faces a,b,c`, `--pad 8`,
`--pause 1.5` (seconds between archive.org requests).

- **What it does.** For each face it reads the foundry's `face.yaml` and
  `glyphs/manifest.csv`, downloads each leaf the manifest names as a single
  JP2 from the Internet Archive into `corpus/.cache/<archive_id>/`, and calls
  the foundry's own `cut.cut_glyph` on every row (imported from the checkout,
  writing only to a temp folder), so mask, threshold and box are what the
  foundry cuts. Then potrace runs on `mask.png`.
- **The set.** `scripts/corpus-faces.txt`: 29 faces, 1462 glyphs, 35 leaves
  from 17 specimen books (1889-1930, scans at 300-600 ppi). Cap heights run
  from 117 px to 984 px. Each line of the file says why the face is in.
- **Cost.** 14 MB downloaded, one request at a time; about 6 minutes for a
  first build, most of it the foundry's pure-Python flood fill. On disk: 51 MB
  (38 MB of glyphs, 13 MB of cached leaves).
- **Re-running** skips every glyph whose three files and index row exist (a
  finished face is not downloaded or decoded; the whole set takes under a
  second) and rewrites `index.csv`. Faces built earlier stay in the index
  while their folders exist; to drop a face, delete its folder and re-run.
  A face whose leaf fails to download is skipped and named in the last line,
  and the script exits 1.

## What the masks are not

`mask.png` is Phantom Foundry's cut, not hand-made ground truth:

- A hairline that the Otsu threshold breaks off from the letter and that sits
  beside it is dropped from the mask (seen in `french-script-atf1897`, e.g.
  `B_`: the entry stroke is in `gray.png`, not in `mask.png`). Ink of the
  glyph can be missing from the mask.
- `cap_px` is the foundry's figure for the manifest `line`, and a few lines
  mix two sizes: in `clarendon-condensed-atf1900` and the 24pt line of
  `antique-cleveland1895` capitals are 0.63-1.17 of `cap_px`. Elsewhere 684 of
  714 capitals are within 5 % of it.
- Labels were read by models and are not all checked: trust the outline, not
  the letter name. The whole set was looked over once as contact sheets; the
  ATF 1923 book was left out because its manifest boxes span stacked lines
  (see the note at the end of `scripts/corpus-faces.txt`).
