#!/usr/bin/env python3
"""Draw the three source PNGs for the Zen app icon, using only the standard library.

The icon is a dark rounded square carrying a white "Z". Everything is rasterised here with
4x4 supersampling for the edges, so the result is antialiased without needing Pillow, ImageMagick
or a font: this box has none of them, and the sources must be regenerable by anyone who checks
out the repo.

Run from desktop/src-tauri/icons, then run build-icons.py to pack the .icns and .ico.

  python3 make-icon-sources.py
  python3 build-icons.py
"""

import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent

SIZES = (("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256))

BG = (0x0F, 0x17, 0x2A)       # dark navy, keeps white glyph contrast above 15:1
FG = (0xFF, 0xFF, 0xFF)
CORNER = 0.22                  # corner radius, fraction of the side
SS = 4                         # supersamples per axis for edge antialiasing


def _in_round_rect(u, v, radius):
    """Point test in unit square coords, True inside the rounded square."""
    cx = min(max(u, radius), 1.0 - radius)
    cy = min(max(v, radius), 1.0 - radius)
    du, dv = u - cx, v - cy
    return du * du + dv * dv <= radius * radius


def _in_glyph(u, v):
    """Point test for a Z inside the unit box, (0,0) top-left."""
    th = 0.18                  # horizontal bar thickness
    band = 0.135               # half-width of the diagonal, in u
    if v <= th or v >= 1.0 - th:
        return True
    return abs(u + v - 1.0) <= band


def render(size):
    """Return RGBA bytes for one icon at the given pixel size."""
    # glyph box, inset so the bars read as a letter and not as a border
    gx0, gy0, gw, gh = 0.24, 0.21, 0.52, 0.58
    inv = 1.0 / (SS * SS)
    rows = []
    for y in range(size):
        row = bytearray(b"\x00")            # filter byte 0 for every row
        for x in range(size):
            bg_hits = fg_hits = 0
            for sy in range(SS):
                v = (y + (sy + 0.5) / SS) / size
                for sx in range(SS):
                    u = (x + (sx + 0.5) / SS) / size
                    if not _in_round_rect(u, v, CORNER):
                        continue
                    bg_hits += 1
                    gu = (u - gx0) / gw
                    gv = (v - gy0) / gh
                    if 0.0 <= gu <= 1.0 and 0.0 <= gv <= 1.0 and _in_glyph(gu, gv):
                        fg_hits += 1
            if bg_hits == 0:
                row += bytes((0, 0, 0, 0))
                continue
            # glyph coverage inside the covered area, background fills the rest
            fg_cov = fg_hits * inv
            bg_cov = bg_hits * inv
            row += bytes((
                round(FG[0] * fg_cov + BG[0] * (bg_cov - fg_cov)),
                round(FG[1] * fg_cov + BG[1] * (bg_cov - fg_cov)),
                round(FG[2] * fg_cov + BG[2] * (bg_cov - fg_cov)),
                round(255 * bg_cov),
            ))
        rows.append(bytes(row))
    return b"".join(rows)


def _chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(
        ">I", zlib.crc32(kind + body) & 0xFFFFFFFF
    )


def write_png(path, size):
    raw = render(size)
    data = (
        b"\x89PNG\r\n\x1a\n"
        + _chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
        + _chunk(b"IDAT", zlib.compress(raw, 9))
        + _chunk(b"IEND", b"")
    )
    path.write_bytes(data)
    return data


def main():
    for name, size in SIZES:
        data = write_png(HERE / name, size)
        print(f"{name} {size}x{size} {len(data)} bytes")


if __name__ == "__main__":
    main()
