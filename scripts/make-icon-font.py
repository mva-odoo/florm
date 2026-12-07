#!/usr/bin/env python3
"""Builds assets/fonts/FlormIcons.ttf: line icons (Lucide's drawings, ISC license) at the code
points of the symbols the interface uses (✔ ⚠ ⟳ ✏ 🔍 …). Loaded before the text fonts, they
replace those symbols everywhere with icons of one stroke and one size.

Needs fontTools (pip install fonttools). Run from the repository: scripts/make-icon-font.py
"""
import math
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.pens.basePen import BasePen
from fontTools.svgLib.path import parse_path

STROKE = 2.1          # on Lucide's 24 grid
SIZE = 860            # the 24 grid in font units (Plex: 1000 per em, capitals 698)
CENTER_Y = 340        # the middle of the capitals
LEFT = 70
ADVANCE = 1000


def circle(cx, cy, r):
    return f"M{cx - r} {cy}a{r} {r} 0 1 0 {2 * r} 0a{r} {r} 0 1 0 {-2 * r} 0"


def rect(x, y, w, h, r):
    return (f"M{x + r} {y}h{w - 2 * r}a{r} {r} 0 0 1 {r} {r}v{h - 2 * r}a{r} {r} 0 0 1 {-r} {r}"
            f"h{-(w - 2 * r)}a{r} {r} 0 0 1 {-r} {-r}v{-(h - 2 * r)}a{r} {r} 0 0 1 {r} {-r}z")


CHECK = ["M20 6 9 17l-5-5"]
X = ["M18 6 6 18", "m6 6 12 12"]
SEARCH = [circle(11, 11, 8), "m21 21-4.3-4.3"]
REFRESH = ["M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8", "M21 3v5h-5"]
UNDO = ["M9 14 4 9l5-5", "M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"]
FOLDER = ["M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"]
LOCK = [rect(3, 11, 18, 11, 2), "M7 11V7a5 5 0 0 1 10 0v4"]

ICONS = {
    "✔": CHECK, "✓": CHECK, "✅": CHECK,
    "✖": X, "✕": X, "❌": X,
    "⚠": ["m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3", "M12 9v4", "M12 17h.01"],
    "✳": ["M12 6v12", "M17.196 9 6.804 15", "m6.804 9 10.392 6"],
    "▶": ["M6 3 20 12 6 21 6 3z"],
    "⏸": ["M8 5v14", "M16 5v14"],
    "■": [rect(6, 6, 12, 12, 2)],
    "⟳": REFRESH, "↻": REFRESH,
    "↺": UNDO, "↶": UNDO,
    "✏": ["M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z", "m15 5 4 4"],
    "⋯": ["M5 12h.01", "M12 12h.01", "M19 12h.01"],
    "🗺": ["M14.106 5.553a2 2 0 0 0 1.788 0l3.659-1.83A1 1 0 0 1 21 4.619v12.764a1 1 0 0 1-.553.894l-4.553 2.277a2 2 0 0 1-1.788 0l-4.212-2.106a2 2 0 0 0-1.788 0l-3.659 1.83A1 1 0 0 1 3 19.381V6.618a1 1 0 0 1 .553-.894l4.553-2.277a2 2 0 0 1 1.788 0z", "M15 5.764v15", "M9 3.236v15"],
    "✨": ["M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z", "M20 3v4", "M22 5h-4"],
    "⇄": [circle(18, 18, 3), circle(6, 6, 3), "M13 6h3a2 2 0 0 1 2 2v7", "M6 9v12"],
    "🔒": LOCK,
    "🔓": [rect(3, 11, 18, 11, 2), "M7 11V7a5 5 0 0 1 9.9-1"],
    "📁": FOLDER, "📂": FOLDER,
    "🔍": SEARCH, "🔎": SEARCH,
    "🌿": ["M6 3v12", circle(18, 6, 3), circle(6, 18, 3), "M18 9a9 9 0 0 1-9 9"],
    "⬆": ["M12 19V5", "m5 12 7-7 7 7"],
    "⬇": ["M12 5v14", "m19 12-7 7-7-7"],
    "✚": ["M5 12h14", "M12 5v14"],
    "↗": ["M15 3h6v6", "M10 14 21 3", "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"],
    "💬": ["M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"],
    "⇱": ["M15 3h6v6", "M9 21H3v-6", "M21 3l-7 7", "M3 21l7-7"],
    "⇲": ["M4 14h6v6", "M20 10h-6V4", "M14 10l7-7", "M3 21l7-7"],
    "👤": ["M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2", circle(12, 7, 4)],
    "💤": ["M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"],
    "↕": ["m21 16-4 4-4-4", "M17 20V4", "m3 8 4-4 4 4", "M7 4v16"],
    "🕘": [circle(12, 12, 10), "M12 6v6l4 2"],
    "👁": ["M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0", circle(12, 12, 3)],
    "📄": ["M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z", "M14 2v4a2 2 0 0 0 2 2h4"],
    "❓": [circle(12, 12, 10), "M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3", "M12 17h.01"],
    "🔔": ["M10.268 21a2 2 0 0 0 3.464 0", "M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"],
}


class Flatten(BasePen):
    """Records the outlines of an SVG path as polylines (curves cut in short segments)."""

    def __init__(self):
        super().__init__(None)
        self.lines, self.cur = [], None

    def _moveTo(self, p):
        self.cur = [p]
        self.lines.append(self.cur)

    def _lineTo(self, p):
        self.cur.append(p)

    def _curveToOne(self, p1, p2, p3):
        p0 = self.cur[-1]
        for i in range(1, 13):
            t = i / 12
            a, b, c, d = (1 - t) ** 3, 3 * (1 - t) ** 2 * t, 3 * (1 - t) * t * t, t ** 3
            self.cur.append((a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]))

    def _qCurveToOne(self, p1, p2):
        p0 = self.cur[-1]
        for i in range(1, 9):
            t = i / 8
            self.cur.append(((1 - t) ** 2 * p0[0] + 2 * (1 - t) * t * p1[0] + t * t * p2[0], (1 - t) ** 2 * p0[1] + 2 * (1 - t) * t * p1[1] + t * t * p2[1]))

    def _closePath(self):
        if self.cur and self.cur[0] != self.cur[-1]:
            self.cur.append(self.cur[0])


def to_font(p):
    x, y = p
    return (LEFT + x * SIZE / 24, CENTER_Y + (12 - y) * SIZE / 24)


def clockwise(poly):
    area = sum(poly[i][0] * poly[(i + 1) % len(poly)][1] - poly[(i + 1) % len(poly)][0] * poly[i][1] for i in range(len(poly)))
    return poly if area < 0 else poly[::-1]


def stroke(lines):
    """Each segment a quad and each point a disk: their union (non-zero winding) is the stroke."""
    half = STROKE / 2 * SIZE / 24
    shapes = []
    for line in lines:
        pts = [to_font(p) for p in line]
        for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
            dx, dy = x1 - x0, y1 - y0
            n = math.hypot(dx, dy)
            if n < 1e-6:
                continue
            ox, oy = -dy / n * half, dx / n * half
            shapes.append(clockwise([(x0 + ox, y0 + oy), (x1 + ox, y1 + oy), (x1 - ox, y1 - oy), (x0 - ox, y0 - oy)]))
        # round ends and corners; the small turns of a cut curve need none
        for i, (x, y) in enumerate(pts):
            if 0 < i < len(pts) - 1:
                (ax, ay), (bx, by) = pts[i - 1], pts[i + 1]
                u, v = (x - ax, y - ay), (bx - x, by - y)
                nu, nv = math.hypot(*u), math.hypot(*v)
                if nu > 1e-6 and nv > 1e-6 and (u[0] * v[0] + u[1] * v[1]) / (nu * nv) > math.cos(math.radians(20)):
                    continue
            shapes.append(clockwise([(x + half * math.cos(a * math.pi / 8), y + half * math.sin(a * math.pi / 8)) for a in range(16)]))
    return shapes


def glyph(paths):
    pen = Flatten()
    for d in paths:
        parse_path(d, pen)
    tt = TTGlyphPen(None)
    for poly in stroke(pen.lines):
        tt.moveTo(tuple(round(v) for v in poly[0]))
        for p in poly[1:]:
            tt.lineTo(tuple(round(v) for v in p))
        tt.closePath()
    return tt.glyph()


def main():
    names = {ch: f"u{ord(ch):04X}" for ch in ICONS}
    order = [".notdef"] + list(names.values())
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord(ch): n for ch, n in names.items()})
    glyphs = {".notdef": TTGlyphPen(None).glyph()}
    glyphs.update({names[ch]: glyph(p) for ch, p in ICONS.items()})
    fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({n: (ADVANCE, 0) for n in order})
    fb.setupHorizontalHeader(ascent=1025, descent=-275)
    fb.setupNameTable({"familyName": "Florm Icons", "styleName": "Regular"})
    fb.setupOS2(sTypoAscender=1025, sTypoDescender=-275, usWinAscent=1025, usWinDescent=275)
    fb.setupPost()
    fb.save("assets/fonts/FlormIcons.ttf")


if __name__ == "__main__":
    main()
