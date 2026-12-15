#!/usr/bin/env python3
"""Draw the Cicada app icon and write every size the bundles need.

The icon lives in code rather than in git as binaries: CI runs this before a
build, and a local build can run it once. Requires Pillow.
"""
from pathlib import Path

from PIL import Image, ImageDraw

SIZES = (32, 48, 64, 128, 256, 512, 1024)


def draw() -> Image.Image:
    S = 512
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([0, 0, S - 1, S - 1], radius=int(S * 0.22), fill=(14, 18, 17, 255))
    d.rounded_rectangle([6, 6, S - 7, S - 7], radius=int(S * 0.20), outline=(52, 211, 153, 60), width=4)
    heights = (0.34, 0.60, 0.92, 0.58, 0.32)
    bw, gap = int(S * 0.085), int(S * 0.055)
    x = (S - (5 * bw + 4 * gap)) // 2
    cy = S // 2
    for h in heights:
        bh = int(S * h * 0.62)
        y0 = cy - bh // 2
        d.rounded_rectangle([x, y0, x + bw, y0 + bh], radius=bw // 2, fill=(52, 211, 153, 255))
        x += bw + gap
    return img


def main() -> None:
    out = Path(__file__).resolve().parent.parent / "app" / "src-tauri" / "icons"
    out.mkdir(parents=True, exist_ok=True)
    base = draw()
    for size in SIZES:
        base.resize((size, size), Image.LANCZOS).save(out / f"{size}x{size}.png")
    base.resize((256, 256), Image.LANCZOS).save(out / "128x128@2x.png")
    base.resize((32, 32), Image.LANCZOS).save(out / "32x32.png")
    base.resize((128, 128), Image.LANCZOS).save(out / "128x128.png")
    base.save(out / "icon.png")
    base.save(
        out / "icon.ico",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"wrote {len(SIZES) + 6} files to {out}")


if __name__ == "__main__":
    main()
