#!/usr/bin/env python3
"""Build icon.icns and icon.ico from the PNGs already in this directory.

Both containers allow an embedded PNG block, so no image library is needed: the payload bytes are
copied through untouched and only the container headers are written here. That matters because this
box has no ImageMagick, no png2icns, no icotool and no PIL, and the icons have to be rebuilt by
anyone who checks out the repo.

Run from desktop/src-tauri/icons.

  icns  magic "icns", total length, then chunks of (4-byte type, 4-byte length, payload)
        icp5 = 32x32, ic07 = 128x128, ic08 = 256x256
  ico   ICONDIR (reserved, type=1, count), then one 16-byte entry per image, then the PNG blobs.
        Width and height are single bytes, so 256 is written as 0.

The largest source here is 256x256, so the .icns carries no 512 or 1024 variant. macOS will scale the
256 for the large Dock and Finder sizes. Replace the PNG set with 512 and 1024 sources and rerun this
to add ic09 and ic10.
"""

import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

# (icns type, source png, expected pixel width)
ICNS = [("icp5", "32x32.png", 32), ("ic07", "128x128.png", 128), ("ic08", "128x128@2x.png", 256)]
# (source png, pixel width)
ICO = [("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256)]

PNG_MAGIC = b"\x89PNG\r\n\x1a\n"


def read_png(name):
    data = (HERE / name).read_bytes()
    if not data.startswith(PNG_MAGIC):
        sys.exit(f"{name} is not a PNG")
    # width from the IHDR chunk, so a renamed file cannot slip through as the wrong size
    width, height = struct.unpack(">II", data[16:24])
    if width != height:
        sys.exit(f"{name} is {width}x{height}, not square")
    return data, width


def build_icns():
    chunks = []
    for kind, name, expect in ICNS:
        data, width = read_png(name)
        if width != expect:
            sys.exit(f"{kind} wants {expect}px, {name} is {width}px")
        chunks.append(kind.encode() + struct.pack(">I", len(data) + 8) + data)
    body = b"".join(chunks)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def build_ico():
    blobs = []
    for name, expect in ICO:
        data, width = read_png(name)
        if width != expect:
            sys.exit(f"ico wants {expect}px, {name} is {width}px")
        blobs.append((width, data))
    header = struct.pack("<HHH", 0, 1, len(blobs))
    offset = len(header) + 16 * len(blobs)
    entries, payload = b"", b""
    for width, data in blobs:
        dim = 0 if width >= 256 else width
        entries += struct.pack(
            "<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset + len(payload)
        )
        payload += data
    return header + entries + payload


def main():
    icns, ico = build_icns(), build_ico()
    (HERE / "icon.icns").write_bytes(icns)
    (HERE / "icon.ico").write_bytes(ico)
    print(f"icon.icns {len(icns)} bytes, icon.ico {len(ico)} bytes")


if __name__ == "__main__":
    main()
