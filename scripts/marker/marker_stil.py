#!/usr/bin/env python3
"""clip_cover.py - TikTok-Cover (1080x1920) im gemalten Marker-Look fuer Twitch-Clips.

Beispiel:
  python3 clip_cover.py --bild clip.mp4 --zeit 4.2 --text "ER MERKT|ES NICHT" \\
      --streamer NAME --kreis 0.62,0.48,0.09 --figur tuerkis --laune schock --out cover.png

Braucht: pip install cairocffi pillow ; ffmpeg nur, wenn --bild ein Video ist.
"""
import argparse, math, os, random, subprocess, sys, tempfile
try: import cairocffi as C
except (ImportError, OSError): import cairo as C   # Windows: pip install pycairo
from PIL import Image, ImageFilter, ImageOps

W, H = 1080, 1920
WEISS, ROT, TUERKIS, TINTE = (.97,.96,.93), (.93,.16,.13), (.16,.80,.72), (.055,.055,.06)
# Selbst entworfene Strich-Buchstaben: Zeichen -> (Breite, [(rund?, Punkte)])
BUCHSTABEN = {
 ' ': (0.32, []),
 '!': (0.2, [(0, [(0.12, 1.03), (0.09, 0.3)]), (0, [(0.08, 0.03), (0.09, 0.0)])]),
 '"': (0.28, [(0, [(0.08, 1.04), (0.06, 0.78)]), (0, [(0.22, 1.04), (0.2, 0.78)])]),
 '#': (0.7, [(0, [(0.27, 0.95), (0.14, 0.02)]), (0, [(0.55, 0.97), (0.42, 0.0)]), (0, [(0.05, 0.64), (0.68, 0.68)]), (0, [(0.02, 0.3), (0.64, 0.33)])]),
 '%': (0.7, [(0, [(0.6, 1), (0.1, 0)]), (1, [(0.16, 0.98), (0.04, 0.84), (0.16, 0.7), (0.27, 0.84), (0.16, 0.98)]), (1, [(0.54, 0.3), (0.42, 0.16), (0.54, 0.02), (0.66, 0.16), (0.54, 0.3)])]),
 '&': (0.66, [(1, [(0.62, 0.02), (0.2, 0.62), (0.22, 0.94), (0.42, 0.9), (0.36, 0.62), (0.06, 0.34), (0.12, 0.04), (0.38, 0.02), (0.6, 0.4)])]),
 "'": (0.14, [(0, [(0.09, 1.04), (0.06, 0.78)])]),
 '(': (0.26, [(1, [(0.24, 1.06), (0.06, 0.72), (0.06, 0.28), (0.24, -0.08)])]),
 ')': (0.26, [(1, [(0.03, 1.06), (0.21, 0.72), (0.21, 0.28), (0.03, -0.08)])]),
 '+': (0.5, [(0, [(0.25, 0.76), (0.24, 0.22)]), (0, [(0.02, 0.48), (0.49, 0.51)])]),
 ',': (0.18, [(0, [(0.11, 0.08), (0.04, -0.18)])]),
 '-': (0.42, [(0, [(0.04, 0.46), (0.4, 0.49)])]),
 '.': (0.16, [(0, [(0.07, 0.03), (0.09, 0.0)])]),
 '/': (0.46, [(0, [(0.44, 1.02), (0.03, -0.04)])]),
 '0': (0.52, [(1, [(0.3, 0.97), (0.1, 0.8), (0.04, 0.42), (0.14, 0.04), (0.32, 0.0), (0.48, 0.3), (0.46, 0.74), (0.3, 0.97), (0.22, 0.95)])]),
 '1': (0.28, [(0, [(0.02, 0.72), (0.2, 0.96), (0.2, 0)])]),
 '2': (0.52, [(1, [(0.05, 0.78), (0.22, 0.98), (0.44, 0.84), (0.38, 0.5), (0.05, 0.03), (0.2, 0.05), (0.52, 0.03)])]),
 '3': (0.48, [(1, [(0.05, 0.86), (0.28, 0.97), (0.42, 0.76), (0.2, 0.53), (0.44, 0.32), (0.27, 0.0), (0.02, 0.1)])]),
 '4': (0.5, [(0, [(0.3, 0.97), (0.02, 0.33), (0.5, 0.36)]), (0, [(0.38, 0.62), (0.36, -0.04)])]),
 '5': (0.52, [(0, [(0.5, 0.98), (0.12, 0.96), (0.08, 0.56)]), (1, [(0.08, 0.56), (0.3, 0.62), (0.5, 0.4), (0.4, 0.06), (0.16, -0.01), (0.02, 0.12)])]),
 '6': (0.52, [(1, [(0.44, 0.98), (0.18, 0.72), (0.04, 0.32), (0.16, 0.02), (0.38, 0.04), (0.48, 0.28), (0.3, 0.48), (0.08, 0.34)])]),
 '7': (0.5, [(0, [(0.02, 0.95), (0.48, 0.97), (0.18, -0.03)]), (0, [(0.12, 0.5), (0.45, 0.53)])]),
 '8': (0.48, [(1, [(0.4, 0.82), (0.2, 0.97), (0.08, 0.76), (0.38, 0.38), (0.32, 0.03), (0.06, 0.1), (0.13, 0.42), (0.4, 0.74), (0.37, 0.87)])]),
 '9': (0.52, [(1, [(0.44, 0.72), (0.3, 0.96), (0.08, 0.84), (0.08, 0.58), (0.28, 0.48), (0.44, 0.66), (0.45, 0.4), (0.36, -0.02)])]),
 ':': (0.16, [(0, [(0.08, 0.7), (0.09, 0.67)]), (0, [(0.07, 0.12), (0.08, 0.09)])]),
 '?': (0.56, [(1, [(0.04, 0.78), (0.2, 1.02), (0.5, 0.95), (0.52, 0.68), (0.3, 0.5), (0.27, 0.27)]), (0, [(0.26, 0.03), (0.28, 0.0)])]),
 '@': (0.8, [(1, [(0.52, 0.5), (0.36, 0.6), (0.24, 0.38), (0.36, 0.2), (0.52, 0.36), (0.55, 0.58), (0.55, 0.28), (0.7, 0.26), (0.76, 0.55), (0.55, 0.88), (0.2, 0.8), (0.02, 0.42), (0.16, 0.02), (0.5, -0.08), (0.7, 0.02)])]),
 'A': (0.68, [(0, [(0.02, -0.02), (0.34, 1.02), (0.67, -0.03)]), (0, [(0.13, 0.36), (0.57, 0.38)])]),
 'B': (0.6, [(0, [(0.07, 1), (0.06, 0)]), (1, [(0.03, 0.98), (0.38, 1), (0.5, 0.77), (0.36, 0.55), (0.09, 0.52), (0.42, 0.5), (0.6, 0.26), (0.4, 0.0), (0.04, 0.01)])]),
 'C': (0.66, [(1, [(0.62, 0.84), (0.42, 1), (0.14, 0.82), (0.03, 0.45), (0.16, 0.1), (0.42, -0.02), (0.65, 0.17)])]),
 'D': (0.66, [(0, [(0.08, 1), (0.06, 0)]), (1, [(0.02, 0.98), (0.36, 0.98), (0.64, 0.6), (0.56, 0.18), (0.3, 0.0), (0.03, 0.01)])]),
 'E': (0.6, [(0, [(0.55, 0.97), (0.06, 1), (0.04, 0.02), (0.6, 0.0)]), (0, [(0.05, 0.53), (0.46, 0.55)])]),
 'F': (0.56, [(0, [(0.55, 0.98), (0.07, 1), (0.05, -0.03)]), (0, [(0.06, 0.53), (0.44, 0.55)])]),
 'G': (0.7, [(1, [(0.62, 0.84), (0.4, 1.01), (0.12, 0.82), (0.03, 0.45), (0.16, 0.08), (0.42, -0.02), (0.64, 0.14), (0.65, 0.44)]), (0, [(0.66, 0.44), (0.4, 0.43)])]),
 'H': (0.7, [(0, [(0.06, 1.02), (0.03, 0)]), (0, [(0.65, 0.98), (0.66, -0.03)]), (0, [(0.03, 0.48), (0.67, 0.53)])]),
 'I': (0.16, [(0, [(0.09, 1), (0.06, 0)])]),
 'J': (0.5, [(1, [(0.44, 1), (0.45, 0.3), (0.33, 0.0), (0.12, 0.02), (0.02, 0.22)])]),
 'K': (0.64, [(0, [(0.07, 1.02), (0.05, -0.02)]), (0, [(0.6, 0.98), (0.09, 0.45), (0.63, -0.03)])]),
 'L': (0.54, [(0, [(0.07, 1.03), (0.04, 0.02), (0.54, 0.03)])]),
 'M': (0.86, [(0, [(0.02, 0), (0.1, 1), (0.42, 0.32), (0.76, 1.03), (0.84, -0.02)])]),
 'N': (0.7, [(0, [(0.05, -0.02), (0.07, 1), (0.62, 0.02), (0.65, 1.03)])]),
 'O': (0.72, [(1, [(0.4, 1), (0.14, 0.86), (0.03, 0.45), (0.17, 0.06), (0.42, -0.01), (0.66, 0.28), (0.64, 0.74), (0.42, 1.0), (0.3, 0.98)])]),
 'P': (0.6, [(0, [(0.07, 1), (0.05, -0.06)]), (1, [(0.02, 0.96), (0.36, 1.03), (0.6, 0.78), (0.42, 0.48), (0.07, 0.42)])]),
 'Q': (0.76, [(1, [(0.4, 1), (0.14, 0.86), (0.03, 0.45), (0.17, 0.06), (0.42, -0.01), (0.66, 0.28), (0.64, 0.74), (0.42, 1.0), (0.3, 0.98)]), (0, [(0.42, 0.25), (0.74, -0.1)])]),
 'R': (0.66, [(0, [(0.07, 0.98), (0.05, -0.02)]), (1, [(0.02, 0.95), (0.38, 1.02), (0.6, 0.8), (0.42, 0.55), (0.08, 0.47)]), (0, [(0.26, 0.48), (0.66, -0.04)])]),
 'S': (0.6, [(1, [(0.56, 0.87), (0.34, 1.02), (0.09, 0.84), (0.16, 0.6), (0.45, 0.45), (0.57, 0.22), (0.34, -0.02), (0.03, 0.12)])]),
 'T': (0.62, [(0, [(0, 0.96), (0.64, 1)]), (0, [(0.33, 0.98), (0.31, -0.03)])]),
 'U': (0.66, [(1, [(0.06, 1.01), (0.04, 0.4), (0.14, 0.05), (0.36, -0.02), (0.56, 0.14), (0.6, 0.5), (0.61, 1)])]),
 'V': (0.64, [(0, [(0.02, 1), (0.32, -0.02), (0.63, 1.02)])]),
 'W': (0.92, [(0, [(0.02, 1), (0.22, -0.01), (0.45, 0.7), (0.68, -0.02), (0.92, 1.03)])]),
 'X': (0.62, [(0, [(0.03, 1), (0.6, 0)]), (0, [(0.6, 1), (0.02, -0.02)])]),
 'Y': (0.62, [(0, [(0.03, 1), (0.32, 0.48), (0.28, -0.02)]), (0, [(0.61, 1.02), (0.32, 0.48)])]),
 'Z': (0.6, [(0, [(0.04, 0.97), (0.58, 1), (0.03, 0.02), (0.6, 0.03)])]),
 '_': (0.5, [(0, [(0.0, -0.02), (0.5, 0.01)])]),
 'Ä': (0.68, [(0, [(0.02, -0.02), (0.34, 0.86), (0.67, -0.03)]), (0, [(0.13, 0.32), (0.57, 0.34)]), (0, [(0.17, 1.09), (0.18, 1.06)]), (0, [(0.5, 1.1), (0.51, 1.07)])]),
 'Ö': (0.72, [(1, [(0.4, 0.86), (0.14, 0.74), (0.03, 0.4), (0.17, 0.05), (0.42, -0.01), (0.66, 0.26), (0.64, 0.64), (0.42, 0.86), (0.3, 0.85)]), (0, [(0.2, 1.09), (0.21, 1.06)]), (0, [(0.5, 1.1), (0.51, 1.07)])]),
 'Ü': (0.66, [(1, [(0.06, 0.86), (0.04, 0.36), (0.14, 0.05), (0.36, -0.02), (0.56, 0.14), (0.6, 0.46), (0.61, 0.86)]), (0, [(0.18, 1.09), (0.19, 1.06)]), (0, [(0.47, 1.1), (0.48, 1.07)])]),
 'ß': (0.56, [(1, [(0.06, -0.02), (0.07, 0.6), (0.14, 0.92), (0.34, 1), (0.48, 0.82), (0.36, 0.58), (0.3, 0.5), (0.52, 0.32), (0.44, 0.03), (0.22, 0.04)])]),
 '€': (0.68, [(1, [(0.64, 0.86), (0.42, 1), (0.2, 0.82), (0.12, 0.45), (0.24, 0.1), (0.44, -0.02), (0.66, 0.14)]), (0, [(0.0, 0.6), (0.46, 0.62)]), (0, [(0.0, 0.38), (0.42, 0.4)])]),
}

UMSCHRIFT = {'\u201e':'"','\u201c':'"','\u201d':'"','\u2019':"'",'\u2013':'-','\u2014':'-','\u2026':'...'}


def verdichten(rund, p, schritt=4):
    if rund and len(p) > 2:
        q = [p[0]] + list(p) + [p[-1]]; o = []
        for i in range(len(p)-1):
            a, b, c, d = q[i:i+4]
            for j in range(12):
                u = j/12
                o.append(tuple(.5*(2*b[k]+(c[k]-a[k])*u+(2*a[k]-5*b[k]+4*c[k]-d[k])*u*u+(3*b[k]-a[k]-3*c[k]+d[k])*u**3) for k in (0,1)))
        p = o + [p[-1]]
    r = [p[0]]
    for a, b in zip(p, p[1:]):
        n = max(1, int(math.dist(a, b)/schritt))
        r += [(a[0]+(b[0]-a[0])*k/n, a[1]+(b[1]-a[1])*k/n) for k in range(1, n+1)]
    return r


def rauschen(r, n, schritt):
    k = [r.gauss(0, 1) for _ in range(n//schritt+4)]; o = []
    for j in range(n):
        u = j/schritt; i = int(u); f = u-i; f = f*f*(3-2*f); o.append(k[i]*(1-f)+k[i+1]*f)
    return o


def pinsel(c, r, pts, breite, farbe, druck, wackeln=2.4, trocken=.16, rund=1):
    """Ein Markerstrich aus Borsten: ungleicher Druck, zittrig, leicht trocken."""
    p = verdichten(rund, pts); n = len(p)
    if n < 2: return
    nx, ny, nw, nd, fx, fy = (rauschen(r, n, s) for s in (34, 31, 22, 16, 9, 9))
    P = [(x+wackeln*(nx[i]+.22*fx[i]), y+wackeln*(ny[i]+.22*fy[i])) for i, (x, y) in enumerate(p)]
    B = []
    for i in range(n):
        u = i/max(1, n-1)*(len(druck)-1); a = min(int(u), len(druck)-2); f = u-a
        B.append(max(4, breite*(druck[a]*(1-f)+druck[a+1]*f)*(1+.07*nw[i])))
    T = []
    for i in range(n):
        a, b = P[max(0, i-3)], P[min(n-1, i+3)]; l = math.hypot(b[0]-a[0], b[1]-a[1]) or 1
        T.append((-(b[1]-a[1])/l, (b[0]-a[0])/l))
    c.set_source_rgb(*farbe); c.set_line_cap(C.LINE_CAP_ROUND); N = 23
    v = [abs(r.gauss(0, .10))*breite for _ in range(N)]; h = [abs(r.gauss(0, .16))*breite for _ in range(N)]
    for b in range(N):
        o = (b/(N-1)-.5)*.9; q = rauschen(r, n, 26); z = rauschen(r, n, 7); grenze = (1.55-trocken*(1.1+1.5*abs(o)))*1.25
        for i in range(n-1):
            if q[i]+.45*nd[i]+.25*z[i] > grenze: continue
            if i*4 < v[b]*(.4+2*abs(o)) or (n-i)*4 < h[b]*(.4+2*abs(o)): continue
            e = o*B[i]*(1+.05*z[i]); e2 = o*B[i+1]*(1+.05*z[i+1])
            c.set_line_width(B[i]/N*2); c.move_to(P[i][0]+T[i][0]*e, P[i][1]+T[i][1]*e)
            c.line_to(P[i+1][0]+T[i+1][0]*e2, P[i+1][1]+T[i+1][1]*e2); c.stroke()


def rand(c, striche, extra):
    """Schwarzer Rand unter der Schrift, damit sie auf jedem Bild lesbar ist."""
    c.set_source_rgb(*TINTE); c.set_line_cap(C.LINE_CAP_ROUND); c.set_line_join(C.LINE_JOIN_ROUND)
    for p, b, _, _ in striche:
        q = verdichten(1, p, 8); c.set_line_width(b*1.25+extra); c.move_to(*q[0])
        for x in q[1:]: c.line_to(*x)
        c.stroke()


def malen(c, r, striche, doppelt=True, extra=20):
    rand(c, striche, extra)
    for p, b, f, dr in striche:
        for n in range(2 if doppelt else 1):
            e = b*.28; q = p
            if n: ox, oy = r.uniform(-e, e), r.uniform(-e, e); q = [(x+ox+r.uniform(-e, e)*.45, y+oy+r.uniform(-e, e)*.45) for x, y in p]
            pinsel(c, r, q, b*(1.12 if n else 1.2), f, dr, 2.6 if b > 17 else 1.4)


def natuerlich(r, p, rund, j=.032):
    if rund: return [(x+r.uniform(-j, j), y+r.uniform(-j, j)) for x, y in p]
    o = [p[0]]
    for a, b in zip(p, p[1:]):
        l = math.dist(a, b); k = r.uniform(.02, .06)*r.choice((1, -1)); f = r.uniform(.42, .6)
        if l > .25: o.append((a[0]+(b[0]-a[0])*f-(b[1]-a[1])*k, a[1]+(b[1]-a[1])*f+(b[0]-a[0])*k))
        o.append((b[0]+r.uniform(-j, j), b[1]+r.uniform(-j, j)) if l > .08 else b)
    return o


LUECKE = .24
def textmass(t): return sum(BUCHSTABEN[z][0] for z in t)+LUECKE*(len(t)-1)


def sauber(t):
    for a, b in UMSCHRIFT.items(): t = t.replace(a, b)
    t = ''.join(z if z == '\u00df' else z.upper() for z in t); fehlt = sorted({z for z in t if z not in BUCHSTABEN})
    if fehlt: print('Hinweis: diese Zeichen gibt es in der Schrift nicht, ausgelassen:', ' '.join(fehlt), file=sys.stderr)
    return ' '.join(''.join(z for z in t if z in BUCHSTABEN).split())


def zeile(r, t, x, y, s, breite, farbe=WEISS, steigung=-.03):
    o = []; x0 = x; dr = 0
    for z in t:
        w, ss = BUCHSTABEN[z]; kx = s*r.uniform(.94, 1.05); ky = s*r.uniform(.92, 1.08); dr = dr*.5+r.uniform(-.035, .035)*s; a = r.uniform(-.06, .06)
        for rund, p in ss:
            if len(p) == 2 and math.dist(*p) < .06:   # Punkt
                hoch = p[0][1] > 1; f = .14 if hoch else .36   # Umlaut-Punkte kleiner und hoeher
                q = [(p[0][0]*kx+breite*f*math.cos(i*1.1), -(p[0][1]+(.09 if hoch else 0))*ky+breite*f*math.sin(i*1.1)) for i in range(8)]
            else: q = [(u*kx, -v*ky) for u, v in natuerlich(r, p, rund)]
            q = [(x+u*math.cos(a)-v*math.sin(a), y+dr+(x-x0)*steigung+u*math.sin(a)+v*math.cos(a)) for u, v in q]
            o.append((q, breite, farbe, [r.uniform(.82, 1.18) for _ in range(5)]))
        x += w*kx+LUECKE*s*r.uniform(.8, 1.15)
    return o


def umbrechen(t):
    """Automatisch 1-3 moeglichst gleich breite Zeilen."""
    w = t.split(' ')
    if len(w) == 1 or textmass(t) < 4.2: return [t]
    best = None
    import itertools
    for n in (2, 3):
        for s in itertools.combinations(range(1, len(w)), n-1):
            k = [0, *s, len(w)]; z = [' '.join(w[a:b]) for a, b in zip(k, k[1:])]; m = [textmass(x) for x in z]
            wert = max(m)+.35*(max(m)-min(m))+(1.1 if n == 3 else 0)
            if best is None or wert < best[0]: best = (wert, z)
    return best[1]


def figur(c, x, y, s, farbe, laune, seed, blick=None, licht=1, dreh=None):
    r = random.Random(seed); c.save(); c.translate(x, y); c.rotate(r.uniform(-.1, .1) if dreh is None else dreh); c.scale(s, s); c.translate(-531, -545)
    A, B, D = (352, 290), (328, 792), (812, 552)
    c.set_line_join(C.LINE_JOIN_ROUND); c.set_line_width(112); c.set_source_rgb(*TINTE); c.move_to(*A); c.line_to(*B); c.line_to(*D); c.close_path(); c.stroke()
    c.move_to(*A); c.line_to(*B); c.line_to(*D); c.close_path(); c.set_source_rgb(*farbe); c.fill()
    for p, q in ((A, B), (A, D), (B, D)):
        m = [(p[0]*(1-k)+q[0]*k+r.uniform(-9, 9), p[1]*(1-k)+q[1]*k+r.uniform(-9, 9)) for k in (.34, .67)]
        pinsel(c, r, [p, *m, q], 50, farbe, [.95, 1.1, .95, 1.05, .9], 3, .14)
    c.set_line_cap(C.LINE_CAP_ROUND)
    for n, (ex, ey, ew, eh) in enumerate(((436, 478, 44, 56), (568, 498, 39, 49))):
        zu = laune == 'zu' or (laune == 'schiel' and n == 0)
        if laune == 'lachen':
            c.set_source_rgb(*TINTE); c.set_line_width(20); c.move_to(ex-36, ey+16); c.curve_to(ex-22, ey-32, ex+22, ey-32, ex+36, ey+14); c.stroke(); continue
        if zu:
            d = 1 if n == 0 else -1; c.set_source_rgb(*TINTE); c.set_line_width(20); c.move_to(ex-30*d, ey-22); c.line_to(ex+24*d, ey); c.line_to(ex-30*d, ey+22); c.stroke(); continue
        if laune == 'schock': ew *= 1.15; eh *= 1.18
        if laune == 'genervt': eh *= .62
        c.set_source_rgb(*(v*licht for v in WEISS))
        for i in range(14):
            a = i*math.pi/7; p = (ex+ew*math.cos(a)*r.uniform(.96, 1.04), ey+eh*math.sin(a)*r.uniform(.96, 1.04)); c.line_to(*p) if i else c.move_to(*p)
        c.close_path(); c.fill(); c.set_source_rgb(*TINTE); c.save(); bx, by = blick or ((10 if laune == 'schiel' else 0), (-8 if laune == 'genervt' else 0)); c.translate(ex+bx, ey+by); c.scale(18, 21); c.arc(0, 0, 1, 0, 7); c.restore(); c.fill()
        if laune == 'genervt': c.set_line_width(20); c.move_to(ex-ew*1.1, ey-eh*.95); c.line_to(ex+ew*1.1, ey-eh*.95); c.stroke()
    c.set_source_rgb(*TINTE)
    if laune == 'schock': c.save(); c.translate(492, 650); c.scale(40, 50); c.arc(0, 0, 1, 0, 7); c.restore(); c.fill()
    elif laune == 'lachen': c.move_to(440, 618); c.curve_to(446, 716, 548, 706, 562, 604); c.close_path(); c.set_line_width(12); c.fill_preserve(); c.stroke()
    elif laune == 'genervt': c.set_line_width(20); c.move_to(452, 656); c.line_to(540, 640); c.stroke()
    else: c.set_line_width(19); c.move_to(446, 650); c.curve_to(464, 632, 478, 668, 494, 648); c.curve_to(508, 632, 522, 664, 540, 644); c.stroke()
    c.restore()


def bild_laden(pfad, zeit):
    if os.path.splitext(pfad)[1].lower() in ('.mp4', '.mov', '.mkv', '.webm', '.m4v', '.avi'):
        with tempfile.TemporaryDirectory() as d:
            z = os.path.join(d, 'f.png'); subprocess.run(['ffmpeg', '-y', '-v', 'error', '-ss', str(zeit), '-i', pfad, '-frames:v', '1', z], check=True)
            if not os.path.exists(z): sys.exit(f'Kein Bild bei Sekunde {zeit}: Das Video ist wohl kuerzer.')
            return Image.open(z).convert('RGB')
    return ImageOps.exif_transpose(Image.open(pfad)).convert('RGB')


def hintergrund(im, fokus):
    """Hochkant: formatfuellend. Quer (Twitch): scharfer Ausschnitt unten, unscharf drumherum."""
    if im.width/im.height < .8:
        k = max(W/im.width, H/im.height); g = im.resize((round(im.width*k), round(im.height*k)), Image.LANCZOS)
        ox = round((g.width-W)*fokus); oy = (g.height-H)//2
        return g.crop((ox, oy, ox+W, oy+H)), lambda x, y: (x*g.width-ox, y*g.height-oy), g.width
    u = ImageOps.fit(im, (W//8, H//8), centering=(fokus, .5)).filter(ImageFilter.GaussianBlur(6)).resize((W, H), Image.BICUBIC); u = Image.blend(u, Image.new('RGB', u.size, (10, 10, 13)), .45)
    ph, y0 = 940, 700; k = max(ph/im.height, W/im.width); g = im.resize((round(im.width*k), round(im.height*k)), Image.LANCZOS); ox = round((g.width-W)*fokus); oy = (g.height-ph)//2
    m = Image.new('L', (W, ph), 255)
    for y in range(70):
        m.paste(round(255*y/70), (0, y, W, y+1)); m.paste(round(255*y/70), (0, ph-1-y, W, ph-y))
    u.paste(g.crop((ox, oy, ox+W, oy+ph)), (0, y0), m)
    return u, lambda x, y: (x*g.width-ox, y*g.height-oy+y0), g.width


def cover(a):
    r = random.Random(a.seed); s = C.ImageSurface(C.FORMAT_ARGB32, W, H); c = C.Context(s); lage = None
    if a.bild: grund, lage, gw = hintergrund(bild_laden(a.bild, a.zeit), a.fokus)
    else: grund = Image.new('RGB', (W, H), (14, 14, 15)); lage = lambda x, y: (x*W, y*H); gw = W
    z = [sauber(t) for t in a.text.split('|')] if '|' in a.text else umbrechen(sauber(a.text)); z = [t for t in z if t]
    if not z: sys.exit('Kein lesbarer Text uebrig.')
    # Schrift: jede Zeile auf Breite ziehen, aber nie hoeher als die Grenze
    grenze = {1: 300, 2: 235, 3: 180}.get(len(z), 140); y = 285; text = []
    for t in z:
        g = min(800/textmass(t), grenze)
        if text and any(q in t for q in 'ÄÖÜ'): y += g*.2   # Platz fuer Umlaut-Punkte
        br = max(12, min(34, g*.165)); y += g*1.02; text += zeile(r, t, 95, y, g, br); y += 62
    unten = y-30
    # dunkler Verlauf hinter der Schrift
    v = C.LinearGradient(0, 0, 0, unten+150); v.add_color_stop_rgba(0, 0, 0, 0, .72); v.add_color_stop_rgba(.75, 0, 0, 0, .5); v.add_color_stop_rgba(1, 0, 0, 0, 0); c.set_source(v); c.paint()
    malen(c, r, text)
    links = True   # Name links, Figur rechts
    if a.kreis:
        kx, ky, kr = (float(q) for q in a.kreis.split(',')); x, y = lage(kx, ky); R = max(70, kr*gw)
        if not (0 < x < W and 0 < y < H): sys.exit(f'Der Kreis liegt ausserhalb des Ausschnitts (x={x:.0f}, y={y:.0f}). --fokus anpassen.')
        if y-R < unten: print(f'Hinweis: Kreis (oben {y-R:.0f}) ueberlappt die Schrift (unten {unten:.0f}).', file=sys.stderr)
        p = []
        for i in range(37):
            q = -2.25+i/36*2*math.pi*1.14; f = (1.03-.085*i/36); p.append((x+R*f*(1+.035*math.sin(2*q+.6))*math.cos(q)+r.uniform(-3, 3), y+R*f*(1+.03*math.sin(2*q+2))*math.sin(q)+r.uniform(-3, 3)))
        malen(c, r, [(p, max(16, min(30, R*.13)), ROT, [1.15, .95, .75, .9, 1.1, .9, .75, .9, .6])], False, 14)
        if a.pfeil:
            d = -1 if x > W/2 else 1; T = (x+d*(R+34), y-6); S = (min(W-90, max(90, T[0]+d*250)), y+150 if y+150 < 1500 else y-150); w = math.atan2((T[1]-S[1])*.35, -d)
            pk = lambda q, l: (T[0]-l*math.cos(w+q), T[1]-l*math.sin(w+q))
            malen(c, r, [([S, (S[0]-d*30, (S[1]+T[1])/2+20), (T[0]+d*110, T[1]+(24 if S[1] > T[1] else -24)), T], 19, ROT, [1, 1.1, .9, 1]), ([pk(.62, 78), pk(.62, 36), pk(.5, 5), pk(-.5, 5), pk(-.62, 36), pk(-.62, 80)], 19, ROT, [1, .95, 1.1, .95, 1])], False, 14)
        links = not (x < W/2 and y+R > 1430)
    if a.figur != 'keine':
        figur(c, 850 if links else 235, 1490, .56, ROT if a.figur == 'rot' else TUERKIS, a.laune, a.seed+5)
    if a.streamer:
        n = sauber(a.streamer); g = min((545 if a.figur != 'keine' else 860)/textmass(n), 92); br = max(9, g*.17); x = 95 if links else W-95-textmass(n)*g
        nz = zeile(r, n, x, 1610, g, br, WEISS, -.02); malen(c, r, nz, True, 18)
    s.flush(); o = Image.frombuffer('RGBA', (W, H), bytes(s.get_data()), 'raw', 'BGRa', 0, 1)
    if a.nur_overlay: o.save(a.out)
    else: grund = grund.convert('RGBA'); grund.alpha_composite(o.convert('RGBA')); grund.convert('RGB').save(a.out, quality=94)
    print('Fertig:', a.out)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description='TikTok-Cover im gemalten Marker-Look')
    p.add_argument('--text', required=True, help='2-5 Woerter; | erzwingt einen Zeilenumbruch')
    p.add_argument('--bild', help='Screenshot oder Video'); p.add_argument('--zeit', type=float, default=0, help='Sekunde im Video')
    p.add_argument('--streamer', default=''); p.add_argument('--fokus', type=float, default=.5, help='waagerechter Ausschnitt, 0 links bis 1 rechts')
    p.add_argument('--kreis', help='x,y,r als Anteil vom Originalbild, z. B. 0.62,0.48,0.09'); p.add_argument('--pfeil', action=argparse.BooleanOptionalAction, default=True)
    p.add_argument('--figur', choices=('tuerkis', 'rot', 'keine'), default='tuerkis'); p.add_argument('--laune', choices=('schock', 'lachen', 'schiel', 'zu', 'genervt'), default='schock')
    p.add_argument('--seed', type=int, default=3, help='andere Zahl = neu gemalt'); p.add_argument('--nur-overlay', action='store_true', help='transparentes PNG ohne Bild'); p.add_argument('--out', default='cover.png')
    cover(p.parse_args())
