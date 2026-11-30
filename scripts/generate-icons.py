#!/usr/bin/env python3
"""Regenerate the checked-in application icons (requires Pillow)."""

from pathlib import Path

from PIL import Image, ImageDraw

output = Path(__file__).resolve().parent.parent / "packaging" / "icons"
output.mkdir(parents=True, exist_ok=True)
size = 1024
image = Image.new("RGBA", (size, size), (0, 0, 0, 0))
draw = ImageDraw.Draw(image)
draw.rounded_rectangle((40, 40, 984, 984), radius=220, fill="#ff5500")
# A cloud and waveform give the application a recognizable silhouette at small sizes.
white = "#ffffff"
draw.ellipse((355, 310, 680, 635), fill=white)
draw.ellipse((510, 390, 790, 670), fill=white)
draw.rounded_rectangle((420, 510, 790, 670), radius=80, fill=white)
for x, top in [(180, 470), (240, 420), (300, 375), (360, 435)]:
    draw.rounded_rectangle((x, top, x + 36, 670), radius=18, fill=white)
image.save(output / "soundcumulus.png")
image.save(output / "soundcumulus.ico", sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
image.save(output / "soundcumulus.icns")
