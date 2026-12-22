"""Draw the desktop app's icon: a price path shaped like an N. Writes app/assets/icon.png and icon.ico."""
import struct
import zlib

import numpy as np

from ..lab.prices import ROOT


def draw(n):
    s = 4 * n
    y, x = (np.mgrid[0:s, 0:s] + 0.5) / s
    r, d = 0.21, np.hypot(np.maximum(np.abs(x - .5) - .5 + .21, 0), np.maximum(np.abs(y - .5) - .5 + .21, 0))
    img = np.zeros((s, s, 4))
    inside = d <= r
    img[inside] = (16, 23, 33, 255)
    pts = np.array([(.20, .78), (.30, .24), (.44, .50), (.53, .40), (.70, .76), (.80, .22)])
    w = .052 if n > 32 else .066
    near = np.full((s, s), 9.0)
    for a, b in zip(pts[:-1], pts[1:]):
        v = b - a
        t = np.clip(((x - a[0]) * v[0] + (y - a[1]) * v[1]) / (v @ v), 0, 1)
        near = np.minimum(near, np.hypot(x - a[0] - t * v[0], y - a[1] - t * v[1]))
    img[near <= w] = (68, 227, 207, 255)
    p = img.copy()
    p[..., :3] *= p[..., 3:] / 255
    p = p.reshape(n, 4, n, 4, 4).mean((1, 3))
    a = p[..., 3:]
    p[..., :3] = np.where(a > 0, p[..., :3] * 255 / np.maximum(a, 1e-9), 0)
    return np.clip(p + .5, 0, 255).astype(np.uint8)


def png(img):
    n = len(img)
    c = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    raw = b"".join(b"\0" + row.tobytes() for row in img)
    return b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + c(b"IDAT", zlib.compress(raw, 9)) + c(b"IEND", b"")


def main():
    out = ROOT / "app" / "assets"
    sizes = [16, 24, 32, 48, 64, 128, 256]
    data = [png(draw(n)) for n in sizes]
    (out / "icon.png").write_bytes(data[-1])
    head, at = struct.pack("<HHH", 0, 1, len(sizes)), 6 + 16 * len(sizes)
    for n, d in zip(sizes, data):
        head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(d), at)
        at += len(d)
    (out / "icon.ico").write_bytes(head + b"".join(data))


if __name__ == "__main__":
    main()
