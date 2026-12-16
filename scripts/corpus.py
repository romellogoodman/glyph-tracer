# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "requests>=2.32",
#   "pillow>=10.0",        # wheels bundle OpenJPEG, which decodes the leaf JP2s
#   "numpy>=2.0",
#   "pyyaml>=6.0",
#   "fonttools>=4.50",     # Phantom Foundry's face.py imports it for glyph file names
# ]
# ///
"""Build the glyph-tracer test corpus from Phantom Foundry's source scans.

    uv run scripts/corpus.py --foundry <phantom-foundry checkout> --out corpus \
        --faces-file scripts/corpus-faces.txt

For every face it reads `faces/<face>/face.yaml` and `glyphs/manifest.csv` in
the foundry checkout, downloads each leaf the manifest names from the Internet
Archive (once, into `<out>/.cache/<archive_id>/`), and runs Phantom Foundry's
own `cut.cut_glyph` on every manifest row, so the ink mask, threshold and tight
box are exactly what the foundry cuts. The layout it writes is the contract in
agent_docs/corpus.md.

The foundry code is imported, not copied: `cut_glyph` is called with a Face
whose `glyphs` directory is a temporary folder and whose log is a no-op, so
nothing is written into the foundry checkout.

Re-running skips glyphs whose three files and index row already exist (a face
that is complete is not downloaded or decoded again) and rewrites index.csv
whole, sorted by face then glyph folder. Rows of faces built by an earlier run
are kept as long as their files are still there.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
import requests
import yaml
from PIL import Image

IA = "https://archive.org"
USER_AGENT = "glyph-tracer-corpus/0.1"
POTRACE_ARGS = ["--svg", "--turdsize", "2", "--alphamax", "1.0", "--opttolerance", "0.2"]
INDEX_FIELDS = ["face", "glyph", "dir", "unicode", "category", "line", "leaf",
                "cap_px", "threshold", "x", "y", "archive_id"]
GLYPH_FILES = ("gray.png", "mask.png", "potrace.svg")

Image.MAX_IMAGE_PIXELS = None      # a 600 ppi leaf is a large image, not a bomb


def leaf_jp2_url(archive_id: str, leaf: int) -> str:
    """Same URL as Phantom Foundry's fetch.leaf_jp2_url."""
    return (f"{IA}/download/{archive_id}/{archive_id}_jp2.zip/"
            f"{archive_id}_jp2%2F{archive_id}_{leaf:04d}.jp2")


class Downloader:
    """One request at a time, a pause between requests, retry with backoff."""

    def __init__(self, pause: float, retries: int = 4):
        self.session = requests.Session()
        self.session.headers["User-Agent"] = USER_AGENT
        self.pause = pause
        self.retries = retries
        self.last = 0.0
        self.bytes = 0
        self.files = 0

    def get(self, url: str, dest: Path) -> None:
        dest.parent.mkdir(parents=True, exist_ok=True)
        part = dest.with_suffix(dest.suffix + ".part")
        err: Exception | None = None
        for attempt in range(self.retries):
            wait = self.last + self.pause - time.monotonic()
            if wait > 0:
                time.sleep(wait)
            try:
                with self.session.get(url, stream=True, timeout=300) as r:
                    r.raise_for_status()
                    with part.open("wb") as f:
                        for chunk in r.iter_content(1 << 16):
                            f.write(chunk)
                self.last = time.monotonic()
                with Image.open(part) as im:      # a truncated or HTML body fails here
                    im.size
                part.replace(dest)
                self.bytes += dest.stat().st_size
                self.files += 1
                return
            except Exception as e:                # noqa: BLE001 - any failure is a retry
                self.last = time.monotonic()
                err = e
                part.unlink(missing_ok=True)
                if attempt + 1 < self.retries:
                    time.sleep(5 * 2 ** attempt)
        raise RuntimeError(f"download failed after {self.retries} tries: {url}: {err}")


def cap_px_text(v) -> str:
    """cap_height_px as the face.yaml has it: `429`, `532.5`; empty if unknown."""
    if v is None:
        return ""
    f = float(v)
    return str(int(f)) if f == int(f) else repr(f)


def read_index(path: Path) -> dict[str, dict]:
    if not path.exists():
        return {}
    with path.open(newline="") as f:
        return {r["dir"]: r for r in csv.DictReader(f) if set(INDEX_FIELDS) <= set(r)}


def write_index(path: Path, rows: dict[str, dict]) -> None:
    ordered = sorted(rows.values(), key=lambda r: (r["face"], r["dir"]))
    tmp = path.with_suffix(".csv.tmp")
    with tmp.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=INDEX_FIELDS, lineterminator="\n")
        w.writeheader()
        for r in ordered:
            w.writerow({k: r[k] for k in INDEX_FIELDS})
    tmp.replace(path)


def complete(out: Path, rel: str) -> bool:
    return all((out / rel / n).is_file() and (out / rel / n).stat().st_size > 0 for n in GLYPH_FILES)


def potrace_svg(potrace: str, mask_png: Path, svg: Path) -> None:
    """Phantom Foundry's cast_potrace: PNG -> 1-bit PBM -> potrace --svg."""
    pbm = svg.with_suffix(".pbm")
    tmp = svg.with_suffix(".svg.tmp")
    Image.open(mask_png).convert("1").save(pbm)
    try:
        subprocess.run([potrace, *POTRACE_ARGS, "-o", str(tmp), str(pbm)], check=True)
        tmp.replace(svg)
    finally:
        pbm.unlink(missing_ok=True)
        tmp.unlink(missing_ok=True)


def build_face(name: str, foundry, out: Path, pad: int, potrace: str, dl: Downloader,
               index: dict[str, dict]) -> str:
    """Build one face; returns its one-line summary. Raises to skip the face."""
    Face, cut, fname = foundry
    face = Face(name)
    if not face.yaml_path.exists() or not face.manifest_path.exists():
        raise RuntimeError("no face.yaml or glyphs/manifest.csv in the foundry checkout")
    data = yaml.safe_load(face.yaml_path.read_text()) or {}
    archive_id = (data.get("source") or {}).get("archive_id") or data.get("book")
    if not archive_id:
        raise RuntimeError("face.yaml names no archive_id")
    lines = data.get("lines") or {}
    entries = face.read_manifest()
    if not entries:
        raise RuntimeError("empty manifest")

    rel = {e.glyph: f"{name}/{fname(e.glyph)}" for e in entries}
    folded = {}
    for g, d in rel.items():                       # macOS and Windows fold case
        if folded.setdefault(d.casefold(), g) != g:
            raise RuntimeError(f"glyph folders collide: {folded[d.casefold()]!r} and {g!r} -> {d}")

    todo = [e for e in entries if not (rel[e.glyph] in index and complete(out, rel[e.glyph]))]
    done = len(entries) - len(todo)
    failed: list[str] = []
    fetched = 0

    if todo:
        cache = out / ".cache" / archive_id
        paths = {}
        for leaf in sorted({e.leaf for e in todo}):
            p = cache / f"{archive_id}_{leaf:04d}.jp2"
            if not p.exists():
                dl.get(leaf_jp2_url(archive_id, leaf), p)   # raises -> whole face skipped
                fetched += 1
            paths[leaf] = p

        with tempfile.TemporaryDirectory(prefix="glyph-tracer-cut-") as scratch:
            # The foundry's Face, pointed away from its checkout: cut_glyph writes
            # its three files into scratch and logs nowhere.
            face.glyphs = Path(scratch)
            face.log_event = lambda *a, **k: None
            leaf_now, page, gray = None, None, None
            for e in sorted(todo, key=lambda e: e.leaf):
                if e.leaf != leaf_now:
                    page = Image.open(paths[e.leaf]).convert("L")   # as cut.load_page does
                    gray = np.asarray(page)
                    leaf_now = e.leaf
                try:
                    info = cut.cut_glyph(face, e, page=page)
                    tx0, ty0, tx1, ty1 = info["tight_box_page"]
                    cp = info["pad"]
                    cut_png = np.asarray(Image.open(face.glyphs / f"{fname(e.glyph)}.png").convert("L"))
                    ink = cut_png[cp:cp + (ty1 - ty0), cp:cp + (tx1 - tx0)] == 0
                    if ink.shape != (ty1 - ty0, tx1 - tx0) or int(ink.sum()) != info["ink_pixels"]:
                        raise RuntimeError("cut PNG does not match its record")
                except Exception as err:           # noqa: BLE001 - one bad box must not lose the face
                    failed.append(f"{e.glyph} ({err})")
                    continue

                fx0, fy0 = max(0, tx0 - pad), max(0, ty0 - pad)
                fx1, fy1 = min(page.width, tx1 + pad), min(page.height, ty1 + pad)
                mask = np.full((fy1 - fy0, fx1 - fx0), 255, dtype=np.uint8)
                mask[ty0 - fy0:ty1 - fy0, tx0 - fx0:tx1 - fx0][ink] = 0

                d = out / rel[e.glyph]
                d.mkdir(parents=True, exist_ok=True)
                Image.fromarray(gray[fy0:fy1, fx0:fx1]).save(d / "gray.png", optimize=True)
                Image.fromarray(mask).save(d / "mask.png", optimize=True)
                potrace_svg(potrace, d / "mask.png", d / "potrace.svg")
                index[rel[e.glyph]] = {
                    "face": name, "glyph": e.glyph, "dir": rel[e.glyph], "unicode": e.unicode,
                    "category": e.category, "line": e.line, "leaf": e.leaf,
                    "cap_px": cap_px_text((lines.get(e.group) or {}).get("cap_height_px")),
                    "threshold": info["threshold"], "x": fx0, "y": fy0, "archive_id": archive_id,
                }

    written = len(todo) - len(failed)
    msg = (f"{name}: {len(entries)} glyphs ({written} written, {done} already there), "
           f"{len({e.leaf for e in entries})} leaves ({fetched} downloaded) from {archive_id}")
    if failed:
        msg += f"; {len(failed)} FAILED: " + "; ".join(failed)
    return msg


def face_list(args) -> list[str]:
    names: list[str] = []
    if args.faces:
        names += [s.strip() for s in args.faces.split(",")]
    if args.faces_file:
        for ln in Path(args.faces_file).read_text().splitlines():
            names.append(ln.split("#", 1)[0].strip())
    seen, out = set(), []
    for n in names:
        if n and n not in seen:
            seen.add(n)
            out.append(n)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--foundry", required=True, type=Path, help="a Phantom Foundry checkout")
    ap.add_argument("--out", required=True, type=Path, help="corpus directory to build")
    ap.add_argument("--faces", help="comma-separated face names")
    ap.add_argument("--faces-file", help="one face per line, `#` starts a comment")
    ap.add_argument("--pad", type=int, default=8, help="pixels of page kept around the ink box (default 8)")
    ap.add_argument("--pause", type=float, default=1.5, help="seconds between archive.org requests")
    ap.add_argument("--potrace", default=shutil.which("potrace") or "/opt/homebrew/bin/potrace")
    args = ap.parse_args()

    foundry_dir = args.foundry.resolve()
    if not (foundry_dir / "tools" / "foundry" / "cut.py").exists():
        ap.error(f"{foundry_dir} is not a Phantom Foundry checkout (no tools/foundry/cut.py)")
    if not Path(args.potrace).exists():
        ap.error("potrace not found (brew install potrace, or --potrace PATH)")
    faces = face_list(args)
    if not faces:
        ap.error("no faces: give --faces or --faces-file")

    sys.dont_write_bytecode = True                 # leave no __pycache__ in the foundry checkout
    sys.path.insert(0, str(foundry_dir / "tools"))
    from foundry import cut                        # noqa: E402
    from foundry.face import Face, fname           # noqa: E402

    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    index_path = out / "index.csv"
    index = {d: r for d, r in read_index(index_path).items() if complete(out, d)}
    dl = Downloader(args.pause)

    skipped = []
    for name in faces:
        try:
            print(build_face(name, (Face, cut, fname), out, args.pad, args.potrace, dl, index), flush=True)
        except Exception as err:                   # noqa: BLE001
            skipped.append(name)
            print(f"{name}: SKIPPED: {err}", flush=True)
        write_index(index_path, index)

    n_faces = len({r["face"] for r in index.values()})
    print(f"corpus: {len(index)} glyphs in {n_faces} faces at {out}; "
          f"downloaded {dl.files} leaves, {dl.bytes / 1e6:.1f} MB"
          + (f"; skipped {len(skipped)}: {', '.join(skipped)}" if skipped else ""))
    return 1 if skipped else 0


if __name__ == "__main__":
    sys.exit(main())
