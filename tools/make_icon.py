"""Draws assets/nodoff.ico: the viewfinder from the tray, on a dark rounded square. No dependencies."""
import os, struct, zlib

SIZES = (16, 20, 24, 32, 48, 64, 128, 256)

def segment(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy or 1e-6)))
    return ((px - ax - dx * t) ** 2 + (py - ay - dy * t) ** 2) ** 0.5

def sample(x, y):
    """RGBA of one point of a 16 unit square."""
    ax, ay = abs(x - 8), abs(y - 8)
    r = 3.6
    ox, oy = max(ax - (7.75 - r), 0), max(ay - (7.75 - r), 0)
    if (ox * ox + oy * oy) ** 0.5 > r:
        return None
    half, arm, round_, stroke = 4.7, 2.5, 1.3, 1.25
    arc = 99.0
    if ax >= half - round_ and ay >= half - round_:
        arc = abs(((ax - half + round_) ** 2 + (ay - half + round_) ** 2) ** 0.5 - round_)
    edge = min(segment(ax, ay, half, half - arm, half, half - round_),
               segment(ax, ay, half - round_, half, half - arm, half))
    if min(arc, edge) <= stroke / 2:
        return (245, 245, 246)
    if (ax * ax + ay * ay) ** 0.5 <= 1.6:
        return (255, 90, 95)
    return (34, 34, 37)

def png(size):
    ss = 4
    rows = bytearray()
    for py in range(size):
        rows.append(0)
        for px in range(size):
            total, hits = [0, 0, 0], 0
            for sy in range(ss):
                for sx in range(ss):
                    colour = sample((px + (sx + 0.5) / ss) * 16 / size, (py + (sy + 0.5) / ss) * 16 / size)
                    if colour:
                        hits += 1
                        total = [t + c for t, c in zip(total, colour)]
            rows += bytes([t // hits if hits else 0 for t in total] + [hits * 255 // (ss * ss)])
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")

images = [png(s) for s in SIZES]
offset = 6 + 16 * len(SIZES)
directory = struct.pack("<HHH", 0, 1, len(SIZES))
for size, image in zip(SIZES, images):
    directory += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), offset)
    offset += len(image)
assets = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
with open(os.path.join(assets, "nodoff.ico"), "wb") as f:
    f.write(directory + b"".join(images))
with open(os.path.join(assets, "nodoff.png"), "wb") as f:
    f.write(images[-1])
