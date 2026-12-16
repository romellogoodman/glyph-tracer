#!/bin/sh
# Regenerate the comparison figures in docs/figures/ from the test corpus.
#
#   scripts/figures.sh [corpus]        corpus defaults to ./corpus
#
# Each figure is `glyph-tracer compare` on one corpus glyph: the scan,
# potrace's outline and glyph-tracer's. Needs potrace on PATH and a built
# corpus (agent_docs/corpus.md). Run it again whenever the tracer changes;
# the README shows some of these.
#
# The set is meant to be fair, not flattering: one letter per kind of type
# the tool is for, and it includes letters where glyph-tracer is no closer
# to the scan than potrace (tudor-black-C, plymouth-G). Keep it that way.
set -eu

cd "$(dirname "$0")/.."
corpus=${1:-corpus}
out=docs/figures

if [ ! -f "$corpus/index.csv" ]; then
    echo "Can't find $corpus/index.csv. Build the corpus first (agent_docs/corpus.md)." >&2
    exit 1
fi

cargo build --release --quiet
bin=${CARGO_TARGET_DIR:-target}/release/glyph-tracer
mkdir -p "$out"

# figure <name> <face>/<glyph folder> [compare options]
figure() {
    name=$1
    glyph=$2
    shift 2
    "$bin" compare "$corpus/$glyph/gray.png" --mask "$corpus/$glyph/mask.png" --output "$out/$name.svg" --json "$@" |
        sed -E 's/.*"glyphTracer":\{[^}]*"points":([0-9]+),"scanError":([0-9.]{6})[^}]*\}.*"potrace":\{[^}]*"points":([0-9]+),"scanError":([0-9.]{6})[^}]*\}.*/\1 \2 \3 \4/' |
        { read -r gp ge pp pe; printf '%-26s glyph-tracer %3s points %s   potrace %3s points %s\n' "$name" "$gp" "$ge" "$pp" "$pe"; }
}

# A sans at 72 pt: straight stems and one bowl.
figure franklin-gothic-R      franklin-gothic-atf1906/R_
# A small size, 18 pt at 117 px of cap height, where a pixel is a large part
# of a serif. The detail is the foot of the stem.
figure modern-antique-R-18pt  modern-antique-atf1897/R_.18pt --detail 4,98,30,30
# A hairline modern at 48 pt. The detail is the ear.
figure bodoni-book-g          bodoni-book-atf1917/g --detail 76,4,34,34
# A heavy roman at 120 pt, with bowls and serifs, as points and as a solid shape.
figure plymouth-B             plymouth/B_
figure plymouth-B-fill        plymouth/B_ --fill
# The same face where glyph-tracer's scan error is close to potrace's of the two.
figure plymouth-G             plymouth/G_
# Blackletter at 48 pt: hard corners and a hairline. glyph-tracer is not closer here.
figure tudor-black-C          tudor-black-atf1897/C_ --detail 254,18,44,44
# A script lowercase at 54 pt.
figure french-script-d        french-script-atf1897/d.54pt
# Wood type, eight line.
figure wood-266-S             wood-266-class-l/S_
