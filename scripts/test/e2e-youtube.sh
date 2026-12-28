#!/usr/bin/env bash
# End-to-End-Test YouTube-Browser-Modus: wie e2e-web.sh, danach muss dasselbe Video als Short bei stub-ytstudio landen.
# YT_PRIVAT=1 → als „Privat“. YT_KNOPF=1 → Knopf „Zu YouTube“ am Treffer („automatisch“ aus, nichts geht zu TikTok).
# YT_NACH=1 → erst nur TikTok („automatisch“ aus), danach Knopf „Auch zu YouTube“ am schon geposteten Clip (Treffer ist dann weg). Erwartet am Ende „E2E YOUTUBE OK“.
# YT_NUR=1 → Schalter „Nur auf YouTube posten“: Auto-Modus mit Endkontrolle (Fake-Opus sagt ja), „automatisch“ bei YouTube aus – nichts geht zu TikTok.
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
cp "$ROOT/scripts/tiktok-web.mjs" "$ROOT/scripts/youtube-web.mjs" /opt/tiktok-web/
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SP=$!
node "$ROOT/scripts/test/stub-ytstudio.mjs" >/dev/null & YP=$!
export YOUTUBE_WEB_CMD="env YT_BASE_URL=http://127.0.0.1:9912 YT_HEADLESS=1 node /opt/tiktok-web/youtube-web.mjs"
PRIV=$([ "${YT_PRIVAT:-}" = 1 ] && echo true || echo false)

if [ "${YT_NUR:-}" = 1 ]; then
  # Endkontrolle: Opus sagt ja
  cat > "$T/claude" <<'EOF'
#!/usr/bin/env python3
import json, sys
if sys.argv[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True})); sys.exit(0)
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": json.dumps({"posten": True, "grund": "passt"})}))
EOF
  chmod +x "$T/claude"; export CLAUDE_BIN="$T/claude" REVIEW_MODEL=opus
fi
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
Y=http://127.0.0.1:18080/api/youtube/web
J='content-type: application/json'
echo "--- YT Login ohne Sitzung"; curl -s -XPOST $Y/login -H "$J" -d '{"cookie":"[{\"name\":\"PREF\",\"value\":\"GEHEIM123geheim\",\"domain\":\".youtube.com\"}]"}'; echo
echo "--- YT Login falsch"; curl -s -XPOST $Y/login -H "$J" -d '{"cookie":"SID=falschfalschfalsch; HSID=x"}'; echo
if [ "${YT_FENSTER:-}" = 1 ]; then
  # Anmelde-Fenster statt Cookies: öffnen, falsches und richtiges Passwort tippen, schließen
  E() { curl -s -o /dev/null -w '%{http_code} ' -XPOST $Y/fenster/eingabe -H "$J" -d "$1"; }
  echo "--- YT Fenster auf: $(curl -s -XPOST $Y/fenster -H "$J" -d '{"b":400,"h":700}')"
  for i in $(seq 1 40); do [ "$(curl -s -o "$T/fenster.jpg" -w '%{http_code}' $Y/fenster/bild)" = 200 ] && break; sleep 0.5; done
  echo "--- YT Fenster Bild: $(python3 -c 'import sys; b=open(sys.argv[1],"rb").read(); print(b[:3]==b"\xff\xd8\xff", len(b)>2000)' "$T/fenster.jpg")"
  cp "$T/fenster.jpg" /tmp/e2e-fenster.jpg
  echo "--- YT Fenster Eingaben: $(E '{"t":"klick","x":150,"y":120}'; E '{"t":"text","s":"FALSCHgeheim"}'; E '{"t":"taste","k":"Enter"}'; E '{"t":"taste","k":"F12"}'; E '{"t":"ende"}')"
  sleep 4; echo "--- YT Fenster nach falschem Passwort: $(curl -s $Y/fenster)"
  echo "--- YT Fenster richtig: $(E '{"t":"klick","x":150,"y":120}'; E '{"t":"text","s":"richtig"}'; E '{"t":"taste","k":"Enter"}')"
  for i in $(seq 1 20); do curl -s $Y/fenster | grep -q '"angemeldet":true' && break; sleep 0.5; done
  echo "--- YT Fenster Stand: $(curl -s $Y/fenster)"
  echo "--- YT Fenster zu: $(curl -s -XPOST $Y/fenster/zu | python3 -c 'import json,sys; d=json.load(sys.stdin); print("connected", d.get("connected"))')"
  echo "--- YT Fenster danach: $(curl -s $Y/fenster) Bild $(curl -s -o /dev/null -w '%{http_code}' $Y/fenster/bild) Reste $(ls "$T/data/work" | grep -c fenster)"
  echo "--- YT Fenster Passwort im Log: $(grep -c 'FALSCHgeheim\|richtig' "$T/server.log")"
else
echo "--- YT Login gut (cookies.txt)"; curl -s -XPOST $Y/login -H "$J" -d '{"cookie":".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tgut\n.youtube.com\tTRUE\t/\tTRUE\t0\tHSID\tGEHEIM123geheim"}'; echo
fi
echo "--- YT Einstellungen"; curl -s -XPOST $Y/settings -H "$J" -d "{\"privat\":$PRIV,\"max_day\":999,\"auto\":$([ "${YT_KNOPF:-}${YT_NACH:-}${YT_NUR:-}" != "" ] && echo false || echo true)}"; echo
echo "--- Login falsch";  curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"falschfalschfalsch"}'; echo
echo "--- Login kaputtes JSON"; curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"[{\"name\":\"sessionid\",\"value\":\"GEHEIM123geheim\""}'; echo
echo "--- Login gut";     curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut; x=y"}'; echo
echo "--- Cookie-Datei weg?"; ls "$T/data" | tr '\n' ' '; echo
echo "--- Status";        curl -s $A/tiktok/status; echo

# Treffer einbauen (state.json per Einstellung anlegen, Server stoppen, ergänzen, neu starten)
curl -s -XPUT $A/settings -H 'content-type: application/json' -d "{\"tiktok_privat\":true$([ "${YT_NUR:-}" = 1 ] && echo ',"tiktok_auto":true,"nur_youtube":true')}" >/dev/null; sleep 1
kill $BP; wait $BP 2>/dev/null
python3 - "$T/data/state.json" <<'EOF'
import json, sys
p = sys.argv[1]; s = json.load(open(p))
e = {"clip": {"id": "c1", "url": "https://clips.twitch.tv/c1", "broadcaster_name": "XQC", "game": "Just Chatting",
  "title": "der krasseste moment", "view_count": 5, "created_at": "2026-12-25T00:00:00Z", "thumbnail_url": "", "duration": 4.0},
  "stage1": {"interessant": True, "score": 8}, "stage2": {"interessant": True, "score": 9, "grund": "lustig", "tiktok_idee": "Hook: \"Er hat es WIRKLICH gemacht\" #wow"},
  "checked_at": 1, "hit": True}
s["hits"].insert(0, e); s["recent"].insert(0, dict(e))
json.dump(s, open(p, "w"))
EOF
"$ROOT/target/debug/hype-tiktok" >> "$T/server.log" 2>&1 & BP=$!
sleep 2
if [ "${YT_KNOPF:-}" = 1 ]; then
  echo "--- Knopf Zu YouTube"; curl -s -XPOST $A/hits/c1/youtube | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("hand"), d.get("wartet"), d.get("error"))'
  echo "--- unbekannter Treffer: $(curl -s -o /dev/null -w '%{http_code}' -XPOST $A/hits/gibtsnicht/youtube)"
elif [ "${YT_NUR:-}" = 1 ]; then
  echo "--- Nur YouTube: der Auto-Modus holt den Treffer selbst"
else
  echo "--- Upload anstoßen"; curl -s -XPOST $A/hits/c1/tiktok; echo
fi
for i in $(seq 1 60); do
  [ "${YT_KNOPF:-}" = 1 ] && { st="(nur YouTube)"; break; }
  st=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); h=((d["hits"] or [{}])[0].get("tiktok") or ((d.get("posted") or [{}])[0])); print(h.get("status",""), "|", h.get("detail",""))')
  case "$st" in gepostet*|fehler*|youtube*|abgelehnt*) break;; esac; sleep 2
done
echo "--- Ergebnis: $st"
if [ "${YT_NACH:-}" = 1 ]; then
  sleep 4
  VOR=$(curl -s 127.0.0.1:9912/log | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))')
  WEG=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print(int(not d["hits"] and any(p["id"]=="c1" for p in d["posted"])))')
  echo "--- Auch zu YouTube (vorher bei YouTube: $VOR, Treffer weg und gepostet: $WEG)"
  curl -s -XPOST $A/hits/c1/youtube | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("hand"), d.get("wartet"), d.get("error"))'
fi
echo "--- Stub hat bekommen:"; curl -s 127.0.0.1:9911/log; echo
for i in $(seq 1 45); do
  n=$(curl -s 127.0.0.1:9912/log | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))'); [ "$n" != 0 ] && break; sleep 2
done
# der Worker trägt den Post erst ein, wenn das Skript fertig ist
for i in $(seq 1 30); do curl -s $Y | grep -q '"posts":\[{' && break; sleep 1; done
echo "--- YT-Stub hat bekommen:"; curl -s 127.0.0.1:9912/log; echo
echo "--- YT Status:"; curl -s $Y; echo
OK=$(curl -s 127.0.0.1:9912/log | PRIV=$PRIV python3 -c 'import json,os,sys
l=json.load(sys.stdin); p=l[0] if len(l)==1 else {}
print(int(bool(p) and p["sicht"]==("PRIVATE" if os.environ["PRIV"]=="true" else "PUBLIC") and p["nicht_kinder"] and not p["kinder"]
  and p["titel"].strip()=="\"Er hat es WIRKLICH gemacht\" 🎥 twitch.tv/xqc" and "twitch.tv/xqc\n" in p["text"] and p["text"].strip().endswith("#fyp #shorts") and p["datei"]>1000))')
ST=$(curl -s $Y | PRIV=$PRIV python3 -c 'import json,os,sys
d=json.load(sys.stdin); l=d["letzte"]
print(int(d["connected"] and d["heute"]==1 and d["wartend"]==0 and d["max_day"]==100 and not d["fehler"] and len(l)==1 and l[0]["url"]=="https://youtu.be/stub12345" and l[0]["privat"]==(os.environ["PRIV"]=="true")))')
if [ "${YT_KNOPF:-}" = 1 ]; then
  # nichts ging zu TikTok, der Treffer bleibt stehen, ein zweiter Klick wird abgelehnt
  TT=$(curl -s 127.0.0.1:9911/log | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))')
  NOCHMAL=$(curl -s -o /dev/null -w '%{http_code}' -XPOST $A/hits/c1/youtube)
  DA=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print(int(any(h["clip"]["id"]=="c1" and not h.get("tiktok") for h in d["hits"])))')
  echo "--- Knopf: TikTok-Uploads $TT, zweiter Klick $NOCHMAL, Treffer noch da $DA"
  [ "$TT" = 0 ] && [ "$NOCHMAL" = 409 ] && [ "$DA" = 1 ] || OK=0
fi
if [ "${YT_NUR:-}" = 1 ]; then
  # nichts ging zu TikTok, der Treffer steht mit Status „youtube“ da und zählt nicht als TikTok-Upload
  TT=$(curl -s 127.0.0.1:9911/log | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))')
  DA=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); print(int(any(h["clip"]["id"]=="c1" and (h.get("tiktok") or {}).get("status")=="youtube" for h in d["hits"]) and not d["posted"] and d["tiktok"]["uploads_24h"]==0))')
  echo "--- Nur YouTube: TikTok-Uploads $TT, Treffer mit Status youtube $DA"
  [ "$TT" = 0 ] && [ "$DA" = 1 ] || OK=0
fi
if [ "${YT_NACH:-}" = 1 ]; then [ "$VOR" = 0 ] && [ "$WEG" = 1 ] || OK=0; fi
echo "--- YT Reste:"; ls "$T/data/work/youtube" 2>/dev/null | tr '\n' ' '; ls "$T/data" | grep -c "youtube-web-cookie"
echo "--- YT Logout"; curl -s -XPOST $Y/logout | head -c 120; echo
echo "--- Screenshot:"; curl -s -o /dev/null -w '%{http_code} %{content_type} %{size_download}\n' $A/tiktok/web/screenshot
echo "--- Logout";   curl -s -XPOST $A/tiktok/web/logout; echo; curl -s $A/tiktok/status; echo
grep -iE "sessionid=gut|GEHEIM123|SID=gut" "$T/server.log" && { echo "!!! Cookie im Log"; OK=0; }
grep -iE "warn|error|fehler" "$T/server.log" | tail -5
kill $BP $SP $YP
[ "$OK" = 1 ] && [ "$ST" = 1 ] && echo "E2E YOUTUBE OK" || echo "E2E YOUTUBE FEHLER (Stub $OK, Status $ST)"
