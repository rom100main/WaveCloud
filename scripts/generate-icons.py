#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow"]
# ///
"""Regenerate the checked-in application icons (`uv run scripts/generate-icons.py`)."""

from pathlib import Path

from PIL import Image, ImageDraw

SIZE = 1024
SCALE = 4
TILE_BOUNDS = (40, 40, 984, 984)
TILE_RADIUS = 220
BG_COLOR = "#0b0b0d"
PLAYED_COLOR = "#ff5500"
UNPLAYED_COLOR = "#52525b"

# 11 centered waveform bars mirroring the in-app played/unplayed waveform.
BAR_HEIGHTS = (124, 236, 380, 284, 524, 428, 576, 358, 454, 262, 138)
PLAYED_BARS = 7
BAR_WIDTH = 44
BAR_GAP = 24
BAR_RADIUS = 14
ICO_SIZES = [(s, s) for s in (16, 32, 48, 64, 128, 256)]


def scaled(rect: tuple[float, float, float, float]) -> tuple[float, float, float, float]:
    x0, y0, x1, y1 = rect
    return (x0 * SCALE, y0 * SCALE, x1 * SCALE, y1 * SCALE)


def main() -> None:
    output = Path(__file__).resolve().parent.parent / "packaging" / "icons"
    output.mkdir(parents=True, exist_ok=True)

    canvas = Image.new("RGBA", (SIZE * SCALE, SIZE * SCALE), (0, 0, 0, 0))
    draw = ImageDraw.Draw(canvas)
    draw.rounded_rectangle(scaled(TILE_BOUNDS), radius=TILE_RADIUS * SCALE, fill=BG_COLOR)

    total_w = len(BAR_HEIGHTS) * BAR_WIDTH + (len(BAR_HEIGHTS) - 1) * BAR_GAP
    start_x = (SIZE - total_w) / 2
    center_y = SIZE / 2
    for index, height in enumerate(BAR_HEIGHTS):
        x0 = start_x + index * (BAR_WIDTH + BAR_GAP)
        y0 = center_y - height / 2
        color = PLAYED_COLOR if index < PLAYED_BARS else UNPLAYED_COLOR
        draw.rounded_rectangle(
            scaled((x0, y0, x0 + BAR_WIDTH, y0 + height)),
            radius=BAR_RADIUS * SCALE,
            fill=color,
        )

    image = canvas.resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    image.save(output / "wavecloud.png")
    image.save(output / "wavecloud.ico", sizes=ICO_SIZES)
    image.save(output / "wavecloud.icns")


if __name__ == "__main__":
    main()
