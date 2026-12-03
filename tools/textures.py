"""Regenerates the surface textures of the client (assets/textures/*.png).

    python tools/textures.py [--cache DIR]

Sources: ambientCG materials, CC0 1.0 (public domain, no attribution required;
listed anyway in assets/textures/SOURCES.md). The colour and the OpenGL normal
maps are used.

Each material gets two 512 px maps for a realistic look (photographic surfaces,
relief that catches the light):
  - `<name>.png`, colour: the photo with its natural contrast, its saturation
    halved and its mean brightness brought to ~0.9 (linear). The renderer
    multiplies it by the colour of Project-s-content (configs/materials.toml),
    so a material keeps the shade the map designer chose;
  - `<name>_n.png`, normal map (OpenGL convention, +Y up), its relief scaled by
    a per-material strength (joints of bricks and tiles deep, concrete subtle).

Needs Pillow (`pip install pillow`); downloads go to --cache (kept between runs).
"""

import argparse
import io
import math
import urllib.request
import zipfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "textures"
SIZE = 512
MEAN = 0.9  # linear brightness the colour map averages to
SATURATION = 0.5  # share of the photo's own colour kept

# material (configs/materials.toml) -> (ambientCG asset, relief strength)
TEXTURES = {
    "concrete": ("Concrete034", 0.6),
    "concrete_dark": ("Concrete031", 0.6),
    "brick": ("Bricks060", 1.0),
    "plaster": ("Plaster001", 0.5),
    "wood": ("Planks037A", 0.8),
    "crate": ("Planks023A", 0.9),
    "metal_thin": ("CorrugatedSteel009", 1.0),
    "metal_thick": ("Metal032", 0.6),
    "sand": ("Ground054", 0.7),
    "grass": ("Grass004", 0.7),
    "tile": ("Tiles139", 1.0),
}


def srgb_to_linear(c: float) -> float:
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def linear_to_srgb(c: float) -> float:
    return c * 12.92 if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def maps(asset: str, cache: Path) -> tuple[Image.Image, Image.Image]:
    archive = cache / f"{asset}_1K-PNG.zip"
    if not archive.is_file():
        url = f"https://ambientcg.com/get?file={asset}_1K-PNG.zip"
        req = urllib.request.Request(url, headers={"User-Agent": "project-s-textures"})
        with urllib.request.urlopen(req, timeout=120) as r:
            archive.write_bytes(r.read())
    with zipfile.ZipFile(archive) as z:

        def load(suffix: str) -> Image.Image:
            name = next(n for n in z.namelist() if n.endswith(suffix))
            img = Image.open(io.BytesIO(z.read(name))).convert("RGB")
            return img.resize((SIZE, SIZE), Image.LANCZOS)

        return load("_Color.png"), load("_NormalGL.png")


def pixels(img: Image.Image) -> list[tuple[int, int, int]]:
    b = img.tobytes()
    return list(zip(b[0::3], b[1::3], b[2::3]))


def colour(img: Image.Image) -> Image.Image:
    lin = [srgb_to_linear(v / 255) for v in range(256)]
    px = pixels(img)
    grey = [0.2126 * lin[r] + 0.7152 * lin[g] + 0.0722 * lin[b] for r, g, b in px]
    gain = MEAN / (sum(grey) / len(grey))
    out = []
    for (r, g, b), y in zip(px, grey):
        out.append(
            tuple(
                round(linear_to_srgb(min((y + (lin[c] - y) * SATURATION) * gain, 1.0)) * 255)
                for c in (r, g, b)
            )
        )
    res = Image.new("RGB", img.size)
    res.putdata(out)
    return res


def normal(img: Image.Image, strength: float) -> Image.Image:
    out = []
    for r, g, b in pixels(img):
        x, y, z = (r / 127.5 - 1) * strength, (g / 127.5 - 1) * strength, max(b / 127.5 - 1, 0.05)
        n = math.sqrt(x * x + y * y + z * z)
        out.append(tuple(round((v / n + 1) * 127.5) for v in (x, y, z)))
    res = Image.new("RGB", img.size)
    res.putdata(out)
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", default=str(ROOT / "target" / "texture-sources"))
    a = ap.parse_args()
    cache = Path(a.cache)
    cache.mkdir(parents=True, exist_ok=True)
    OUT.mkdir(parents=True, exist_ok=True)
    for material, (asset, strength) in TEXTURES.items():
        col, nor = maps(asset, cache)
        for out, img in ((OUT / f"{material}.png", colour(col)), (OUT / f"{material}_n.png", normal(nor, strength))):
            img.save(out, optimize=True)
            print(f"{out.relative_to(ROOT)}  <- {asset}  ({math.ceil(out.stat().st_size / 1024)} Kio)")


if __name__ == "__main__":
    main()
