#!/usr/bin/env python3
"""Draw the paper's figures as SVG. Edit this file, not the SVG. Width 912 px fits a page of the pitch theme."""
import math
from html import escape
INK, BLUE, TINT, MUTED, GRID = "#003049", "#005CB9", "#E1EEF9", "#5B6770", "#9AA8B5"
W = 912

class Fig:
    def __init__(self, name, height, title, desc):
        self.name, self.h, self.title, self.desc, self.items = name, height, title, desc, []
    def add(self, s): self.items.append(s)
    def text(self, x, y, s, size=18, anchor="middle", weight=400, fill=INK, italic=False):
        st = ' font-style="italic"' if italic else ""
        self.add(f'<text x="{x:g}" y="{y:g}" font-size="{size}" text-anchor="{anchor}" font-weight="{weight}" fill="{fill}"{st}>{escape(s)}</text>')
    def box(self, x, y, w, h, s, kind="live", size=18):
        """kind: live (tinted, solid), start (dark), dead (white, dashed, crossed)"""
        fill, stroke, col, dash, sw = {"live": (TINT, BLUE, INK, "", 2), "start": (INK, INK, "#FFFFFF", "", 2),
            "dead": ("#FFFFFF", GRID, MUTED, ' stroke-dasharray="5 4"', 1.6), "plain": ("#FFFFFF", INK, INK, "", 1.4)}[kind]
        self.add(f'<rect x="{x:g}" y="{y:g}" width="{w:g}" height="{h:g}" rx="7" fill="{fill}" stroke="{stroke}" stroke-width="{sw}"{dash}/>')
        self.text(x + w / 2, y + h / 2 + size * .35, s, size, fill=col)
    def cross(self, x, y, r=6):
        self.add(f'<path d="M{x-r:g} {y-r:g}L{x+r:g} {y+r:g}M{x-r:g} {y+r:g}L{x+r:g} {y-r:g}" stroke="{INK}" stroke-width="2.4" stroke-linecap="round"/>')
    def tick(self, x, y, r=7):
        self.add(f'<path d="M{x-r:g} {y:g}L{x-r*.2:g} {y+r*.8:g}L{x+r:g} {y-r*.8:g}" fill="none" stroke="{BLUE}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>')
    def ring(self, x, y, r=6):
        self.add(f'<circle cx="{x:g}" cy="{y:g}" r="{r}" fill="#FFFFFF" stroke="{BLUE}" stroke-width="2.4"/>')
    def line(self, x1, y1, x2, y2, dead=False, arrow=False, width=None):
        a = ' marker-end="url(#a)"' if arrow else ""
        d = ' stroke-dasharray="5 4"' if dead else ""
        self.add(f'<line x1="{x1:g}" y1="{y1:g}" x2="{x2:g}" y2="{y2:g}" stroke="{GRID if dead else BLUE}" stroke-width="{width or (1.6 if dead else 2.2)}"{d}{a}/>')
    def heads(self, left, right, xl, xr, split, bottom=0):
        self.text(xl, 26, "Before", 20, "start", 600); self.text(xl + 86, 26, left, 18, "start", fill=MUTED)
        self.text(xr, 26, "After", 20, "start", 600); self.text(xr + 72, 26, right, 18, "start", fill=MUTED)
        self.add(f'<line x1="{split}" y1="8" x2="{split}" y2="{bottom or self.h-8}" stroke="{GRID}" stroke-width="1"/>')
    def save(self):
        body = "\n".join(self.items)
        open(self.name + ".svg", "w").write(f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {self.h}" width="{W}" height="{self.h}" role="img" aria-labelledby="t d" font-family="'Source Sans 3','Segoe UI','DejaVu Sans',Arial,sans-serif">
<title id="t">{escape(self.title)}</title>
<desc id="d">{escape(self.desc)}</desc>
<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="{BLUE}"/></marker></defs>
<rect width="{W}" height="{self.h}" fill="#FFFFFF"/>
{body}
</svg>
''')

# 1. The search and its four factors
f = Fig("fig-1-search", 330, "The search for makisa", "From the state ma(t)kisa nine rules are tried. Only the compound rule fits; it splits off the root mat and leads to the state kisa, which is a root. Synthesis runs the rules forwards and gets makisa again. The four factors are marked: D states, m paths per state, r rules per state, c work per try.")
f.box(12, 118, 120, 46, "makisa", "start", 20); f.text(72, 104, "word", 17, fill=MUTED)
f.line(132, 141, 192, 141, arrow=True); f.box(196, 118, 140, 46, "ma(t)kisa", "live", 20); f.text(266, 104, "state", 17, fill=MUTED)
rules = ["ne-", "i-", "-ka", "-si", "-nu", "-pe", "-lim", "-ma"]
for i, r in enumerate(rules):
    y = 40 + i * 25 + (4 if i > 3 else 0)
    f.line(338, 141, 420, y - 5, dead=True); f.text(428, y, r, 18, "start", fill=MUTED); f.cross(480, y - 6, 5)
f.line(338, 146, 422, 258); f.text(428, 268, "compound", 18, "start", 600); f.tick(546, 262)
f.line(562, 256, 612, 204, arrow=True); f.box(616, 170, 108, 46, "kisa", "live", 20); f.text(670, 156, "state", 17, fill=MUTED)
f.text(670, 240, "with mat split off", 17, fill=MUTED)
f.line(724, 193, 776, 193, arrow=True); f.box(780, 170, 120, 46, "mat + kisa", "plain", 19); f.text(840, 156, "both are roots", 17, fill=MUTED)
f.add(f'<path d="M840 216V310H72V168" fill="none" stroke="{BLUE}" stroke-width="2.2" marker-end="url(#a)"/>')
f.add('<rect x="216" y="296" width="468" height="28" fill="#FFFFFF"/>'); f.text(450, 316, "synthesis: run the rules forwards, get makisa again", 17)
f.text(566, 34, "D", 20, "start", 700, BLUE); f.text(596, 34, "different states", 18, "start")
f.text(566, 60, "m", 20, "start", 700, BLUE); f.text(596, 60, "paths that reach each of them", 18, "start")
f.text(566, 86, "r", 20, "start", 700, BLUE); f.text(596, 86, "rules tried in one state", 18, "start")
f.text(566, 112, "c", 20, "start", 700, BLUE); f.text(596, 112, "work for one try", 18, "start")
f.save()

# 2. Look ahead
f = Fig("fig-2-look-ahead", 270, "Look ahead: matpilu", "Before: ten states are visited for matpilu, eight of them dead, shown dashed and crossed. After: the lexicon is asked first whether a root ends at the split, and only the states matpilu and pilu remain.")
f.heads("10 states, 8 of them dead", "2 states, none dead", 12, 640, 616)
f.box(232, 48, 124, 42, "matpilu", "live", 20)
kids = ["atpilu", "tpilu", "pilu", "ilu", "lu", "u", "as verb"]
for i, k in enumerate(kids):
    x = 12 + i * 85; live = k == "pilu"
    f.line(294, 90, x + 38, 138, dead=not live); f.box(x, 140, 76, 40, k, "live" if live else "dead", 18)
    if not live and k not in ("ilu", "as verb"): f.cross(x + 38, 198)
f.tick(12 + 2 * 85 + 38, 198)
for i, k in ((3, "lu"), (6, "tense?")):
    x = 12 + i * 85; f.line(x + 38, 180, x + 38, 206, dead=True); f.box(x, 208, 76, 36, k, "dead", 18); f.cross(x + 38, 257)
f.box(704, 48, 124, 42, "matpilu", "live", 20); f.line(766, 90, 766, 138, arrow=True); f.box(716, 140, 100, 40, "pilu", "live", 18); f.tick(766, 200)
f.text(766, 236, "asked first:", 17, fill=MUTED); f.text(766, 258, "does a root end here?", 17, fill=MUTED)
f.save()

# 3. One stand-in
f = Fig("fig-3-stand-in", 270, "One stand-in: makisaka", "Before: a t may have stood before each of the two k's, so four forms are searched separately. After: one form with two optional t's, written in brackets, is searched once.")
f.heads("4 forms, 52 states", "1 form, 21 states", 12, 600, 576)
def fan(x, y, w, h): f.add(f'<path d="M{x} {y}L{x-w/2} {y+h}H{x+w/2}Z" fill="{TINT}" stroke="{BLUE}" stroke-width="1.8"/>')
for i, k in enumerate(["makisaka", "matkisaka", "makisatka", "matkisatka"]):
    x = 12 + i * 139; f.box(x, 62, 126, 44, k, "live", 20); f.line(x + 63, 106, x + 63, 128); fan(x + 63, 128, 104, 76); f.text(x + 63, 190, "search", 17)
f.text(290, 244, "n places give 2ⁿ forms", 19, fill=MUTED)
f.box(652, 62, 190, 44, "ma(t)kisa(t)ka", "live", 20); f.line(747, 106, 747, 128); fan(747, 128, 124, 76); f.text(747, 190, "search", 17)
f.text(747, 244, "n places give n marks", 19, fill=MUTED)
f.save()

# 4. Once each: the real 19 visits and 9 states of nemakisakasi
f = Fig("fig-4-once-each", 390, "Once each: nemakisakasi", "Before: the search is a tree of nineteen visits with six leaves. After: visits to the same state are joined, which gives a graph of nine states; the six paths through it are still the six derivations.")
f.heads("19 visits", "9 states, the same 6 paths", 12, 400, 380)
E = {"A": "BC", "B": "DE", "C": "DF", "D": "GH", "E": "H", "F": "G", "G": "I", "H": "I", "I": ""}
leaves = [0]
def tree(n, d):
    kids = [tree(c, d + 1) for c in E[n]]
    if kids: x = sum(k[0] for k in kids) / len(kids)
    else: x = 34 + leaves[0] * 60; leaves[0] += 1
    y = 66 + d * 72
    for k in kids: f.line(x, y, k[0], k[1])
    dots.append((x, y, n)); return x, y
dots = []; tree("A", 0)
for x, y, n in dots:
    f.add(f'<circle cx="{x:g}" cy="{y:g}" r="13" fill="{INK if n == "A" else TINT}" stroke="{BLUE if n != "A" else INK}" stroke-width="2"/>'); f.text(x, y + 5.5, n, 16, fill="#FFFFFF" if n == "A" else INK)
P = {"A": (652, 0), "B": (560, 1), "C": (744, 1), "D": (652, 2), "E": (474, 2), "F": (830, 2), "G": (744, 3), "H": (560, 3), "I": (652, 4)}
T = {"A": "nema(t)kisa(t)kasi", "B": "ma(t)kisa(t)kasi", "C": "nema(t)kisa(t)ka", "D": "ma(t)kisa(t)ka", "E": "kisa(t)kasi", "F": "nema(t)kisa(t)", "G": "ma(t)kisa(t)", "H": "kisa(t)ka", "I": "kisa(t)"}
for a, bs in E.items():
    for b in bs: f.line(P[a][0], 66 + P[a][1] * 72 + 16, P[b][0], 66 + P[b][1] * 72 - 16)
for n, (x, r) in P.items():
    w = {"A": 182, "B": 172, "C": 172, "E": 124}.get(n, 156); f.box(x - w / 2, 66 + r * 72 - 17, w, 34, f"{n}  {T[n]}", "start" if n == "A" else "live", 16)
f.save()

# 5. Settle at load
f = Fig("fig-5-at-load", 330, "Settle at load: pilusi", "Before: in the state pilusi nine rules are tried. Seven fail, -si fits, and the compound rule fits but leads to a dead state, shown as an open circle. After: a table made when the grammar is loaded lists the affixes by first and last segment, so only -si and the compound rule are tried.")
f.heads("9 rules tried", "2 rules tried", 12, 440, 416)
f.box(12, 150, 112, 44, "pilusi", "live", 20)
for i, r in enumerate(["ne-", "i-", "-ka", "-si", "-nu", "-pe", "-lim", "-ma", "compound"]):
    y = 60 + i * 31; ok = r == "-si"; fits = ok or r == "compound"
    f.line(124, 172, 238, y - 6, dead=not fits); f.text(246, y, r, 19, "start", 600 if ok else 400, INK if fits else MUTED)
    (f.tick if ok else f.ring if fits else f.cross)(362, y - 6, 6)
f.ring(20, 317, 5); f.text(32, 322, "fits, next state is dead", 15, "start", fill=MUTED)
f.box(440, 150, 112, 44, "pilusi", "live", 20)
f.add(f'<rect x="592" y="66" width="178" height="212" rx="7" fill="#FFFFFF" stroke="{INK}" stroke-width="1.4"/>')
f.text(681, 56, "noun rules, listed at load", 17, fill=MUTED)
for i, (a, b, hot) in enumerate([("starts in n", "ne-", 0), ("starts in i", "i-", 0), ("ends in a", "-ka -ma", 0), ("ends in i", "-si", 1), ("ends in u", "-nu", 0), ("ends in e", "-pe", 0), ("ends in m", "-lim", 0)]):
    y = 70 + i * 29.4
    if hot: f.add(f'<rect x="594" y="{y:g}" width="174" height="29" fill="{TINT}" stroke="{BLUE}" stroke-width="2"/>')
    f.text(602, y + 21, a, 17, "start", 600 if hot else 400); f.text(760, y + 21, b, 17, "end", 600 if hot else 400)
f.line(552, 172, 590, 172, arrow=True); f.line(770, 172, 812, 172, arrow=True); f.text(820, 178, "-si", 19, "start", 600); f.tick(870, 172, 6)
f.add(f'<path d="M496 194V304H782" fill="none" stroke="{BLUE}" stroke-width="2.2" marker-end="url(#a)"/>'); f.text(790, 310, "compound", 18, "start"); f.ring(897, 304, 6)
f.save()

# 6. Cheap question first
f = Fig("fig-6-cheap-first", 270, "Cheap question first: -ka and -si tried on pilusi", "Before: each try reads all six segments, whether it fails or not. After: the affix is compared at its own edge first. The failing try -ka reads one segment; the successful try -si reads two and then all six.")
f.heads("every try reads the whole form", "the edge first", 12, 480, 456, 206)
def cells(x, y, word, read, label, ok, after):
    f.text(x, y + 28, label, 20, "start", 600)
    for i, c in enumerate(word):
        r = i in read
        f.add(f'<rect x="{x+52+i*40}" y="{y}" width="38" height="42" fill="{TINT if r else "#FFFFFF"}" stroke="{BLUE if r else GRID}" stroke-width="{2.2 if r else 1.4}"/>'); f.text(x + 71 + i * 40, y + 28, c, 20, fill=INK if r else MUTED)
    (f.tick if ok else f.cross)(x + 312, y + 21); f.text(x + 332, y + 28, after, 19, "start")
cells(12, 62, "pilusi", range(6), "-ka", False, "6 read"); cells(12, 146, "pilusi", range(6), "-si", True, "6 read")
cells(480, 62, "pilusi", [5], "-ka", False, "1 read"); cells(480, 146, "pilusi", range(6), "-si", True, "2 + 6")
f.text(12, 238, "Worth it when a < (1 − p) · b:  a = edge test, b = full match, p = share of tries that pass", 19, "start")
f.save()

# 7. One word through all five
f = Fig("fig-7-all-five", 330, "Work for nemakisakasi as the strategies are added", "Dot plot on a logarithmic scale: 20,885 comparisons with no strategy; 6,305 with one stand-in, 3.31 times fewer; 1,186 with look ahead added, 5.32 times fewer; 839 with once each, 1.41 times fewer; 442 with settling at load, 1.90 times fewer; 423 with the cheap question first, 1.04 times fewer.")
f.text(12, 26, "Comparisons for nemakisakasi in the model parser (logarithmic scale)", 19, "start", 600)
rows = [("no strategy", 20885), ("+ one stand-in", 6305), ("+ look ahead", 1186), ("+ once each", 839), ("+ settle at load", 442), ("+ cheap question first", 423)]
xs = [round(240 + 520 * math.log10(v / 100) / math.log10(300), 1) for _, v in rows]
f.add('<path d="M' + "".join(f"{'' if i == 0 else 'H'}{x:g}" + (f" {62}" if i == 0 else "") + (f"V{107 + i * 45}" if i < 5 else "") for i, x in enumerate(xs)) + f'" fill="none" stroke="{GRID}" stroke-width="2"/>')
for i, (n, v) in enumerate(rows):
    y = 62 + i * 45
    f.text(228, y + 6, n, 19, "end"); f.text(xs[i] - 14, y + 6, f"{v:,}", 20, "end", 600)
    f.add(f'<circle cx="{xs[i]:g}" cy="{y}" r="7" fill="{BLUE}"/>')
    if i: f.text(xs[i-1] + 12, y + 6, f"÷ {rows[i-1][1] / v:.2f}", 19, "start", fill=MUTED)
f.add(f'<line x1="240" y1="312" x2="760" y2="312" stroke="{INK}"/>')
for t in (100, 1000, 10000):
    x = 240 + 520 * math.log10(t / 100) / math.log10(300); f.add(f'<line x1="{x:.1f}" y1="312" x2="{x:.1f}" y2="318" stroke="{INK}"/>'); f.text(x, 329, f"{t:,}", 14, fill=MUTED)
f.save()
