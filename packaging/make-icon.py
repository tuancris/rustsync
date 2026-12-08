"""Rebuild RustSync's icon from the source artwork."""
import math
import pathlib
import struct
import zlib

root = pathlib.Path(__file__).resolve().parent
size = 256

def segment(x, y, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(x - ax - t * dx, y - ay - t * dy)

def pixel(x, y):
    edge = math.hypot(max(abs(x - 128) - 82, 0), max(abs(y - 128) - 82, 0))
    alpha = int(255 * max(0, min(1, 35.5 - edge)))
    color = (20 + y // 12, 42 + y // 8, 79 + y // 6)
    strokes = (
        ((57, 92, 192, 92), (192, 92, 165, 66), (192, 92, 165, 118)),
        ((199, 164, 64, 164), (64, 164, 91, 138), (64, 164, 91, 190)),
    )
    for lines, ink in zip(strokes, ((121, 233, 210), (166, 186, 255))):
        opacity = max(0, min(1, 9.5 - min(segment(x, y, *line) for line in lines)))
        color = tuple(round(a * (1 - opacity) + b * opacity) for a, b in zip(color, ink))
    return bytes((*color, alpha))

def chunk(kind, data):
    return struct.pack("!I", len(data)) + kind + data + struct.pack("!I", zlib.crc32(kind + data))

rows = b"".join(b"\0" + b"".join(pixel(x, y) for x in range(size)) for y in range(size))
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack("!IIBBBBB", size, size, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
ico = struct.pack("<HHHBBBBHHII", 0, 1, 1, 0, 0, 0, 0, 1, 32, len(png), 22) + png
(root / "windows" / "rustsync.ico").write_bytes(ico)
(root / "rustsync.png").write_bytes(png)
(root / "rustsync.icns").write_bytes(b"icns" + struct.pack("!I", 16 + len(png)) + b"ic08" + struct.pack("!I", 8 + len(png)) + png)
