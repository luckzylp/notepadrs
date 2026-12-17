#!/usr/bin/env python3
"""Generate the NotepadRS application icon set without third-party modules.

Outputs (into packaging/icons/):
  notepadrs.svg
  notepadrs-{16,32,48,64,128,256,512,1024}.png
  notepadrs.ico   (PNG-compressed entries, 16..256)
  notepadrs.icns  (PNG chunks: icp4..icp6, ic07..ic10)

The design is a rounded blue gradient tile with a geometric white "N".
"""

from __future__ import annotations

import math
import os
import struct
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "packaging", "icons")

TOP = (59, 130, 246)    # #3B82F6
BOTTOM = (30, 64, 175)  # #1E40AF

# Convex polygons (normalized coordinates) forming the "N".
LETTER = [
    [(0.27, 0.23), (0.385, 0.23), (0.385, 0.77), (0.27, 0.77)],
    [(0.615, 0.23), (0.73, 0.23), (0.73, 0.77), (0.615, 0.77)],
    [(0.30, 0.23), (0.415, 0.23), (0.70, 0.77), (0.585, 0.77)],
]

TILE_MIN, TILE_MAX, TILE_RADIUS = 0.04, 0.96, 0.205


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if v < lo else hi if v > hi else v


def rounded_rect_sdf(x: float, y: float) -> float:
    cx = cy = (TILE_MIN + TILE_MAX) / 2.0
    hw = (TILE_MAX - TILE_MIN) / 2.0 - TILE_RADIUS
    qx = abs(x - cx) - hw
    qy = abs(y - cy) - hw
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - TILE_RADIUS


def convex_sdf(x: float, y: float, pts: list[tuple[float, float]]) -> float:
    best = -1e9
    n = len(pts)
    for i in range(n):
        ax, ay = pts[i]
        bx, by = pts[(i + 1) % n]
        ex, ey = bx - ax, by - ay
        length = math.hypot(ex, ey)
        nx, ny = ey / length, -ex / length
        d = (x - ax) * nx + (y - ay) * ny
        if d > best:
            best = d
    return best


def letter_sdf(x: float, y: float) -> float:
    return min(convex_sdf(x, y, poly) for poly in LETTER)


def coverage(sdf: float, size: int) -> float:
    return clamp(0.5 - sdf * size)


def render(size: int) -> bytes:
    rows = bytearray()
    inv = 1.0 / size
    for py in range(size):
        rows.append(0)  # PNG filter: None
        y = (py + 0.5) * inv
        t = clamp((y - TILE_MIN) / (TILE_MAX - TILE_MIN))
        bg_r = TOP[0] + (BOTTOM[0] - TOP[0]) * t
        bg_g = TOP[1] + (BOTTOM[1] - TOP[1]) * t
        bg_b = TOP[2] + (BOTTOM[2] - TOP[2]) * t
        for px in range(size):
            x = (px + 0.5) * inv
            a = coverage(rounded_rect_sdf(x, y), size)
            if a <= 0.0:
                rows.extend((0, 0, 0, 0))
                continue
            n = coverage(letter_sdf(x, y), size)
            r = bg_r + (255.0 - bg_r) * n
            g = bg_g + (255.0 - bg_g) * n
            b = bg_b + (255.0 - bg_b) * n
            rows.extend((int(r + 0.5), int(g + 0.5), int(b + 0.5), int(a * 255.0 + 0.5)))
    return bytes(rows)


def png_bytes(size: int) -> bytes:
    raw = render(size)

    def chunk(tag: bytes, data: bytes) -> bytes:
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def build_ico(images: dict[int, bytes], sizes: list[int]) -> bytes:
    header = struct.pack("<HHH", 0, 1, len(sizes))
    entries = bytearray()
    offset = 6 + 16 * len(sizes)
    payload = bytearray()
    for size in sizes:
        data = images[size]
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        payload += data
        offset += len(data)
    return header + bytes(entries) + bytes(payload)


def build_icns(images: dict[int, bytes]) -> bytes:
    chunks = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
    ]
    body = bytearray()
    for tag, size in chunks:
        data = images[size]
        body += tag + struct.pack(">I", 8 + len(data)) + data
    return b"icns" + struct.pack(">I", 8 + len(body)) + bytes(body)


SVG = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" role="img" aria-label="NotepadRS">
  <defs>
    <linearGradient id="tile" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#3B82F6"/>
      <stop offset="1" stop-color="#1E40AF"/>
    </linearGradient>
  </defs>
  <rect x="10.24" y="10.24" width="235.52" height="235.52" rx="52.48" fill="url(#tile)"/>
  <g fill="#FFFFFF">
    <path d="M69.12 58.88h29.44v138.24H69.12z"/>
    <path d="M157.44 58.88h29.44v138.24h-29.44z"/>
    <path d="M76.8 58.88h29.44l65.28 138.24h-29.44z"/>
  </g>
</svg>
"""


def main() -> None:
    os.makedirs(OUT, exist_ok=True)
    sizes = [16, 32, 48, 64, 128, 256, 512, 1024]
    images = {}
    for size in sizes:
        data = png_bytes(size)
        images[size] = data
        with open(os.path.join(OUT, f"notepadrs-{size}.png"), "wb") as fh:
            fh.write(data)
        print(f"wrote notepadrs-{size}.png ({len(data)} bytes)")

    with open(os.path.join(OUT, "notepadrs.ico"), "wb") as fh:
        fh.write(build_ico(images, [16, 32, 48, 64, 128, 256]))
    with open(os.path.join(OUT, "notepadrs.icns"), "wb") as fh:
        fh.write(build_icns(images))
    with open(os.path.join(OUT, "notepadrs.svg"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write(SVG)
    print("wrote notepadrs.ico, notepadrs.icns, notepadrs.svg")


if __name__ == "__main__":
    main()
