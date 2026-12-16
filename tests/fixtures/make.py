#!/usr/bin/env python3
"""Write the image fixtures for tests/library.rs: one 48 x 48 disc (radius 16,
centre 24,24, soft edge) in every encoding a scan might arrive in. The image
crate can't write most of these, so they are committed. Needs Pillow.

    python3 tests/fixtures/make.py
"""
import math, os
from PIL import Image

N = 48
HERE = os.path.dirname(os.path.abspath(__file__))
ink = [min(1.0, max(0.0, 16.5 - math.hypot(x + 0.5 - 24, y + 0.5 - 24))) for y in range(N) for x in range(N)]


def save(name, image, **kw):
    image.save(os.path.join(HERE, name), **kw)


gray = Image.new("L", (N, N))
gray.putdata([round(255 * (1 - v)) for v in ink])
save("disc-gray8.png", gray)

deep = Image.new("I;16", (N, N))
deep.putdata([round(65535 * (1 - v)) for v in ink])
save("disc-gray16.png", deep)

save("disc-rgb.png", gray.convert("RGB"))

# Black everywhere; only alpha says where the disc is. Transparent is paper.
rgba = Image.new("RGBA", (N, N))
rgba.putdata([(0, 0, 0, round(255 * v)) for v in ink])
save("disc-rgba-black-on-clear.png", rgba)

la = Image.new("LA", (N, N))
la.putdata([(0, round(255 * v)) for v in ink])
save("disc-gray-alpha.png", la)

save("disc-palette.png", gray.convert("P", palette=Image.ADAPTIVE, colors=16))

# A palette with a transparent entry: 0 is opaque black, 1 is clear black.
pal = Image.new("P", (N, N))
pal.putpalette([0, 0, 0, 0, 0, 0] + [0] * (254 * 3))
pal.putdata([0 if v > 0.5 else 1 for v in ink])
save("disc-palette-clear.png", pal, transparency=1)

save("disc-baseline.jpg", gray, quality=95)
save("disc-progressive.jpg", gray, quality=95, progressive=True)
save("disc-rgb.jpg", gray.convert("RGB"), quality=95)
save("disc-cmyk.jpg", gray.convert("CMYK"), quality=95)
