#!/usr/bin/env python3
"""clip_untertitel.py - gemalte Untertitel, bei denen das gerade gesprochene Wort hervorgehoben ist.

  python3 clip_untertitel.py --video clip.mp4 --worte worte.json --out fertig.mp4
  python3 clip_untertitel.py --video clip.mp4 --out fertig.mp4        (erkennt den Text selbst, braucht: pip install faster-whisper)

--worte nimmt: [{"word":"hallo","start":0.1,"end":0.4}, ...], eine Whisper-JSON mit Wortzeiten oder eine .srt.
Endet --out auf .mov, kommt nur der Untertitel als transparentes Video heraus.

Zusatz fuer hype-tiktok (sonst unveraendert): --bild BxH --dauer S [--fps N] statt --video (kein Video noetig),
--band schreibt in die .mov nur den 520 px hohen Streifen (ohne Rand), das Auflegen macht dann der eigene Render.
--ein-happen laesst alle Woerter zusammen stehen und hebt alle zugleich hervor (fuer den Hook am Anfang).
"""
import argparse, json, math, os, random, re, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from marker_stil import *
try: import cairocffi as C
except (ImportError, OSError): import cairo as C   # Windows: pip install pycairo


def info(v):
    d = json.loads(subprocess.run(['ffprobe', '-v', 'error', '-show_entries', 'stream=codec_type,width,height,r_frame_rate:stream_side_data=rotation:format=duration', '-of', 'json', v], capture_output=True, check=True).stdout)
    s = next(x for x in d['streams'] if x['codec_type'] == 'video'); a, b = s['r_frame_rate'].split('/'); w, h = s['width'], s['height']
    if any(abs(int(x.get('rotation', 0))) in (90, 270) for x in s.get('side_data_list', [])): w, h = h, w
    return w, h, float(d['format']['duration']), float(a)/float(b)


def worte_laden(pfad):
    if pfad.lower().endswith('.srt'):
        sek = lambda t: sum(float(x.replace(',', '.'))*f for x, f in zip(t.split(':'), (3600, 60, 1))); o = []
        for b in re.split(r'\n\s*\n', open(pfad, encoding='utf-8-sig').read().replace('\r', '')):
            z = b.strip().split('\n'); i = next((k for k, x in enumerate(z) if '-->' in x), None)
            if i is None: continue
            a, e = (sek(x.strip().split(' ')[0]) for x in z[i].split('-->')); w = re.sub('<[^>]+>', '', ' '.join(z[i+1:])).split(); n = sum(len(x)+2 for x in w); t = a
            for x in w: d = (e-a)*(len(x)+2)/n; o.append((x, t, t+d, None)); t += d   # .srt hat keine Wortzeiten: nach Laenge geschaetzt
        return o
    d = json.load(open(pfad, encoding='utf-8'))
    if isinstance(d, dict): d = d.get('words') or [w for s in d.get('segments', []) for w in s.get('words', [])]
    # Zusatz: optionales Feld "farbe" (rot/tuerkis) je Wort = anderer Sprecher, sonst gilt --farbe
    return [((w.get('word') or w.get('text') or '').strip(), float(w['start']), float(w['end']), w.get('farbe') if w.get('farbe') in ('rot', 'tuerkis') else None) for w in d if 'start' in w and 'end' in w]


def erkennen(video, sprache, modell):
    try: from faster_whisper import WhisperModel
    except ImportError: sys.exit('Ohne --worte brauche ich die Spracherkennung: pip install faster-whisper')
    seg, _ = WhisperModel(modell, device='auto', compute_type='auto').transcribe(video, language=sprache, word_timestamps=True, vad_filter=True)
    o = [(w.word.strip(), w.start, w.end) for s in seg for w in s.words]
    json.dump([dict(word=a, start=b, end=c) for a, b, c in o], open(os.path.splitext(video)[0]+'.worte.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
    return [(a, b, c, None) for a, b, c in o]


def gruppen(ws, maxw, ein=False):
    """Kurze Happen: hoechstens maxw Woerter, neuer Happen bei Pause, Satzende oder Ueberlaenge."""
    g = [[]]
    for t, a, e, fb in ws:
        s = sauber(t).rstrip('.,:-') or sauber(t)
        if not s: continue
        v = g[-1]
        if v and not ein and (len(v) >= maxw or a-v[-1][2] > .55 or v[-1][3] or v[-1][4] != fb or textmass(' '.join(x[0] for x in v)+' '+s) > 13): g.append([]); v = g[-1]   # neuer Happen auch bei Sprecherwechsel
        v.append((s, a, max(e, a+.06), t.rstrip()[-1:] in '.!?', fb))
    return [x for x in g if x]


class Maler:
    def __init__(self, a, cw): self.a, self.cw, self.cache = a, cw, {}
    def satz(self, g):
        """Zeilenumbruch und Groesse: [(wort, x, y, s)] in Bandkoordinaten"""
        t = [x[0] for x in g]; platz = self.a.breite*self.cw; gr = self.a.groesse; best = None
        for k in range(0, len(t)):
            z = [t[:k], t[k:]] if k else [t]; m = [sum(textmass(w) for w in q)+.74*(len(q)-1) for q in z]; s = min(gr, platz/max(m))
            wert = s*(1 if k == 0 else .80)-abs(m[0]-m[-1])*1.5
            if best is None or wert > best[0]: best = (wert, z, m, s)
        _, z, m, s = best; o = []; y = 260-(len(z)-2)*s*.75
        for q, l in zip(z, m):
            x = self.a.mitte*self.cw-l*s/2
            for w in q: o.append((w, x, y, s)); x += (textmass(w)+.74)*s
            y += s*1.55
        return o
    def bild(self, gi, g, akt, boil, pop):
        k = (gi, akt, boil, pop)
        if k in self.cache: return self.cache[k]
        if len(self.cache) > 40: self.cache.clear()
        sf = C.ImageSurface(C.FORMAT_ARGB32, self.cw, 520); c = C.Context(sf); lay = self.satz(g); aks = list(range(len(lay))) if self.a.ein_happen else ([akt] if akt is not None else []); n0 = [i for i in range(len(lay)) if i not in aks]   # Zusatz: --ein-happen hebt alle Woerter zugleich hervor
        farbe = g[0][4] or self.a.farbe; fa = ROT if farbe == 'rot' else TUERKIS
        def dreh(i, x, y, s, ln):
            f = 1.16 if pop else 1.0 if self.a.ein_happen else 1.07; c.translate(x+ln/2, y-s/2); c.rotate(-.03 if i % 2 else .025); c.scale(f, f); c.translate(-x-ln/2, -y+s/2)
        for akt in aks:   # Markerbalken ganz unten, damit er keine Nachbarwoerter verdeckt
            w, x, y, s = lay[akt]; ln = textmass(w)*s; rr = random.Random(gi*7+akt+boil*977); hw = s*1.44; c.save(); dreh(akt, x, y, s, ln)
            q = [(x-s*.16, y-s*.44), (x+ln*.35, y-s*.52), (x+ln*.7, y-s*.50), (x+ln+s*.12, y-s*.57)]
            pinsel(c, rr, q, hw*.98, fa, [.95, 1.05, .98, .92], 3, .10); pinsel(c, rr, q, hw*.7, fa, [1, 1, 1, 1], 2, 0); c.restore()
        for i in n0+aks:
            w, x, y, s = lay[i]; ln = textmass(w)*s; c.save()
            if i in aks: dreh(i, x, y, s, ln)
            z = zeile(random.Random(gi*101+i), w, x, y, s, max(8, s*.17), TINTE if i in aks and farbe == 'tuerkis' else WEISS, -.02); m = random.Random(gi*31+i*7+boil*131)
            if i not in aks: rand(c, z, s*.17)
            for p, b, f, d in z: pinsel(c, m, p, b*1.22, f, d, 1.5, .12)
            c.restore()
        sf.flush(); self.cache[k] = bytes(sf.get_data()); return self.cache[k]


def main():
    p = argparse.ArgumentParser(description='Gemalte Wort-fuer-Wort-Untertitel'); p.add_argument('--video'); p.add_argument('--bild', help='BxH statt --video'); p.add_argument('--dauer', type=float); p.add_argument('--fps', type=float, default=30); p.add_argument('--band', action='store_true', help='.mov nur als Streifen'); p.add_argument('--worte'); p.add_argument('--out', default='untertitel.mp4')
    p.add_argument('--farbe', choices=('rot', 'tuerkis'), default='rot'); p.add_argument('--hoehe', type=float, default=.60, help='senkrechte Mitte, 0 oben bis 1 unten'); p.add_argument('--mitte', type=float, default=.47); p.add_argument('--breite', type=float, default=.76)
    p.add_argument('--groesse', type=float, default=104); p.add_argument('--max-worte', type=int, default=4); p.add_argument('--versatz', type=float, default=0, help='Sekunden, falls Text zu frueh oder spaet kommt'); p.add_argument('--sprache', default='de'); p.add_argument('--modell', default='small')
    p.add_argument('--ein-happen', action='store_true', help='Zusatz: alle Woerter bleiben zusammen stehen (Hook)')
    a = p.parse_args()
    if a.bild and a.dauer: w, h = (int(x) for x in a.bild.split('x')); dauer, fps = a.dauer, a.fps
    elif a.video: w, h, dauer, fps = info(a.video)
    else: sys.exit('--video oder --bild mit --dauer angeben.')
    fps = min(60, fps); cw = 1080 if h >= w else 1920
    ws = worte_laden(a.worte) if a.worte else erkennen(a.video, a.sprache, a.modell); ws = [(t, s+a.versatz, e+a.versatz, fb) for t, s, e, fb in ws]; gs = gruppen(ws, a.max_worte, a.ein_happen)
    if not gs: sys.exit('Keine Woerter gefunden.')
    m = Maler(a, cw); leer = bytes(cw*520*4); k = w/cw; y0 = round(a.hoehe*h-250*k); bh = round(520*k/2)*2
    roh = ['-f', 'rawvideo', '-pix_fmt', 'bgra', '-s', f'{cw}x520', '-r', f'{fps:.5f}', '-i', '-']; lage = f'format=gbrap,unpremultiply=inplace=1,scale={w}:{bh}'
    if a.band and a.out.lower().endswith('.mov'): cmd = ['ffmpeg', '-y', '-v', 'error', *roh, '-vf', lage, '-c:v', 'qtrle', '-pix_fmt', 'argb', a.out]   # verlustfrei und viel schneller als ProRes
    elif a.out.lower().endswith('.mov'): cmd = ['ffmpeg', '-y', '-v', 'error', *roh, '-vf', f'{lage},pad={w}:{h}:0:{y0}:color=black@0,format=yuva444p10le', '-c:v', 'prores_ks', '-profile:v', '4444', '-alpha_bits', '8', a.out]
    else: cmd = ['ffmpeg', '-y', '-v', 'error', '-i', a.video, *roh, '-filter_complex', f'[1]{lage}[u];[0][u]overlay=0:{y0}:eof_action=pass,format=yuv420p[v]', '-map', '[v]', '-map', '0:a?', '-c:v', 'libx264', '-crf', '17', '-preset', 'veryfast', '-c:a', 'copy', '-movflags', '+faststart', a.out]
    ff = subprocess.Popen(cmd, stdin=subprocess.PIPE); gi = 0
    for f in range(math.ceil(dauer*fps)):
        t = f/fps
        while gi+1 < len(gs) and t >= gs[gi+1][0][1]-.02: gi += 1
        g = gs[gi]
        if t < g[0][1]-.02 or t > g[-1][2]+.35: ff.stdin.write(leer); continue
        i = max(j for j, x in enumerate(g) if j == 0 or t >= x[1]-.02)
        ff.stdin.write(m.bild(gi, g, i, int(t*7.5) % 3, t-g[i][1] < .08))
    ff.stdin.close()
    if ff.wait(): sys.exit('ffmpeg ist gescheitert.')
    print(f'Fertig: {a.out} ({len(gs)} Happen, {sum(map(len, gs))} Woerter)')


if __name__ == '__main__': main()
