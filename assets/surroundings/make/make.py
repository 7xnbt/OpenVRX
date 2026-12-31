"""Paints OpenVRX's surroundings: pictures of a place, all around.

    python make.py                  every picture and its thumbnail, into the folder above
    python make.py aurora dunes     only these
    python make.py --look DIR ...   small, and as somebody standing there sees them, into DIR

Everything is computed: each place is a file `<name>.cu` with its sky, its
shapes and its ground, and `common.cu` looks into every direction.  It needs
an NVIDIA card, PyTorch with CUDA, numpy and Pillow.
"""
import io
import math
import os
import sys
import time

# PyTorch asks where CUDA is installed, but its own compiler needs no files of it.
os.environ.setdefault("CUDA_HOME", os.path.dirname(os.path.abspath(__file__)))

import numpy
import torch
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
PLACES = ("aurora", "mountain_night", "quiet_horizon", "blue_hour", "dunes", "morning_mist")
WIDE, FINE = 6144, 4
THUMB = (448, 336)


def paint(name, wide, fine):
    """The light from every direction, as numbers."""
    high = wide // 2
    source = "".join(open(os.path.join(HERE, f), encoding="utf-8").read() for f in ("common.cu", name + ".cu"))
    kernel = torch.cuda._compile_kernel(source, "render", nvcc_options=["-use_fast_math"])
    out = torch.zeros((high, wide, 3), dtype=torch.float32, device="cuda")
    # In stripes: Windows takes the card away from work that takes too long.
    rows = max(16, 128 * 6144 // wide // (fine * fine) // 4 * 2)
    for row in range(0, high, rows):
        count = min(rows, high - row)
        kernel(grid=((wide + 15) // 16, (count + 7) // 8, 1), block=(16, 8, 1), args=[out[row:], wide, high, row, count, fine])
        torch.cuda.synchronize()
    return out


def to_screen(light):
    """8 bit sRGB.  Bright light is rolled off softly, and a fine grain hides
    the steps between dark shades, which would be bands otherwise: in how
    bright they are, and more coarsely in their colour, which a JPEG keeps at
    half the size."""
    knee = 0.6
    light = torch.where(light > knee, knee + (1 - knee) * (1 - torch.exp(-(light - knee) / (1 - knee))), light).clamp(0, 1)
    code = torch.where(light <= 0.0031308, light * 12.92, 1.055 * light.clamp(min=1e-9) ** (1 / 2.4) - 0.055) * 255
    dice = torch.Generator(device="cuda").manual_seed(1)
    high, wide = code.shape[:2]
    y = torch.randn((high, wide), device="cuda", generator=dice) * 0.65
    cb, cr = (torch.randn((high // 2, wide // 2), device="cuda", generator=dice).repeat_interleave(2, 0).repeat_interleave(2, 1) * 0.55 for _ in range(2))
    noise = torch.stack([y + 1.402 * cr, y - 0.344 * cb - 0.714 * cr, y + 1.772 * cb], 2)
    return (code + noise).round().clamp(0, 255).byte().cpu().numpy()


def jpeg(picture):
    """The bytes of a JPEG.  The usual tables save on dark, faint detail and
    would take the grain away; these keep it."""
    tables = [[round(first + 0.21 * (i // 8 + i % 8)) for i in range(64)] for first in (1.8, 1.44)]
    out = io.BytesIO()
    Image.fromarray(picture).save(out, "JPEG", qtables=tables, subsampling=2, optimize=True)
    return out.getvalue()


def seen(picture, yaw, pitch, fov, size):
    """What somebody sees who looks that way, `size` pixels."""
    wide, high = size
    high_p, wide_p = picture.shape[:2]
    f = 0.5 * wide / math.tan(math.radians(fov) / 2)
    x, y = numpy.meshgrid((numpy.arange(wide) + 0.5 - wide / 2) / f, -(numpy.arange(high) + 0.5 - high / 2) / f)
    z = -numpy.ones_like(x)
    p, a = math.radians(pitch), math.radians(yaw)
    y, z = y * math.cos(p) - z * math.sin(p), y * math.sin(p) + z * math.cos(p)
    x, z = x * math.cos(a) - z * math.sin(a), x * math.sin(a) + z * math.cos(a)
    n = numpy.sqrt(x * x + y * y + z * z)
    u = (numpy.arctan2(x, -z) / (2 * math.pi) + 0.5) * wide_p - 0.5
    v = numpy.arccos(numpy.clip(y / n, -1, 1)) / math.pi * high_p - 0.5
    x0, y0 = numpy.floor(u).astype(int), numpy.floor(v).astype(int)
    fx, fy = (u - x0)[..., None], (v - y0)[..., None]
    at = lambda i, j: (picture[numpy.clip(y0 + j, 0, high_p - 1), (x0 + i) % wide_p].astype("float32") / 255) ** 2.2
    c = (at(0, 0) * (1 - fx) + at(1, 0) * fx) * (1 - fy) + (at(0, 1) * (1 - fx) + at(1, 1) * fx) * fy
    return (c ** (1 / 2.2) * 255 + 0.5).astype("uint8")


def sheet(picture, fov=90, size=500):
    """Front, right, back, left, up, straight up, down and straight down on one sheet."""
    views = [(0, 0), (90, 0), (180, 0), (-90, 0), (0, 45), (0, 90), (0, -35), (0, -90)]
    tiles = [seen(picture, yaw, pitch, fov, (size, size)) for yaw, pitch in views]
    return numpy.concatenate([numpy.concatenate(tiles[:4], 1), numpy.concatenate(tiles[4:], 1)], 0)


def main():
    names = sys.argv[1:]
    look = None
    if names[:1] == ["--look"]:
        look, names = names[1], names[2:]
    for name in names or PLACES:
        begun = time.time()
        if look:
            picture = to_screen(paint(name, 4096, 2))
            Image.fromarray(sheet(picture)).save(os.path.join(look, name + "_views.png"))
            Image.fromarray(picture).resize((1536, 768), Image.LANCZOS).save(os.path.join(look, name + "_whole.png"))
        else:
            picture = to_screen(paint(name, WIDE, FINE))
            whole = jpeg(picture)
            with open(os.path.join(HERE, "..", name + ".jpg"), "wb") as file:
                file.write(whole)
            small = Image.fromarray(seen(picture, 0, 4, 78, THUMB))
            small.save(os.path.join(HERE, "..", name + "_small.jpg"), quality=90, subsampling=0, optimize=True)
            print(f"{name}: {len(whole) / 1e6:.2f} MB")
        print(f"{name}: {time.time() - begun:.1f} s")


if __name__ == "__main__":
    main()
