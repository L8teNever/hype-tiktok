#!/usr/bin/env bash
# End-to-End-Test Browser-Modus gegen den Nachbau: Backend → yt-dlp-Stub → ffmpeg → tiktok-web.mjs → stub-studio.
# Voraussetzung: cargo build, node + playwright in /opt/tiktok-web, ffmpeg.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
mkdir -p "$T/data"
ffmpeg -loglevel error -f lavfi -i testsrc=size=1280x720:rate=30 -f lavfi -i sine=frequency=440 -t 4 -shortest -c:v libx264 -c:a aac "$T/sample.mp4"
cat > "$T/ytdlp" <<EOF
#!/bin/sh
# letzter Pfad nach -o ist das Ziel
while [ \$# -gt 0 ]; do [ "\$1" = "-o" ] && { cp "$T/sample.mp4" "\$2"; exit 0; }; shift; done
exit 1
EOF
chmod +x "$T/ytdlp"
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SP=$!

export APP_PASSWORD= DATA_DIR="$T/data" PORT=18080 YTDLP_BIN="$T/ytdlp" TWITCH_CLIENT_ID= TWITCH_CLIENT_SECRET=
# E2E_HEADED=1 → wie im Container sichtbar unter xvfb statt headless
if [ "${E2E_HEADED:-}" = 1 ]; then
  export TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 xvfb-run -a node /opt/tiktok-web/tiktok-web.mjs"
else
  export TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 TT_HEADLESS=1 node /opt/tiktok-web/tiktok-web.mjs"
fi
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18080/api
echo "--- Login falsch";  curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"falschfalschfalsch"}'; echo
echo "--- Login kaputtes JSON"; curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"[{\"name\":\"sessionid\",\"value\":\"GEHEIM123geheim\""}'; echo
echo "--- Login gut";     curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut; x=y"}'; echo
echo "--- Cookie-Datei weg?"; ls "$T/data" | tr '\n' ' '; echo
echo "--- Status";        curl -s $A/tiktok/status; echo

# Treffer einbauen (state.json per Einstellung anlegen, Server stoppen, ergänzen, neu starten)
curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"tiktok_privat":true}' >/dev/null; sleep 1
kill $BP; wait $BP 2>/dev/null
python3 - "$T/data/state.json" <<'EOF'
import json, sys
p = sys.argv[1]; s = json.load(open(p))
s["hits"].insert(0, {"clip": {"id": "c1", "url": "https://clips.twitch.tv/c1", "broadcaster_name": "XQC", "game": "Just Chatting",
  "title": "der krasseste moment", "view_count": 5, "created_at": "2026-12-25T00:00:00Z", "thumbnail_url": "", "duration": 4.0},
  "stage1": {"interessant": True, "score": 8}, "stage2": {"interessant": True, "score": 9, "grund": "lustig", "tiktok_idee": "Hook: \"Er hat es WIRKLICH gemacht\" #wow"},
  "checked_at": 1, "hit": True})
json.dump(s, open(p, "w"))
EOF
"$ROOT/target/debug/hype-tiktok" >> "$T/server.log" 2>&1 & BP=$!
sleep 2
echo "--- Upload anstoßen"; curl -s -XPOST $A/hits/c1/tiktok; echo
for i in $(seq 1 60); do
  st=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); h=((d["hits"] or [{}])[0].get("tiktok") or ((d.get("posted") or [{}])[0])); print(h.get("status",""), "|", h.get("detail",""))')
  case "$st" in gepostet*|fehler*) break;; esac; sleep 2
done
echo "--- Ergebnis: $st"
echo "--- Stub hat bekommen:"; curl -s 127.0.0.1:9911/log; echo
echo "--- Screenshot:"; curl -s -o /dev/null -w '%{http_code} %{content_type} %{size_download}\n' $A/tiktok/web/screenshot
echo "--- Logout";   curl -s -XPOST $A/tiktok/web/logout; echo; curl -s $A/tiktok/status; echo
grep -iE "sessionid=gut|GEHEIM123" "$T/server.log" && echo "!!! Cookie im Log"
grep -iE "warn|error|fehler" "$T/server.log" | tail -5
kill $BP $SP
