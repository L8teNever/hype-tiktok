#!/usr/bin/env bash
# End-to-End-Test zweite Sicht: Sonnet nennt einen Mitstreamer → Twitch-Stub liefert dessen Aufzeichnung zur selben Zeit
# → yt-dlp-Stub liefert für den Clip den eigenen Ausschnitt und für die fremde Aufzeichnung ein längeres Fenster mit
# demselben Ton an anderer Stelle → Ton-Abgleich → Video-Vorschau mit beiden Sichten übereinander.
# DUO=fremd: der andere Stream hat ganz anderen Ton → Video bleibt ohne zweite Sicht. DUO=kein_vod: keine Aufzeichnung.
# Voraussetzung: cargo build, ffmpeg, python3.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
DUO=${DUO:-gut}
T=$(mktemp -d)
mkdir -p "$T/data"
# gemeinsamer Ton: Abschnitte mit wechselnden Tonhöhen und springender Lautstärke (grob wie Sprache), 60 s
python3 - "$T" <<'EOF'
import math, random, struct, sys, wave
T = sys.argv[1]
def spur(saat, sek=60):
    r = random.Random(saat); out = []
    while len(out) < sek * 8000:
        laut = r.choice([1.0, 0.03]); n = r.randint(700, 3200); i0 = len(out)
        hz = [r.uniform(200, 700), r.uniform(800, 1800), r.uniform(2000, 3200)]
        out += [(sum(math.sin(6.2832 * f * (i0 + i) / 8000) for f in hz) / 3 * 0.7 + r.uniform(-1, 1) * 0.3) * laut for i in range(n)]
    return out[:sek * 8000]
def schreiben(name, daten):
    w = wave.open(f"{T}/{name}", "wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000)
    w.writeframes(b"".join(struct.pack("<h", int(max(-1, min(1, x)) * 20000)) for x in daten)); w.close()
g, a, b = spur(1), spur(2), spur(3)
schreiben("a.wav", [g[i] * 0.6 + a[i] * 0.3 for i in range(len(g))])   # eigener Stream
schreiben("b.wav", [g[i] * 0.4 + b[i] * 0.3 for i in range(len(g))])   # Mitstreamer: gleicher Voice-Chat, eigener Ton
schreiben("c.wav", spur(4))                                             # ganz anderer Ton
EOF
# eigener Clip = Sekunden 30–38 des gemeinsamen Tons (rot); Fenster des Mitstreamers = die ganzen 60 s (blau)
ffmpeg -loglevel error -f lavfi -i color=c=red:size=1280x720:rate=30 -ss 30 -t 8 -i "$T/a.wav" -t 8 -c:v libx264 -preset ultrafast -c:a aac "$T/clip.mp4"
[ "$DUO" = fremd ] && TON=c.wav || TON=b.wav
ffmpeg -loglevel error -f lavfi -i color=c=blue:size=1920x1080:rate=60 -i "$T/$TON" -t 60 -c:v libx264 -preset ultrafast -c:a aac "$T/fremd.mp4"
cat > "$T/ytdlp" <<EOF
#!/bin/sh
echo "\$*" >> "$T/ytdlp.log"
q="$T/clip.mp4"; case "\$*" in *videos/777*) q="$T/fremd.mp4";; esac
while [ \$# -gt 0 ]; do [ "\$1" = "-o" ] && { cp "\$q" "\$2"; exit 0; }; shift; done
exit 1
EOF
cat > "$T/claude" <<'EOF'
#!/usr/bin/env python3
import json, sys
a = sys.argv
if a[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True})); sys.exit(0)
model = a[a.index("--model") + 1]; prompt = sys.stdin.read()
if "Hochformat" not in prompt and model != "sonnet":
    r = {"clips": [{"id": "DuoClip1", "interessant": True, "score": 8, "grund": "Vorfilter ok"}]}
else:
    assert '"mitstreamer"' in prompt and "Duo mit @Kollege" in prompt, "Prompt ohne Mitstreamer/Stream-Titel"
    r = {"interessant": True, "score": 9, "grund": "Beide erschrecken sich", "tiktok_idee": "Beide gleichzeitig 💀", "nacktheit": False,
         "mehr_sehen": False, "mitstreamer": "@Kollege", "partner": {"kanal": "boese", "video_id": "1", "versatz_s": 0},
         "bild": {"layout": "ganz", "plan": "alles zeigen"}}
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": json.dumps(r)}))
EOF
# Twitch-Stub: eigene Aufzeichnung 555 (Start vor 1000 s), Mitstreamer 777 (Start vor 1300 s) → Versatz 300 s
cat > "$T/twitch.py" <<'EOF'
import json, os, time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlparse, parse_qs
t0 = time.time()
z = lambda s: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(s))
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, v):
        b = json.dumps(v).encode(); self.send_response(200); self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self): self.send({"access_token": "t", "expires_in": 3600})
    def do_GET(self):
        u = urlparse(self.path); q = parse_qs(u.query)
        if u.path == "/users": return self.send({"data": [{"id": "43" if q.get("login") == ["kollege"] else "42"}]})
        if u.path == "/games": return self.send({"data": []})
        if u.path == "/videos":
            if q.get("id") == ["555"]: return self.send({"data": [{"id": "555", "created_at": z(t0 - 1000), "duration": "16m40s", "title": "Duo mit @Kollege !sub"}]})
            if q.get("user_id") == ["43"] and os.environ.get("DUO") != "kein_vod":
                return self.send({"data": [{"id": "777", "created_at": z(t0 - 1300), "duration": "21m40s", "title": "x"},
                                           {"id": "776", "created_at": z(t0 - 90000), "duration": "3h0m0s", "title": "alt"}]})
            return self.send({"data": []})
        self.send({"data": [{"id": "DuoClip1", "url": "https://clips.twitch.tv/DuoClip1", "broadcaster_name": "xQc", "title": "LMAOOO",
                             "view_count": 3, "created_at": z(time.time() + 5), "thumbnail_url": "", "duration": 8.0,
                             "video_id": "555", "vod_offset": 800}], "pagination": {}})
HTTPServer(("127.0.0.1", 9922), H).serve_forever()
EOF
chmod +x "$T/ytdlp" "$T/claude"
DUO=$DUO python3 "$T/twitch.py" & TP=$!
export APP_PASSWORD= DATA_DIR="$T/data" PORT=18081 YTDLP_BIN="$T/ytdlp" CLAUDE_BIN="$T/claude" STAGE2_MODEL=sonnet STAGE1_MODEL=haiku \
  TWITCH_CLIENT_ID=x TWITCH_CLIENT_SECRET=y TWITCH_API_URL=http://127.0.0.1:9922 TWITCH_AUTH_URL=http://127.0.0.1:9922/token \
  TWITCH_CHANNELS=xqc WHISPER_BIN=/bin/false OUTRO_FILE=
sleep 1
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18081/api
fail=0
curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"thumbnail":true,"untertitel":false,"zensieren":false}' >/dev/null
curl -s -XPOST $A/poll >/dev/null; sleep 3; curl -s -XPOST $A/poll >/dev/null
for i in $(seq 1 40); do
  n=$(curl -s $A/state | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["hits"]))'); [ "$n" -gt 0 ] && break; sleep 1
done
echo "--- Treffer: Partner nur vom Code (Kanal geprüft, Aufzeichnung 777, Versatz 300 s)"
curl -s $A/state | DUO=$DUO python3 -c '
import json, os, sys
d = json.load(sys.stdin); v = d["hits"][0]["stage2"]; p = v.get("partner"); print(p)
assert "mitstreamer" not in v
if os.environ["DUO"] == "kein_vod": assert p is None, p
else: assert p["kanal"] == "kollege" and p["video_id"] == "777" and abs(p["versatz_s"] - 300) <= 2, p
assert d["settings"]["zweite_sicht"] is True' || fail=1
echo "--- Video-Vorschau"
curl -s -XPOST $A/hits/DuoClip1/preview/video >/dev/null
for i in $(seq 1 90); do vs=$(curl -s $A/hits/DuoClip1/preview/video); case "$vs" in *fertig*|*fehler*) break;; esac; sleep 1; done
echo "$vs"; case "$vs" in *fertig*) ;; *) fail=1;; esac
curl -s -o "$T/v.mp4" $A/hits/DuoClip1/preview.mp4
D=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$T/v.mp4"); echo "Länge: $D"
python3 -c "import sys; sys.exit(0 if 7.5 <= float('$D') <= 8.6 else 1)" || fail=1
# Farbe oben (y 300) und unten (y 1100) in der Mitte des Videos: rot = eigene Sicht, blau = Mitstreamer
farbe() { ffmpeg -loglevel error -ss 4 -i "$T/v.mp4" -frames:v 1 -vf "crop=40:40:520:$1,scale=1:1" -f rawvideo -pix_fmt rgb24 - | od -An -tu1 | awk '{print ($1>150&&$3<90)?"rot":(($3>150&&$1<90)?"blau":"anders")}'; }
O=$(farbe 300); U=$(farbe 1100); echo "oben: $O, unten: $U"
grep -a "Zweite Sicht" "$T/server.log" | sed 's/\x1b\[[0-9;]*m//g' | cut -c29-200
if [ "$DUO" = gut ]; then
  [ "$O" = rot ] && [ "$U" = blau ] || fail=1
  # Clip-Ton = Sekunden 30–38 des gemeinsamen Tons, das Fenster beginnt bei 0 → Stelle 30,00 s (± 0,05)
  grep -a "Ton passt" "$T/server.log" | grep -qE "Stelle (29\.9[5-9]|30\.0[0-5]) s" || { echo "Stelle falsch"; fail=1; }
  # geladen wurde das Fenster um die geschätzte Stelle: eigene 800−4 = 796 s + Versatz 300 = 1096, ± 34 s
  grep -q "videos/777" "$T/ytdlp.log" && grep "videos/777" "$T/ytdlp.log" | grep -qE '\*1062-113[89]' || { echo "Fenster falsch: $(grep 777 "$T/ytdlp.log")"; fail=1; }
else
  [ "$O" != blau ] && [ "$U" != blau ] || fail=1
  grep -aq "Ton passt" "$T/server.log" && fail=1
fi
echo "--- Einstellung aus → keine zweite Sicht"
if [ "$DUO" = gut ]; then
  curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"zweite_sicht":false}' >/dev/null
  n1=$(grep -c "videos/777" "$T/ytdlp.log")
  curl -s -XPOST $A/hits/DuoClip1/preview/video >/dev/null; sleep 1
  for i in $(seq 1 90); do vs=$(curl -s $A/hits/DuoClip1/preview/video); case "$vs" in *fertig*|*fehler*) break;; esac; sleep 1; done
  n2=$(grep -c "videos/777" "$T/ytdlp.log"); echo "Abrufe der fremden Aufzeichnung: $n1 → $n2"; [ "$n1" = "$n2" ] || fail=1
fi
ls "$T/data/work" -R 2>/dev/null | grep -E "duo\.mp4|mix\.mp4|\.pcm" && { echo "Reste liegen noch"; fail=1; }
kill $BP $TP 2>/dev/null
[ $fail = 0 ] && echo "E2E DUO OK ($DUO)" || { echo "E2E DUO FEHLER ($DUO)"; sed 's/\x1b\[[0-9;]*m//g' "$T/server.log" | tail -15 | cut -c1-300; }
