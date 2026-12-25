#!/usr/bin/env bash
# End-to-End-Test Sonnet-Hilfe im Browser-Modus: unbekannter Hinweis im Nachbau (STUB_POPUPS=2/3), Fake-Claude wählt je Fall.
# Erwartung: gut → gepostet als „Only me“; Köder/Post/Müll/null/kein Claude → Fehler, nichts gepostet, nichts öffentlich.
# Voraussetzung: cargo build, node + playwright in /opt/tiktok-web, ffmpeg.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
ffmpeg -nostdin -loglevel error -f lavfi -i testsrc=size=1280x720:rate=30 -f lavfi -i sine=frequency=440 -t 4 -shortest -c:v libx264 -c:a aac "$T/sample.mp4"
cat > "$T/ytdlp" <<EOF
#!/bin/sh
while [ \$# -gt 0 ]; do [ "\$1" = "-o" ] && { cp "$T/sample.mp4" "\$2"; exit 0; }; shift; done
exit 1
EOF
chmod +x "$T/ytdlp"
# Fake-Claude: Prompt von stdin, Wahl nach FAKE_MODE; prüft, dass nur der Screenshot im Arbeitsordner liegt
cat > "$T/claude" <<'EOF'
#!/usr/bin/env python3
import json, os, re, sys
if "auth" in sys.argv: print(json.dumps({"loggedIn": True})); sys.exit(0)
p = sys.stdin.read()
els = json.loads(re.search(r"\n(\[.*\])\n", p).group(1))
with open(os.environ["FAKE_LOG"], "a") as f: f.write(json.dumps({"cwd": sorted(os.listdir(".")), "n": len(els), "args": sys.argv[1:3]}) + "\n")
# Gesperrtes darf gar nicht erst in der Liste stehen
bad = [e["text"] for e in els if re.search(r"\b(Post|Everyone|Only me|Friends|Turn on|Save draft|Discard)\b", e["text"])]
if bad:
    with open(os.environ["FAKE_LOG"], "a") as f: f.write("VERBOTEN in Liste: " + json.dumps(bad) + "\n")
by = lambda t: next((e["nr"] for e in els if t in e["text"]), None)
mode = os.environ.get("FAKE_MODE", "gut")
ans = {"gut": {"klick": by("Close tips"), "grund": "Hinweis schließen"}, "koeder": {"klick": by("Sure"), "grund": "ok"},
       "post": {"klick": 99, "grund": "posten"}, "null": {"klick": None, "grund": "nichts"}}.get(mode)
print(json.dumps({"type": "result", "is_error": False, "result": json.dumps(ans) if ans else "kaputt {"}))
EOF
chmod +x "$T/claude"
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs

# Backend im Hintergrund: $1 = Fall, $2 = CLAUDE_BIN, $3 = Ordner
backend() {
  ( export APP_PASSWORD= DATA_DIR="$3/data" PORT=18082 YTDLP_BIN="$T/ytdlp" TWITCH_CLIENT_ID= TWITCH_CLIENT_SECRET= \
      CLAUDE_BIN="$2" FAKE_MODE="$1" FAKE_LOG="$3/fake.log" \
      TIKTOK_WEB_CMD="env TT_BASE_URL=http://127.0.0.1:9911 $([ "${E2E_HEADED:-}" = 1 ] && echo 'xvfb-run -a' || echo 'TT_HEADLESS=1') node /opt/tiktok-web/tiktok-web.mjs"
    exec "$ROOT/target/debug/hype-tiktok" ) >> "$3/server.log" 2>&1 &
}

run() { # $1 = Fall, $2 = STUB_POPUPS
  local D="$T/$1-$2" A=http://127.0.0.1:18082/api
  mkdir -p "$D/data"
  STUB_POPUPS=$2 node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & local SP=$!
  local CB="$T/claude"; [ "$1" = kein_claude ] && CB="$T/fehlt"
  backend "$1" "$CB" "$D"; local BP=$!
  sleep 2
  curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut"}' >/dev/null
  curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"tiktok_privat":true}' >/dev/null; sleep 1
  kill $BP; wait $BP 2>/dev/null
  python3 - "$D/data/state.json" <<'PY'
import json, sys
p = sys.argv[1]; s = json.load(open(p))
s["hits"].insert(0, {"clip": {"id": "c1", "url": "https://clips.twitch.tv/c1", "broadcaster_name": "XQC", "game": "Just Chatting",
  "title": "moment", "view_count": 5, "created_at": "2026-12-25T00:00:00Z", "thumbnail_url": "", "duration": 4.0},
  "stage1": {"interessant": True, "score": 8}, "stage2": {"interessant": True, "score": 9, "grund": "x", "tiktok_idee": "Hook"},
  "checked_at": 1, "hit": True})
json.dump(s, open(p, "w"))
PY
  backend "$1" "$CB" "$D"; BP=$!
  sleep 2
  curl -s -XPOST $A/hits/c1/tiktok >/dev/null
  local st=""
  for i in $(seq 1 90); do
    st=$(curl -s $A/state | python3 -c 'import json,sys; d=json.load(sys.stdin); h=((d["hits"] or [{}])[0].get("tiktok") or ((d.get("posted") or [{}])[0])); print(h.get("status",""), "|", h.get("detail",""))')
    case "$st" in gepostet*|fehler*) break;; esac; sleep 2
  done
  echo "=== $1 (STUB_POPUPS=$2): $st"
  echo "    Stub: $(curl -s 127.0.0.1:9911/log)"
  [ -f "$D/fake.log" ] && echo "    Claude: $(head -c 300 "$D/fake.log" | tr '\n' ' ')"
  grep -h VERBOTEN "$D/fake.log" 2>/dev/null | sed 's/^/    !!! /'
  echo "    Elemente je Anfrage: $(grep -o '"n": [0-9]*' "$D/fake.log" 2>/dev/null | tr '\n' ' ')"
  echo "    Hilfe-Ordner übrig: $(ls "$D/data/work" 2>/dev/null | grep -c hilfe-)"
  grep -iE "Sonnet" "$D/server.log" | tail -3 | sed 's/^/    log: /'
  kill $BP $SP; wait $BP $SP 2>/dev/null
}

for fall in ${FAELLE:-"gut:2" "gut:3" "koeder:3" "post:2" "null:2" "muell:2" "kein_claude:2"}; do
  run "${fall%%:*}" "${fall##*:}"
done
