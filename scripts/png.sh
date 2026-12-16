#!/bin/sh
# Render comparison figures to PNG, beside each SVG, at twice their size.
#
#   scripts/png.sh docs/figures/*.svg
#
# Uses Chrome's headless mode, since no SVG renderer ships with macOS.
# Set CHROME to the browser's binary if it lives somewhere else.
set -eu

chrome=${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}
if [ ! -x "$chrome" ]; then
    echo "Can't find Chrome at $chrome. Set CHROME to its binary." >&2
    exit 1
fi
if [ $# -eq 0 ]; then
    echo "Usage: scripts/png.sh <FILE.svg>..." >&2
    exit 2
fi

for svg in "$@"; do
    dir=$(cd "$(dirname "$svg")" && pwd)
    name=$(basename "$svg" .svg)
    # The figure's own size, from its root element.
    w=$(sed -nE '1s/.* width="([0-9]+)".*/\1/p' "$svg")
    h=$(sed -nE '1s/.* height="([0-9]+)".*/\1/p' "$svg")
    if [ -z "$w" ] || [ -z "$h" ]; then
        echo "Can't read the size of $svg. Skipped." >&2
        continue
    fi
    "$chrome" --headless --disable-gpu --hide-scrollbars --force-device-scale-factor=2 \
        --default-background-color=ffffffff --window-size="$w,$h" \
        --screenshot="$dir/$name.png" "file://$dir/$name.svg" >/dev/null 2>&1
    echo "$dir/$name.png"
done
