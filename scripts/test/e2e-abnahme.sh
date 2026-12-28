#!/usr/bin/env bash
# End-to-End-Test Auto-Modus mit Opus-Endkontrolle: Twitch-Stub → Fake-Claude (Haiku/Sonnet/Opus) → Auto-Upload
# im Browser-Modus gegen stub-studio (Nur ich). Fälle: gut / neu (neues Bild → Neu-Rendern → ja) / nein / muell / kein_claude,
# dazu: manueller Klick nach „abgelehnt“ postet ohne Opus.
# Voraussetzung: cargo build, node + playwright in /opt/tiktok-web, ffmpeg, python3.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
ffmpeg -loglevel error -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi -i sine=frequency=440 -t 4 -shortest -c:v libx264 -c:a aac "$T/sample.mp4"
cat > "$T/ytdlp" <<EOF
#!/bin/sh
while [ \$# -gt 0 ]; do [ "\$1" = "-o" ] && { cp "$T/sample.mp4" "\$2"; exit 0; }; shift; done
exit 1
EOF
# Fake-Claude: Modus für Opus steht in $T/modus, jeder Opus-Aufruf wird in $T/opus.log notiert
cat > "$T/claude" <<EOF
#!/usr/bin/env python3
import json, sys, os
T = "$T"
EOF
cat >> "$T/claude" <<'EOF'
a = sys.argv
if a[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True})); sys.exit(0)
model = a[a.index("--model") + 1]; prompt = sys.stdin.read()
if model == "opus":
    modus = open(T + "/modus").read().strip()
    runde = sum(1 for _ in open(T + "/opus.log")) if os.path.exists(T + "/opus.log") else 0
    open(T + "/opus.log", "a").write(f"{modus} {runde} {'darf_neu' if 'dann wird einmal neu gerendert' in prompt else 'nur_jn'} {os.path.exists('tafel.jpg')} {'transkript' if 'Das [Piep] Alter.' in prompt and 'TRANSKRIPT>>>' in prompt else 'ohne_transkript'}\n")
    if modus == "kein_claude": sys.exit(3)
    if modus == "muell": r = "das sieht gut aus, posten!"
    elif modus == "gut": r = json.dumps({"posten": True, "grund": "passt", "lehre": "Facecam nie über den Untertiteln platzieren."})
    elif modus == "nein": r = json.dumps({"posten": "true", "grund": "Bild zu dunkel"})
    elif modus == "neu" and runde == 0:
        r = json.dumps({"posten": False, "grund": "Zoom schneidet ab", "bild": {"layout": "ganz", "text": "", "plan": "lieber ganz"}})
    else: r = json.dumps({"posten": True, "grund": "jetzt gut"})
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": r})); sys.exit(0)
if "Hochformat" not in prompt and model != "sonnet":
    r = {"clips": [{"id": "AutoClip1", "interessant": True, "score": 8, "grund": "Vorfilter ok"}]}
else:
    r = {"interessant": True, "score": 9, "grund": "Sturz", "tiktok_idee": "Er fällt #xqc", "nacktheit": False, "mehr_sehen": False,
         "bild": {"layout": "zoom", "x": 50, "y": 50, "zoom": 1.5, "text": "Er fällt", "plan": "Zoom"}}
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": json.dumps(r)}))
EOF
cat > "$T/twitch.py" <<'EOF'
import json, os, sys, time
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
        if not os.path.exists(sys.argv[1]): return self.send({"data": [], "pagination": {}})  # erst nach dem Einschalten
        now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 5))
        self.send({"data": [{"id": "AutoClip1", "url": "https://clips.twitch.tv/AutoClip1", "broadcaster_name": "xQc", "title": "LMAOOO",
                             "view_count": 3, "created_at": now, "thumbnail_url": "", "duration": 4.0}], "pagination": {}})
HTTPServer(("127.0.0.1", 9922), H).serve_forever()
EOF
chmod +x "$T/ytdlp" "$T/claude"
python3 "$T/twitch.py" "$T/clip_an" & TP=$!
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SP=$!
# Groq-Nachbau liefert „Das fuck Alter.“ → Opus muss das Transkript (überpiept) im Prompt bekommen
STUB_GROQ=gut python3 "$ROOT/scripts/test/stub-groq.py" >/dev/null 2>&1 & GP=$!
A=http://127.0.0.1:18082/api
fail=0
job() { curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); h=((d["hits"] or [{}])[0].get("tiktok") or ((d.get("posted") or [{}])[0])); print(h.get("status",""), "|", h.get("detail",""))'; }
warte() { for i in $(seq 1 120); do st=$(job); case "$st" in gepostet*|fehler*|abgelehnt*) break;; esac; sleep 1; done; echo "$st"; }
fall() {  # $1 = Modus, $2 = erwarteter Status, $3 = erwartete Opus-Aufrufe
  pkill -f "target/debug/hype-tiktok" 2>/dev/null; sleep 1
  rm -rf "$T/data" "$T/opus.log" "$T/clip_an"; mkdir -p "$T/data"; echo "$1" > "$T/modus"
  APP_PASSWORD= DATA_DIR="$T/data" PORT=18082 YTDLP_BIN="$T/ytdlp" CLAUDE_BIN="$T/claude" STAGE2_MODEL=sonnet STAGE1_MODEL=haiku REVIEW_MODEL=opus \
    TWITCH_CLIENT_ID=x TWITCH_CLIENT_SECRET=y TWITCH_API_URL=http://127.0.0.1:9922 TWITCH_AUTH_URL=http://127.0.0.1:9922/token \
    TWITCH_CHANNELS=xqc WHISPER_BIN=/bin/false GROQ_API_URL=http://127.0.0.1:9933 \
    TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 TT_HEADLESS=1 node /opt/tiktok-web/tiktok-web.mjs" \
    "$ROOT/target/debug/hype-tiktok" > "$T/server-$1.log" 2>&1 &
  sleep 2
  curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut"}' >/dev/null
  curl -s -XPOST $A/groq -H 'content-type: application/json' -d '{"key":"gsk_test0123456789abcdefgh","sprache":"de"}' >/dev/null
  curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"tiktok_privat":true,"tiktok_auto":true,"tiktok_max_day":5}' >/dev/null
  curl -s -XPOST $A/poll >/dev/null; sleep 1; touch "$T/clip_an"; sleep 2; curl -s -XPOST $A/poll >/dev/null
  st=$(warte); n=$(cat "$T/opus.log" 2>/dev/null | wc -l)
  echo "[$1] $st · Opus-Aufrufe: $n"; cat "$T/opus.log" 2>/dev/null | sed 's/^/    /'
  case "$st" in "$2"*) ;; *) echo "  ✗ erwartet $2"; fail=1;; esac
  [ "$n" = "$3" ] || { echo "  ✗ erwartet $3 Opus-Aufrufe"; fail=1; }
  curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print("    auto:", d["settings"]["tiktok_auto"], "| uploads_24h:", d["tiktok"]["uploads_24h"] if "uploads_24h" in d["tiktok"] else "-", "| lehren:", [l["text"] for l in d["lehren"]])'
  curl -s $A/state | python3 -c 'import json,sys; assert json.load(sys.stdin)["settings"]["tiktok_auto"] is True' || { echo "  ✗ Auto-Modus ging aus"; fail=1; }
  ls "$T/data/work" | grep -q abnahme && { echo "  ✗ Abnahme-Ordner liegt noch"; fail=1; }
}
fall gut gepostet_privat 1
grep -q " transkript$" "$T/opus.log" || { echo "  ✗ Opus hat das Transkript nicht bekommen"; fail=1; }
curl -s $A/state | python3 -c 'import json,sys; assert len(json.load(sys.stdin)["lehren"])==1' || { echo "  ✗ Lehre fehlt"; fail=1; }
fall neu gepostet_privat 2
grep -q "neu 1 nur_jn" "$T/opus.log" || { echo "  ✗ 2. Runde durfte noch umbauen"; fail=1; }
curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); r=[x for x in d["recent"] if x["clip"]["id"]=="AutoClip1"][0]; b=r["stage2"]["bild"]; print("    neues Bild:", b["layout"]); assert b["layout"]=="ganz" and "text" not in b' || fail=1
fall muell abgelehnt 1
fall kein_claude abgelehnt 1
fall nein abgelehnt 1
curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); assert not d["posted"] and d["hits"][0]["tiktok"]["status"]=="abgelehnt"' || { echo "  ✗ abgelehnt, aber gepostet"; fail=1; }
echo "--- manueller Klick nach Ablehnung"
curl -s -XPOST $A/hits/AutoClip1/tiktok >/dev/null; sleep 1
st=$(warte); echo "$st"; case "$st" in gepostet_privat*) ;; *) fail=1;; esac
[ "$(wc -l < "$T/opus.log")" = 1 ] || { echo "  ✗ manueller Klick hat Opus gefragt"; fail=1; }
pkill -f "target/debug/hype-tiktok"; kill $SP $TP $GP 2>/dev/null
[ $fail = 0 ] && echo "E2E ABNAHME OK" || { echo "E2E ABNAHME FEHLER"; tail -15 "$T"/server-nein.log; }
