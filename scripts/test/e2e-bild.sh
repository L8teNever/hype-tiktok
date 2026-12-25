#!/usr/bin/env bash
# End-to-End-Test Hochformat: Twitch-Stub → Fake-Claude (Haiku/Sonnet, Sonnet antwortet mit "bild" im Modellformat)
# → Standbild → Vorschau-JPEG → Upload im Browser-Modus gegen stub-studio (Nur ich).
# Voraussetzung: cargo build, node + playwright in /opt/tiktok-web, ffmpeg, python3.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
mkdir -p "$T/data"
ffmpeg -loglevel error -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi -i sine=frequency=440 -t 4 -shortest -c:v libx264 -c:a aac "$T/sample.mp4"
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
                  "text": "Er fällt 🔥 schon wieder #fyp", "plan": "Facecam oben, Sturz darunter"}}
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
                             "view_count": 3, "created_at": now, "thumbnail_url": "", "duration": 4.0}], "pagination": {}})
HTTPServer(("127.0.0.1", 9922), H).serve_forever()
EOF
chmod +x "$T/ytdlp" "$T/claude"
python3 "$T/twitch.py" & TP=$!
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SP=$!
export APP_PASSWORD= DATA_DIR="$T/data" PORT=18081 YTDLP_BIN="$T/ytdlp" CLAUDE_BIN="$T/claude" STAGE2_MODEL=sonnet STAGE1_MODEL=haiku \
  TWITCH_CLIENT_ID=x TWITCH_CLIENT_SECRET=y TWITCH_API_URL=http://127.0.0.1:9922 TWITCH_AUTH_URL=http://127.0.0.1:9922/token \
  TWITCH_CHANNELS=xqc WHISPER_BIN=/bin/false \
  TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 TT_HEADLESS=1 node /opt/tiktok-web/tiktok-web.mjs"
sleep 1
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18081/api
fail=0
curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut"}' >/dev/null
curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"tiktok_privat":true,"thumbnail":true}' >/dev/null
# erster Poll legt „ab jetzt“ fest, der zweite findet den (5 s in der Zukunft datierten) Clip
curl -s -XPOST $A/poll >/dev/null; sleep 3; curl -s -XPOST $A/poll >/dev/null
for i in $(seq 1 30); do
  n=$(curl -s $A/state | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["hits"]))'); [ "$n" -gt 0 ] && break; sleep 1
done
curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print("last_error:", d["last_error"], "| recent:", [(r["clip"]["id"], (r.get("stage2") or r.get("stage1") or {}).get("grund")) for r in d["recent"]])'
echo "--- Treffer + Bild"
curl -s $A/state | python3 -c '
import json,sys
h=json.load(sys.stdin)["hits"][0]; b=h["stage2"]["bild"]; print(json.dumps(b, ensure_ascii=False)); print(h["post"])
assert b["layout"]=="geteilt" and abs(b["x"]-0.6)<1e-9 and b["cam"]["w"]==0.22 and b["text"]=="Er fällt schon wieder", b' || fail=1
echo "--- Standbild gesichert?"; ls "$T/data/work/vorschau/" ; [ -f "$T/data/work/vorschau/BildClip1.src.jpg" ] || fail=1
echo "--- Vorschau"; curl -s -o "$T/vorschau.jpg" -w "%{http_code} %{content_type}\n" $A/hits/BildClip1/preview
ffprobe -v error -show_entries stream=width,height -of csv=p=0 "$T/vorschau.jpg" | grep -q "1080,1920" || fail=1
cp "$T/vorschau.jpg" /tmp/e2e-bild-vorschau.jpg
echo "--- Video-Vorschau"
curl -s $A/hits/BildClip1/preview/video; echo
curl -s -XPOST $A/hits/BildClip1/preview/video; echo
curl -s -XPOST $A/hits/BildClip1/preview/video; echo   # zweiter Klick startet nichts doppelt
for i in $(seq 1 60); do vs=$(curl -s $A/hits/BildClip1/preview/video); case "$vs" in *fertig*|*fehler*) break;; esac; sleep 1; done
echo "$vs"; case "$vs" in *fertig*) ;; *) fail=1;; esac
curl -s -o "$T/vorschau.mp4" -w "%{http_code} %{content_type}\n" $A/hits/BildClip1/preview.mp4
curl -s -o /dev/null -H "Range: bytes=0-99" -w "Range: %{http_code} %{size_download} Bytes\n" $A/hits/BildClip1/preview.mp4
ffprobe -v error -show_entries stream=codec_type,width,height -of csv=p=0 "$T/vorschau.mp4" | tr '\n' ' '; echo
[ "$(ffprobe -v error -select_streams v -show_entries stream=width,height -of csv=p=0 "$T/vorschau.mp4")" = "1080,1920" ] || fail=1
ls "$T/data/work/vorschau/" | grep -E "neu|video-src" && fail=1
curl -s -o /dev/null -w "unbekannt: %{http_code}\n" $A/hits/gibtsnicht/preview.mp4
echo "--- Upload"; curl -s -XPOST $A/hits/BildClip1/tiktok >/dev/null
for i in $(seq 1 90); do
  st=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); h=((d["hits"] or [{}])[0].get("tiktok") or ((d.get("posted") or [{}])[0])); print(h.get("status",""), "|", h.get("detail",""))')
  case "$st" in gepostet*|fehler*) break;; esac; sleep 1
done
echo "$st"; case "$st" in gepostet_privat*) ;; *) fail=1;; esac
echo "--- Textdateien aufgeräumt?"; ls "$T/data/work/render" "$T/data/work/vorschau" 2>/dev/null | grep -c "\.txt" | grep -q '^0$' || fail=1
echo "--- Gepostet → raus aus den Treffern, Vorschau weg, zählt fürs Limit"
curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); assert all(h["clip"]["id"]!="BildClip1" for h in d["hits"]); assert [r["tiktok"]["status"] for r in d["recent"] if r["clip"]["id"]=="BildClip1"]==["gepostet_privat"]; assert d["posted"][0]["id"]=="BildClip1"; assert d["tiktok"]["uploads_24h"]==1; print("ok")' || fail=1
ls "$T/data/work/vorschau" | grep -q BildClip1 && fail=1
kill $BP $SP $TP 2>/dev/null
[ $fail = 0 ] && echo "E2E BILD OK" || { echo "E2E BILD FEHLER"; tail -20 "$T/server.log"; }
