#!/usr/bin/env bash
# End-to-End-Test Untertitel/Zensur (UT=1: Stream hat eigene Untertitel → unsere weg, Piep bleibt).
# HELFER=1: PC-Helfer (helfer/, vorher dort cargo build) rechnet Whisper und Video; HELFER=weg: Helfer stirbt vorher → Server rendert selbst, aber ohne Untertitel/Piep (die gibt es nur über den Helfer).
# Grundlage wie e2e-bild: Twitch-Stub → Fake-Claude (Haiku/Sonnet, Sonnet antwortet mit "bild" im Modellformat)
# → Standbild → Vorschau-JPEG → Upload im Browser-Modus gegen stub-studio (Nur ich).
# SPOILER=1: Sonnet meldet "spoiler" → assets/intro-spoiler.mp4 steht vor dem Clip (Bild /tmp/e2e-spoiler.jpg).
# WECHSEL=1: 10-s-Clip, Sonnet plant „erst nur Cam, ab 6 s geteilt“ → gekürzt auf 1,5–10 s, Bilder bei 1,2/4/4,8/6,5 s (/tmp/e2e-ut-*-4.0s.jpg …).
# NVIDIA=gut|ohne_zeiten|limit: Untertitel über den Riva-Nachbau (scripts/test/stub-riva.py, braucht pip nvidia-riva-client);
#   gut → piept auch ohne Helfer, ohne_zeiten/limit → Rückfall PC-Helfer (mit HELFER=1). Schlüssel darf nirgends auftauchen.
# MARKER=1: gemalte Marker-Untertitel (scripts/marker, braucht pip pillow cairocffi + libcairo2) statt ASS; ohne = klassisch.
# GROQ=gut|ohne_zeiten|limit: dasselbe über den Groq-Nachbau (scripts/test/stub-groq.py); mit Groq-Schlüssel wird NVIDIA nie gefragt, Rückfall ist nur der PC-Helfer.
# SPRECHER=1: zwei Sprecher (Nachbau) → Untertitel in zwei Farben, Log „2 Sprecher erkannt“ (Bilder /tmp/e2e-sprecher-*.jpg).
# Voraussetzung: cargo build, node + playwright in /opt/tiktok-web, ffmpeg, python3.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
# SPRECHER=1: Nachbau der Sprecher-Erkennung – ab 1,55 s redet jemand anderes (länger, also der Hauptsprecher) → „Das fuck“ in der zweiten Farbe
printf '%s\n' 'echo "[{\"von\":0.0,\"bis\":1.55,\"sprecher\":0},{\"von\":1.55,\"bis\":4.0,\"sprecher\":1}]"' > "$T/sprecher.sh"
mkdir -p "$T/data"
# WECHSEL=1: 6,5–10 s ist alles außer der Facecam schwarz (automatischer Ausschnitt + Wechsel in einem Graphen)
SCHWARZ=$([ "${WECHSEL:-0}" = 1 ] && echo "-vf drawbox=x=422:y=0:w=1498:h=1080:color=black:t=fill:enable='between(t,6.5,10)',drawbox=x=0:y=324:w=422:h=756:color=black:t=fill:enable='between(t,6.5,10)'")
ffmpeg -loglevel error -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi -i sine=frequency=440 -t $([ "${WECHSEL:-0}" = 1 ] && echo 10 || echo 4) $SCHWARZ -shortest -c:v libx264 -c:a aac "$T/sample.mp4"
cat > "$T/ytdlp" <<EOF
#!/bin/sh
while [ \$# -gt 0 ]; do [ "\$1" = "-o" ] && { cp "$T/sample.mp4" "\$2"; exit 0; }; shift; done
exit 1
EOF
# Fake-Claude: Haiku (Vorfilter) bzw. Sonnet (Antwort mit Bildaufteilung in Prozent, wie vom Prompt verlangt)
cat > "$T/claude" <<'EOF'
#!/usr/bin/env python3
import json, sys
a = sys.argv
if a[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True})); sys.exit(0)
model = a[a.index("--model") + 1]; prompt = sys.stdin.read()
if "Hochformat" not in prompt and model != "sonnet":
    r = {"clips": [{"id": "BildClip1", "interessant": True, "score": 8, "grund": "Vorfilter ok"}]}
else:
    assert "Hochformat" in prompt and '"bild"' in prompt, "Prompt ohne Bild-Teil"
    r = {"interessant": True, "score": 9, "grund": "Sturz im Spiel", "tiktok_idee": "Er fällt. Schon wieder 💀 #xqc",
         "nacktheit": False, "mehr_sehen": False,
         "bild": {"layout": "geteilt", "x": 60, "y": 50, "zoom": 1, "cam": {"x": 0, "y": 0, "b": 22, "h": 30},
                  "text": "Er fällt 🔥 schon wieder #fyp", "plan": "Facecam oben, Sturz darunter", "untertitel_im_bild": __UT__, "spoiler": __SPOILER__, "spoiler_werk": "Testserie", "hook": "Wie bekommt man so {Angst}? 💀",
                  "cover": {"text": "Was war $(das) denn? 💀", "zeit_s": 2, "x": 60, "laune": "lachen"}}}
    if __ZENSUR__:
        # Rechteck im Original (Spielbild) + Müll, der wegfallen muss
        r["bild"]["zensur"] = [{"x": 50, "y": 40, "b": 20, "h": 20}, {"x": "a'];movie=/etc/passwd", "y": 1, "b": 1, "h": 1}]
    if __WECHSEL__:
        r["bild"]["layout"] = "cam"
        r["bild"]["wechsel"] = [{"ab_s": 6, "layout": "geteilt", "x": 60}, {"ab_s": "kaputt", "layout": "ganz"}]
        r["kuerzen"] = {"von_s": 1.5, "bis_s": 10}
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": json.dumps(r)}))
EOF
# Twitch-Stub: Token, Nutzer, ein frischer Clip
cat > "$T/twitch.py" <<'EOF'
import json, time
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, v):
        b = json.dumps(v).encode(); self.send_response(200); self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self): self.send({"access_token": "t", "expires_in": 3600})
    def do_GET(self):
        if self.path.startswith("/users"): return self.send({"data": [{"id": "42"}]})
        if self.path.startswith("/games"): return self.send({"data": []})
        now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 5))
        self.send({"data": [{"id": "BildClip1", "url": "https://clips.twitch.tv/BildClip1", "broadcaster_name": "xQc", "title": "LMAOOO",
                             "view_count": 3, "created_at": now, "thumbnail_url": "", "duration": __DAUER__}], "pagination": {}})
HTTPServer(("127.0.0.1", 9922), H).serve_forever()
EOF
sed -i "s/__ZENSUR__/$([ "${ZENSUR:-0}" = 1 ] && echo True || echo False)/" "$T/claude"
sed -i "s/__SPOILER__/$([ "${SPOILER:-0}" = 1 ] && echo True || echo False)/" "$T/claude"
# Spoiler-Warnung liegt immer bereit – davor kommt sie nur, wenn Sonnet "spoiler": true meldet (SPOILER=1)
export SPOILER_FILE="$(cd "$(dirname "$0")/../.." && pwd)/assets/intro-spoiler.mp4"
sed -i "s/__WECHSEL__/$([ "${WECHSEL:-0}" = 1 ] && echo True || echo False)/" "$T/claude"
sed -i "s/__DAUER__/$([ "${WECHSEL:-0}" = 1 ] && echo 10.0 || echo 4.0)/" "$T/twitch.py"
sed -i "s/__UT__/$([ "${UT:-0}" = 1 ] && echo True || echo False)/" "$T/claude"
# Fake-Whisper: schreibt eine Wort-SRT mit Schimpfwort bei 1,0–1,5 s
cat > "$T/whisper" <<'EOW'
#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = "-of" ] && of=$2; shift; done
printf '1\n00:00:00,200 --> 00:00:00,800\n Das\n\n2\n00:00:01,000 --> 00:00:01,500\n fuck\n\n3\n00:00:01,600 --> 00:00:02,200\n Alter\n' > "$of.srt"
EOW
touch "$T/model.bin"
chmod +x "$T/ytdlp" "$T/claude" "$T/whisper"
python3 "$T/twitch.py" & TP=$!
NVIDIA=${NVIDIA:-0}
NVKEY=nvapi-test-0123456789abcdef
[ "$NVIDIA" != 0 ] && { STUB_RIVA=$NVIDIA python3 "$ROOT/scripts/test/stub-riva.py" > "$T/riva.log" 2>&1 & RP=$!; }
GROQ=${GROQ:-0}
GQKEY=gsk_test0123456789abcdefgh
[ "$GROQ" != 0 ] && { STUB_GROQ=$GROQ python3 "$ROOT/scripts/test/stub-groq.py" > "$T/groq.log" 2>&1 & GP=$!; }
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SP=$!
export APP_PASSWORD= DATA_DIR="$T/data" PORT=18081 YTDLP_BIN="$T/ytdlp" CLAUDE_BIN="$T/claude" STAGE2_MODEL=sonnet STAGE1_MODEL=haiku \
  TWITCH_CLIENT_ID=x TWITCH_CLIENT_SECRET=y TWITCH_API_URL=http://127.0.0.1:9922 TWITCH_AUTH_URL=http://127.0.0.1:9922/token \
  GROQ_API_URL=http://127.0.0.1:9933 \
  SPRECHER_CMD="$([ "${SPRECHER:-0}" = 1 ] && echo "sh $T/sprecher.sh")" \
  COVER_CMD="$([ "${MARKER:-0}" = 1 ] && echo "python3 -I $ROOT/scripts/marker/marker_stil.py")" \
  MARKER_CMD="$([ "${MARKER:-0}" = 1 ] && echo "python3 -I $ROOT/scripts/marker/clip_untertitel.py")" \
  NVIDIA_ASR_CMD="env NVIDIA_ASR_SERVER=127.0.0.1:50077 NVIDIA_ASR_SSL=0 python3 $ROOT/scripts/nvidia-asr.py" \
  TWITCH_CHANNELS=xqc WHISPER_BIN="$T/whisper" WHISPER_MODEL="$T/model.bin" \
  TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 TT_HEADLESS=1 node /opt/tiktok-web/tiktok-web.mjs"
sleep 1
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18081/api
fail=0
HELFER=${HELFER:-0}
if [ "$HELFER" != 0 ]; then
  TOKEN=$(curl -s $A/helfer | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
  mkdir -p "$T/helfer"
  HELFER_ORDNER="$T/helfer" HELFER_SERVER=http://127.0.0.1:18081 HELFER_TOKEN=$TOKEN HELFER_FFMPEG=ffmpeg HELFER_WHISPER="$T/whisper" \
    HELFER_MODELL="$T/model.bin" HELFER_ENCODER=libx264 "$ROOT/helfer/target/debug/hype-helfer" > "$T/helfer.log" 2>&1 & HP=$!
  sleep 2
  curl -s $A/helfer | python3 -c 'import json,sys; d=json.load(sys.stdin); print("Helfer online:", d["online"], d["info"]); assert d["online"]' || fail=1
  # falscher Schlüssel → 401
  [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'authorization: Bearer falsch' $A/helfer/auftrag)" = 401 ] || { echo "falscher Schlüssel angenommen"; fail=1; }
  [ "$HELFER" = weg ] && kill -9 $HP
fi
if [ "$NVIDIA" != 0 ]; then
  # falscher Schlüssel → Probe scheitert, nichts gespeichert; richtiger → gespeichert, GET verrät ihn nie
  c=$(curl -s -o "$T/nv.json" -w '%{http_code}' -XPOST $A/nvidia -H 'content-type: application/json' -d '{"key":"nvapi-falsch-0123456789abcdef","sprache":"de"}')
  echo "falscher Schlüssel: $c $(cat "$T/nv.json")"
  [ "$c" = 502 ] && [ ! -e "$T/data/nvidia.json" ] || { echo "falscher Schlüssel angenommen"; fail=1; }
  curl -s -XPOST $A/nvidia -H 'content-type: application/json' -d "{\"key\":\"$NVKEY\",\"sprache\":\"de\"}" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("NVIDIA:", d); assert d["gesetzt"] and d["sprache"] == "de"' || fail=1
  [ "$(stat -c %a "$T/data/nvidia.json")" = 600 ] || { echo "nvidia.json nicht 0600"; fail=1; }
fi
if [ "$GROQ" != 0 ]; then
  c=$(curl -s -o "$T/gq.json" -w '%{http_code}' -XPOST $A/groq -H 'content-type: application/json' -d '{"key":"gsk_falsch0123456789abcdefgh","sprache":"de"}')
  echo "falscher Groq-Schlüssel: $c $(cat "$T/gq.json")"
  [ "$c" = 502 ] && [ ! -e "$T/data/groq.json" ] || { echo "falscher Groq-Schlüssel angenommen"; fail=1; }
  curl -s -XPOST $A/groq -H 'content-type: application/json' -d "{\"key\":\"$GQKEY\",\"sprache\":\"de\"}" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("Groq:", d); assert d["gesetzt"] and d["sprache"] == "de"' || fail=1
  [ "$(stat -c %a "$T/data/groq.json")" = 600 ] || { echo "groq.json nicht 0600"; fail=1; }
fi
curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut"}' >/dev/null
curl -s -XPUT $A/settings -H 'content-type: application/json' -d "{\"tiktok_privat\":true,\"thumbnail\":true,\"helfer_whisper\":$([ "$GROQ" = 0 ] && echo true || echo false)}" >/dev/null
# erster Poll legt „ab jetzt“ fest, der zweite findet den (5 s in der Zukunft datierten) Clip
curl -s -XPOST $A/poll >/dev/null; sleep 3; curl -s -XPOST $A/poll >/dev/null
for i in $(seq 1 30); do
  n=$(curl -s $A/state | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["hits"]))'); [ "$n" -gt 0 ] && break; sleep 1
done
curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print("last_error:", d["last_error"], "| recent:", [(r["clip"]["id"], (r.get("stage2") or r.get("stage1") or {}).get("grund")) for r in d["recent"]])'
UT=${UT:-0}
curl -s -XPOST $A/hits/BildClip1/preview/video >/dev/null
for i in $(seq 1 200); do vs=$(curl -s $A/hits/BildClip1/preview/video); case "$vs" in *fertig*|*fehler*) break;; esac; sleep 1; done
echo "$vs"
V=$(ls "$T"/data/work/vorschau/*.mp4 | head -1); cp "$V" /tmp/e2e-ut-$UT.mp4
# Thumbnail im Marker-Look: entsteht beim Rendern (nur mit Skript), 1080×1920, über die API abrufbar
CID=$(basename "$V" .mp4); rm -f /tmp/e2e-cover.jpg
CS=$(curl -s -o /tmp/e2e-cover.jpg -w '%{http_code}' "$A/hits/$CID/cover")
if [ "${MARKER:-0}" = 1 ]; then
  CG=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 /tmp/e2e-cover.jpg 2>/dev/null)
  echo "Thumbnail: HTTP $CS, $CG"; [ "$CS" = 200 ] && [ "$CG" = "1080,1920" ] || { echo "Thumbnail fehlt"; fail=1; }
  # Thumbnail ist das allererste Bild des Videos (Bild 0 ≈ Cover), kurz danach (Bild 6) läuft der Clip
  ffmpeg -loglevel error -y -i "$V" -vf "select='eq(n,0)+eq(n,6)',scale=270:-1,tile=2x1" -frames:v 1 /tmp/e2e-cover-start.jpg
  klein() { ffmpeg -loglevel error -y -i "$1" -vf "select='eq(n,$2)',scale=54:96,format=gray" -frames:v 1 -f rawvideo "$3"; }
  klein /tmp/e2e-cover.jpg 0 "$T/c.raw"; klein "$V" 0 "$T/v0.raw"; klein "$V" 6 "$T/v6.raw"
  python3 - "$T/c.raw" "$T/v0.raw" "$T/v6.raw" <<'PY' || { echo "Thumbnail steht nicht als erstes Bild im Video"; fail=1; }
import sys
c, v0, v6 = (open(p, "rb").read() for p in sys.argv[1:4])
ab = lambda a, b: sum(abs(x - y) for x, y in zip(a, b)) / max(1, len(a))
print(f"erstes Bild: Abstand zum Thumbnail {ab(c, v0):.1f}, Bild 6: {ab(c, v6):.1f}")
sys.exit(0 if len(c) == len(v0) == len(v6) == 54 * 96 and ab(c, v0) < 6 and ab(c, v6) > 12 else 1)
PY
else
  [ "$CS" = 404 ] || { echo "Thumbnail ohne Skript? HTTP $CS"; fail=1; }
fi
# mit Spoiler-Warnung: die alten Prüfungen (Bild/Ton zu festen Zeiten) laufen auf dem Teil dahinter, GANZ bleibt das ganze Video
GANZ="$V"
if [ "${SPOILER:-0}" = 1 ]; then
  ffmpeg -loglevel error -y -ss 1.5 -i "$GANZ" -c:v libx264 -c:a aac "$T/ohne-warnung.mp4"; V="$T/ohne-warnung.mp4"
fi
ffmpeg -loglevel error -y -ss 1.2 -i "$V" -frames:v 1 /tmp/e2e-ut-$UT.jpg
if [ "${ZENSUR:-0}" = 1 ] && [ "${WECHSEL:-0}" != 1 ]; then
  # (mit WECHSEL zeigt das Bild bei 3 s nur die Facecam – die Messstelle passt nur zum Layout „geteilt“)
  # abgedeckter Bereich: im Spiel-Teil (unten) verpixelt = einfarbige Klötzchen (kleinste Spanne hell–dunkel in 10×10 an 4 Stellen ≈ 0),
  # ohne Zensur liegt dort das feine Testmuster; daneben weiter Bild
  ffmpeg -loglevel error -y -ss 3.0 -i "$V" -frames:v 1 /tmp/e2e-zensur.jpg
  mess() { ffmpeg -loglevel error -ss 3.0 -i "$V" -frames:v 1 -vf "crop=10:10:$1:$2,format=gray" -f rawvideo - | python3 -c "import sys; b=sys.stdin.buffer.read(); print($3)"; }
  IN=255; for dx in 0 12 24 36; do S=$(mess $((520+dx)) 1300 'max(b)-min(b)'); [ "$S" -lt "$IN" ] && IN=$S; done
  AUS=$(mess 100 1300 'sum(b)//max(1,len(b))')
  echo "Zensur: kleinste Spanne im Bereich $IN, Helligkeit daneben $AUS"
  [ "$IN" -lt 8 ] && [ "$AUS" -gt 40 ] || { echo "Bereich nicht verpixelt"; fail=1; }
fi
if [ "${SPRECHER:-0}" = 1 ]; then
  for z in 1.2 1.9; do ffmpeg -loglevel error -y -ss $z -i "$V" -frames:v 1 /tmp/e2e-sprecher-$z.jpg; done
  grep -q "2 Sprecher erkannt" "$T/server.log" || { echo "Sprecher nicht erkannt"; fail=1; }
fi
if [ "${MARKER:-0}" = 1 ]; then
  grep -q "Marker-Untertitel" "$T/server.log" && { echo "Marker-Untertitel gescheitert"; grep "Marker-Untertitel" "$T/server.log"; fail=1; }
fi
if [ "${WECHSEL:-0}" = 1 ]; then
  # gekürzt auf 1,5–10 s: Hauptteil 8,5 s, Wechsel bei 4,5 s, schwarz (Ausschnitt) ab 5 s
  for z in 4.0 4.8 6.5; do ffmpeg -loglevel error -y -ss $z -i "$V" -frames:v 1 /tmp/e2e-ut-$UT-${z}s.jpg; done
  curl -s $A/state | python3 -c 'import json,sys; v=json.load(sys.stdin)["hits"][0]["stage2"]; k=v.get("kuerzen"); w=v["bild"].get("wechsel"); print("kuerzen:", k, "wechsel:", w); assert k and w and abs(w[0]["ab_s"]-4.5)<0.01, "Kürzen/Wechsel falsch"' || fail=1
  ffprobe -v error -show_entries format=duration -of csv=p=0 "$V" | python3 -c 'import sys; d=float(sys.stdin.read()); print("Videolänge:", d); assert abs(d-8.5)<0.3, "nicht gekürzt"' || fail=1
fi
# Untertitel/Zensur nur über den PC-Helfer: ohne ihn rechnet der Server kein Whisper → kein Piep
PIEP=$([ "$HELFER" = 1 ] || [ "$GROQ" = gut ] || { [ "$GROQ" = 0 ] && [ "$NVIDIA" = gut ]; } && echo 1 || echo 0)
echo "--- Ton um 1,25 s: Piep erwartet = $PIEP"
PIEP=$PIEP python3 - "$V" <<'PY' || fail=1
import subprocess, sys, struct, math
raw = subprocess.run(["ffmpeg","-loglevel","error","-ss","1.1","-t","0.3","-i",sys.argv[1],"-ac","1","-ar","8000","-f","s16le","-"],capture_output=True).stdout
x = struct.unpack("<%dh" % (len(raw)//2), raw)
def p(f): return abs(sum(v*complex(math.cos(2*math.pi*f*i/8000), -math.sin(2*math.pi*f*i/8000)) for i,v in enumerate(x)))
a, b = p(440), p(1000); print("440 Hz:", int(a), "1000 Hz:", int(b))
import os
assert (b > 5*a) if os.environ["PIEP"] == "1" else (a > 5*b)
PY
if [ "$HELFER" = 1 ]; then
  echo "--- Helfer:"; cat "$T/helfer.log"
  if [ "$GROQ" = gut ] || { [ "$GROQ" = 0 ] && [ "$NVIDIA" = gut ]; }; then
    grep -q "PC-Helfer: Whisper fertig" "$T/server.log" && { echo "Helfer hat Whisper gerechnet, obwohl NVIDIA geht"; fail=1; }
  else
    grep -q "PC-Helfer: Whisper fertig" "$T/server.log" || { echo "Helfer hat kein Whisper gerechnet"; fail=1; }
  fi
  grep -q "PC-Helfer: Render fertig" "$T/server.log" || { echo "Helfer hat nicht gerendert"; fail=1; }
fi
if [ "$HELFER" = weg ]; then
  grep -q "PC-Helfer: .* fertig" "$T/server.log" && { echo "toter Helfer soll nichts liefern"; fail=1; }
  grep -E "PC-Helfer" "$T/server.log" | tail -3
fi
if [ "$HELFER" != 1 ]; then
  grep -q "whisper (Untertitel)" "$T/server.log" && { echo "Server hat selbst Untertitel gerechnet"; fail=1; }
fi
if [ "$NVIDIA" != 0 ]; then
  echo "--- NVIDIA:"; cat "$T/riva.log"; grep -E "NVIDIA" "$T/server.log" | tail -3
  curl -s $A/nvidia | python3 -c 'import json,sys; print("Status:", json.load(sys.stdin))'
  case "$([ "$GROQ" = 0 ] && echo "$NVIDIA")" in
    gut) grep -q "NVIDIA: 3 Wörter" "$T/server.log" || { echo "NVIDIA nicht genutzt"; fail=1; } ;;
    ohne_zeiten) grep -q "keine Wortzeiten" "$T/server.log" || { echo "fehlende Wortzeiten nicht erkannt"; fail=1; } ;;
    limit) curl -s $A/nvidia | python3 -c 'import json,sys; assert json.load(sys.stdin)["pause_s"]' || { echo "keine Pause nach Limit"; fail=1; } ;;
  esac
  for f in "$T/server.log" "$T/helfer.log"; do [ -e "$f" ] && grep -q "$NVKEY" "$f" && { echo "Schlüssel im Log $f"; fail=1; }; done
  for u in state nvidia settings; do curl -s $A/$u | grep -q "$NVKEY" && { echo "Schlüssel in /api/$u"; fail=1; }; done
fi
if [ "$GROQ" != 0 ]; then
  echo "--- Groq:"; cat "$T/groq.log"; grep -E "Groq" "$T/server.log" | tail -3
  curl -s $A/groq | python3 -c 'import json,sys; print("Status:", json.load(sys.stdin))'
  case "$GROQ" in
    gut) grep -q "Groq: 3 Wörter" "$T/server.log" || { echo "Groq nicht genutzt"; fail=1; }
         ;;
    ohne_zeiten) grep -q "Groq liefert keine Wortzeiten" "$T/server.log" || { echo "fehlende Wortzeiten nicht erkannt"; fail=1; } ;;
    limit) curl -s $A/groq | python3 -c 'import json,sys; p=json.load(sys.stdin)["pause_s"]; assert p and 60 < p <= 120, p' || { echo "keine Pause nach Limit"; fail=1; } ;;
  esac
  # Mit Groq-Schlüssel wird NVIDIA nie gefragt, auch nicht bei Limit/fehlenden Wortzeiten
  [ "$NVIDIA" != 0 ] && grep -q "NVIDIA: [0-9]* Wörter" "$T/server.log" && { echo "NVIDIA gefragt, obwohl Groq eingerichtet ist"; fail=1; }
  for f in "$T/server.log" "$T/helfer.log"; do [ -e "$f" ] && grep -q "$GQKEY" "$f" && { echo "Schlüssel im Log $f"; fail=1; }; done
  for u in state groq nvidia settings; do curl -s $A/$u | grep -q "$GQKEY" && { echo "Schlüssel in /api/$u"; fail=1; }; done
fi
if [ "${WECHSEL:-0}" != 1 ]; then
  # SPOILER=1: 2,7 s Warnung vor dem 4-s-Clip (Hook/Untertitel zählen weiter ab Clip-Beginn), sonst nur der Clip
  SOLL=$([ "${SPOILER:-0}" = 1 ] && echo 5.5 || echo 4.0)
  ffprobe -v error -show_entries format=duration -of csv=p=0 "$GANZ" | python3 -c "import sys; d=float(sys.stdin.read()); print('Videolänge:', d, 'soll', $SOLL); assert abs(d-$SOLL)<0.4" || { echo "Länge passt nicht zur Spoiler-Warnung"; fail=1; }
  if [ "${SPOILER:-0}" = 1 ]; then
    ffmpeg -loglevel error -y -i "$GANZ" -vf "select='eq(n,20)+eq(n,90)',scale=270:-1,tile=2x1" -frames:v 1 /tmp/e2e-spoiler.jpg
    curl -s $A/state | python3 -c 'import json,sys; assert json.load(sys.stdin)["hits"][0]["stage2"]["bild"]["spoiler"] is True' || { echo "spoiler nicht am Treffer"; fail=1; }
  fi
fi
kill $BP $SP $TP ${HP:-} ${RP:-} ${GP:-} 2>/dev/null
[ $fail = 0 ] && echo "E2E OK" || { echo "E2E FEHLER"; tail -20 "$T/server.log"; }
exit $fail
