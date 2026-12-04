"""Draws 6529 AI's icons from 6529's glyph, with Python's standard library.

    python3 -I deploy/release/icons/make_icons.py          writes them here
    python3 -I deploy/release/icons/make_icons.py --check  exits 1 when a
                                                           file here differs

The glyph is crates/ai-web/static/assets/glyph-6529.svg, which the page
copies from the 6529 validator. Every edge in it is horizontal or vertical,
so each pixel's share of the glyph is computed exactly, with no
rasterizing library. The files:

  6529-ai.icns               the macOS app's icon, 16 to 1024 pixels
  6529-ai.ico                the Windows installer's and uninstaller's icon,
                             16 to 256 pixels
  wizard-*.png               Inno Setup's large wizard picture, one per
                             screen scale from 100% to 250%
  wizard-small-*.png         its small one, the same scales
  tray.ico                   the tray icon on Windows (crates/ai-tray),
                             16 to 64 pixels
  tray-stopped.ico           the same with the ring of a stopped service
  menubar.ico                the menu bar icon on a Mac, a template image
                             of 44 pixels
  menubar-stopped.ico        the same, dimmed, for a stopped service

--check compares pixels, not bytes, since another zlib can compress the
same pixels into other bytes.
"""

import array
import math
import re
import struct
import sys
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
GLYPH = HERE.parents[2] / "crates" / "ai-web" / "static" / "assets" / "glyph-6529.svg"


# --- The glyph, as rectangles. ---------------------------------------------------------

def polygons(svg):
    """Each closed outline in the SVG, as a list of (x, y) points."""
    shapes = []
    for points in re.findall(r'<polygon[^>]*\spoints="([^"]+)"', svg):
        v = [float(n) for n in points.split()]
        shapes.append(list(zip(v[0::2], v[1::2])))
    for d in re.findall(r'<path[^>]*\sd="([^"]+)"', svg):
        tokens = re.findall(r"[MmLlHhVvZz]|-?(?:\d+\.?\d*|\.\d+)", d)
        x = y = 0.0
        shape, start, cmd, i = [], (0.0, 0.0), "M", 0
        while i < len(tokens):
            if tokens[i].isalpha():
                cmd = tokens[i]
                i += 1
                if cmd in "Zz":
                    shapes.append(shape)
                    shape, (x, y) = [], start
                continue
            if cmd in "MmLl":
                dx, dy = float(tokens[i]), float(tokens[i + 1])
                i += 2
                x, y = (x + dx, y + dy) if cmd.islower() else (dx, dy)
                if cmd in "Mm":
                    if shape:
                        shapes.append(shape)
                    shape, start = [], (x, y)
                    cmd = "l" if cmd == "m" else "L"
            elif cmd in "Hh":
                x = float(tokens[i]) + (x if cmd == "h" else 0)
                i += 1
            elif cmd in "Vv":
                y = float(tokens[i]) + (y if cmd == "v" else 0)
                i += 1
            else:
                raise ValueError("glyph-6529.svg uses a path command this script doesn't read: " + cmd)
            # Relative steps add float error: 38.3 + 6.79 is 45.089999...
            x, y = round(x, 6), round(y, 6)
            shape.append((x, y))
        if shape:
            shapes.append(shape)
    return shapes


def rectangles(shapes):
    """The glyph's area, even-odd, as rectangles (x0, x1, y0, y1).

    Between two neighboring y values of the outlines, the vertical edges
    that span the band cut it into runs: inside between the first and
    second edge, outside to the third, and so on."""
    edges = []
    for shape in shapes:
        for (xa, ya), (xb, yb) in zip(shape, shape[1:] + shape[:1]):
            if xa == xb and ya != yb:
                edges.append((xa, min(ya, yb), max(ya, yb)))
            elif ya != yb:
                raise ValueError("glyph-6529.svg has an edge that is neither horizontal nor vertical")
    ys = sorted({y for _, y0, y1 in edges for y in (y0, y1)})
    rects = []
    for y0, y1 in zip(ys, ys[1:]):
        xs = sorted(x for x, a, b in edges if a <= y0 and b >= y1)
        rects += [(xs[k], xs[k + 1], y0, y1) for k in range(0, len(xs) - 1, 2)]
    return rects


def viewbox(svg):
    return [float(n) for n in re.search(r'viewBox="([^"]+)"', svg).group(1).split()]


# --- Drawing. --------------------------------------------------------------------------------

def add_rect(cov, w, h, x0, x1, y0, y1):
    """Adds each pixel's exact overlap with the rectangle to cov."""
    cols = []
    for ix in range(max(0, int(math.floor(x0))), min(w, int(math.ceil(x1)))):
        o = min(x1, ix + 1) - max(x0, ix)
        if o > 0:
            cols.append((ix, o))
    for iy in range(max(0, int(math.floor(y0))), min(h, int(math.ceil(y1)))):
        oy = min(y1, iy + 1) - max(y0, iy)
        if oy <= 0:
            continue
        row = iy * w
        for ix, ox in cols:
            cov[row + ix] += ox * oy


def rounded_square(w, h, x0, y0, side, r):
    """Coverage of a square with rounded corners. The straight parts are
    exact; pixels the corner arcs cross are sampled 8 by 8."""
    cov = array.array("d", bytes(8 * w * h))
    if side <= 0:
        return cov
    add_rect(cov, w, h, x0, x0 + side, y0, y0 + side)
    if r <= 0:
        return cov
    for cx, cy, bx0, by0 in (
        (x0 + r, y0 + r, x0, y0),
        (x0 + side - r, y0 + r, x0 + side - r, y0),
        (x0 + r, y0 + side - r, x0, y0 + side - r),
        (x0 + side - r, y0 + side - r, x0 + side - r, y0 + side - r),
    ):
        for iy in range(max(0, int(math.floor(by0))), min(h, int(math.ceil(by0 + r)))):
            for ix in range(max(0, int(math.floor(bx0))), min(w, int(math.ceil(bx0 + r)))):
                box = (min(bx0 + r, ix + 1) - max(bx0, ix)) * (min(by0 + r, iy + 1) - max(by0, iy))
                if box <= 0:
                    continue
                d = math.hypot(ix + 0.5 - cx, iy + 0.5 - cy)
                if d <= r - 0.75:
                    inside = box
                elif d >= r + 0.75:
                    inside = 0.0
                else:
                    hits = 0
                    for sy in range(8):
                        py = iy + (sy + 0.5) / 8
                        for sx in range(8):
                            px = ix + (sx + 0.5) / 8
                            if bx0 <= px < bx0 + r and by0 <= py < by0 + r and math.hypot(px - cx, py - cy) <= r:
                                hits += 1
                    inside = hits / 64
                # The corner box was counted as full by add_rect.
                cov[iy * w + ix] += inside - box
    return cov


def picture(w, h, square, glyph_px, glyph_cy=None):
    """RGBA rows of a black square (x0, y0, side, radius), or None for a
    black background, with the white glyph glyph_px wide, centered across
    and at glyph_cy down (the middle unless given)."""
    svg = GLYPH.read_text(encoding="utf-8")
    vx, vy, vw, vh = viewbox(svg)
    if square:
        bg = rounded_square(w, h, *square)
    else:
        bg = array.array("d", [1.0]) * (w * h)
    fg = array.array("d", bytes(8 * w * h))
    s = glyph_px / vw
    ox = w / 2 - (vx + vw / 2) * s
    oy = (h / 2 if glyph_cy is None else glyph_cy) - (vy + vh / 2) * s
    for x0, x1, y0, y1 in rectangles(polygons(svg)):
        add_rect(fg, w, h, x0 * s + ox, x1 * s + ox, y0 * s + oy, y1 * s + oy)
    out = bytearray()
    for i in range(w * h):
        g = min(1.0, fg[i])
        b = min(1.0, max(0.0, bg[i]))
        a = g + b * (1 - g)
        grey = round(255 * g / a) if a > 0 else 0
        out += bytes((grey, grey, grey, round(255 * a)))
    return bytes(out)


# --- File formats. ----------------------------------------------------------------------

def png(w, h, rgba, opaque=False):
    """A PNG with no timestamp or text, so equal pixels give equal files
    under one zlib."""
    if opaque:
        rgba = bytes(b for i, b in enumerate(rgba) if i % 4 != 3)
    step = w * (3 if opaque else 4)
    raw = b"".join(b"\0" + rgba[y * step:(y + 1) * step] for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", w, h, 8, 2 if opaque else 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def icns(entries):
    """entries: (type, PNG bytes). Each PNG type macOS reads since 10.7."""
    body = b"".join(kind + struct.pack(">I", 8 + len(data)) + data for kind, data in entries)
    return b"icns" + struct.pack(">I", 8 + len(body)) + body


def dib(n, rgba):
    """A 32-bit icon image: BGRA rows bottom up, then the AND mask, which
    old programs read in place of the alpha channel."""
    rows = [rgba[y * n * 4:(y + 1) * n * 4] for y in range(n)]
    pixels = b"".join(bytes(b for p in range(n) for b in (r[4 * p + 2], r[4 * p + 1], r[4 * p], r[4 * p + 3])) for r in reversed(rows))
    stride = (n + 31) // 32 * 4
    mask = b""
    for r in reversed(rows):
        bits = bytearray(stride)
        for p in range(n):
            if r[4 * p + 3] == 0:
                bits[p // 8] |= 0x80 >> (p % 8)
        mask += bytes(bits)
    head = struct.pack("<IiiHHIIiiII", 40, n, 2 * n, 1, 32, 0, len(pixels) + len(mask), 0, 0, 0, 0)
    return head + pixels + mask


def ico(images):
    """images: (size, image bytes), each a DIB or, for 256, a PNG."""
    offset = 6 + 16 * len(images)
    head, body = struct.pack("<HHH", 0, 1, len(images)), b""
    for n, data in images:
        head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), offset + len(body))
        body += data
    return head + body


# --- The pictures. ----------------------------------------------------------------------------

def mac(n):
    """Apple's icon grid: on 1024 pixels a square of 824 at 100, corners of
    185. Under 64 pixels the glyph grows, so its lines stay apart."""
    k = n / 1024
    side = 824 * k
    return picture(n, n, (100 * k, 100 * k, side, 185.4 * k), side * (0.54 if n >= 64 else 0.64))


def windows(n):
    """Windows icons fill more of their square. Whole-pixel margins keep the
    square's edges sharp at 16 and 24 pixels."""
    m = round(n / 32)
    side = n - 2 * m
    return picture(n, n, (m, m, side, 0.18 * side), side * (0.58 if n >= 32 else 0.7))


def stopped_mark(n, rgba):
    """The Windows tray icon of a stopped service: a ring in the lower right
    corner, as the 6529 validator's tray icon marks its stopped service, a
    light band between a dark outline and a dark center."""
    out = bytearray(rgba)
    r = n * 7 / 32
    cx = cy = n - r
    outline = max(n / 16, 1.0)
    band = max(n / 10, 1.5)

    def cover(edge, d):
        return min(1.0, max(0.0, edge - d + 0.5))

    def blend(i, colour, alpha):
        if alpha <= 0:
            return
        a0 = out[i + 3] / 255
        a = alpha + a0 * (1 - alpha)
        for c in range(3):
            under = out[i + c] * a0 * (1 - alpha)
            out[i + c] = round((colour[c] * alpha + under) / max(a, 1e-9))
        out[i + 3] = round(a * 255)

    for y in range(n):
        for x in range(n):
            d = math.hypot(x + 0.5 - cx, y + 0.5 - cy)
            outer = cover(r, d)
            if outer <= 0:
                continue
            i = (y * n + x) * 4
            blend(i, (0, 0, 0), outer)
            blend(i, (0xce, 0xcf, 0xd4), cover(r - outline, d) - cover(r - outline - band, d))
    return bytes(out)


def menubar(n, alpha):
    """The menu bar icon on a Mac, a template image: the glyph in black on
    nothing, which macOS draws in the menu bar's own color. The image is
    shown 22 points high, so 44 pixels fill a Retina screen's two pixels a
    point, and the glyph is 16 points across. alpha dims it for a stopped
    service."""
    rgba = bytearray(picture(n, n, (0, 0, 0, 0), n * 16 / 22))
    for i in range(0, len(rgba), 4):
        rgba[i] = rgba[i + 1] = rgba[i + 2] = 0
        rgba[i + 3] = round(rgba[i + 3] * alpha)
    return bytes(rgba)


# The tray icon's sizes: 16 pixels at 100% scaling, then 125% to 400%.
TRAY = (16, 20, 24, 32, 40, 48, 64)
MENUBAR = 44

# Inno Setup's sizes for 100%, 150%, 200% and 250% scaling.
LARGE = [(164, 314), (246, 471), (328, 628), (410, 785)]
SMALL = [55, 83, 110, 138]


def files():
    out = {}
    m = {n: png(n, n, mac(n)) for n in (16, 32, 64, 128, 256, 512, 1024)}
    out["6529-ai.icns"] = icns([
        (b"icp4", m[16]), (b"icp5", m[32]), (b"ic11", m[32]), (b"ic12", m[64]), (b"ic07", m[128]),
        (b"ic13", m[256]), (b"ic08", m[256]), (b"ic14", m[512]), (b"ic09", m[512]), (b"ic10", m[1024]),
    ])
    images = [(n, dib(n, windows(n))) for n in (16, 24, 32, 48, 64, 128)]
    out["6529-ai.ico"] = ico(images + [(256, png(256, 256, windows(256)))])
    out["tray.ico"] = ico([(n, dib(n, windows(n))) for n in TRAY])
    out["tray-stopped.ico"] = ico([(n, dib(n, stopped_mark(n, windows(n)))) for n in TRAY])
    out["menubar.ico"] = ico([(MENUBAR, dib(MENUBAR, menubar(MENUBAR, 1.0)))])
    out["menubar-stopped.ico"] = ico([(MENUBAR, dib(MENUBAR, menubar(MENUBAR, 0.4)))])
    for w, h in LARGE:
        out["wizard-%dx%d.png" % (w, h)] = png(w, h, picture(w, h, None, 0.56 * w, h / 3), opaque=True)
    for n in SMALL:
        out["wizard-small-%d.png" % n] = png(n, n, picture(n, n, None, 0.64 * n), opaque=True)
    return out


# --- --check. ------------------------------------------------------------------------------

def pixels(data):
    """What a file shows: each PNG's header and inflated rows, each DIB's
    bytes, and the order and types of the entries."""
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        i, head, idat = 8, b"", b""
        while i < len(data):
            n, kind = struct.unpack(">I4s", data[i:i + 8])
            if kind == b"IHDR":
                head = data[i + 8:i + 8 + n]
            elif kind == b"IDAT":
                idat += data[i + 8:i + 8 + n]
            i += 12 + n
        return ("png", head, zlib.decompress(idat))
    if data[:4] == b"icns":
        i, entries = 8, []
        while i < len(data):
            kind, n = struct.unpack(">4sI", data[i:i + 8])
            entries.append((kind, pixels(data[i + 8:i + n])))
            i += n
        return ("icns", entries)
    if data[:4] == b"\0\0\1\0":
        count = struct.unpack("<H", data[4:6])[0]
        entries = []
        for k in range(count):
            w, h, _, _, _, _, n, off = struct.unpack("<BBBBHHII", data[6 + 16 * k:22 + 16 * k])
            part = data[off:off + n]
            entries.append((w, h, pixels(part) if part[:8] == b"\x89PNG\r\n\x1a\n" else part))
        return ("ico", entries)
    return ("bytes", data)


def main(argv):
    check = argv[1:] == ["--check"]
    if argv[1:] and not check:
        print("usage: make_icons.py [--check]", file=sys.stderr)
        return 2
    differ = []
    for name, data in sorted(files().items()):
        path = HERE / name
        if check:
            if not path.is_file() or pixels(path.read_bytes()) != pixels(data):
                differ.append(name)
        else:
            path.write_bytes(data)
            print("wrote %s, %d bytes" % (path.relative_to(HERE.parents[2]).as_posix(), len(data)))
    if differ:
        print("differ from what make_icons.py draws: %s; run python3 -I deploy/release/icons/make_icons.py" % ", ".join(differ))
        return 1
    if check:
        print("the icons match glyph-6529.svg")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
