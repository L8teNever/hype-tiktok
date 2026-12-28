#!/usr/bin/env bash
# End-to-End-Test „gleiche Szene“: drei Clips derselben Szene + ein späterer Clip im selben Poll, im nächsten Poll
# noch ein Clip derselben Szene – solange Szene C noch in Sonnet steckt, wird er zurückgestellt (Prüfung läuft neben dem Poll). Dazu „Weiter“ 37 s nach Szene C (Nachbar): Sonnet bekommt Szene Cs Beschreibung und sagt „gleiche_szene_wie“ → doppelt. Erwartet: 2 Treffer (bester Clip der Szene + späterer), die anderen als „doppelt“
# im Verlauf (ohne Sonnet-Prüfung), Zähler am Treffer, Sonnet bekam den Hinweis auf die weiteren Clips.
# Voraussetzung: cargo build, python3.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d)
mkdir -p "$T/data"
# Fake-Claude: Haiku nimmt alle, Sonnet sagt Ja und merkt sich die Prompts
cat > "$T/claude" <<EOF
#!/usr/bin/env python3
import fcntl, json, re, sys, time
a = sys.argv
if a[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True})); sys.exit(0)
model = a[a.index("--model") + 1]; prompt = sys.stdin.read()
if model != "sonnet":
    open("$T/haiku.txt", "a").write(prompt + "\n")
    ids = re.findall(r'"id": "([A-Za-z0-9]+)"', prompt)
    r = {"clips": [{"id": i, "interessant": True, "score": 8, "grund": "Vorfilter ok"} for i in ids]}
else:
    open("$T/sonnet.txt", "a").write(prompt + "\n=====\n")
    # gleichzeitige Sonnet-Aufrufe zählen (jetzt, Höchststand)
    def zaehle(d):
        with open("$T/parallel.txt", "a+") as f:
            fcntl.flock(f, fcntl.LOCK_EX); f.seek(0)
            jetzt, hoch = (list(map(int, f.read().split())) + [0, 0])[:2]
            jetzt += d; hoch = max(hoch, jetzt)
            f.seek(0); f.truncate(); f.write(f"{jetzt} {hoch}")
    zaehle(1); time.sleep(6); zaehle(-1)
    r = {"interessant": True, "score": 9, "grund": "Streamer singt stark den ganzen Song", "nacktheit": False, "mehr_sehen": False}
    if "gleiche_szene_wie" in prompt:  # Nachbar-Treffer in der Liste → „dasselbe Stück“
        r["gleiche_szene_wie"] = 1
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": json.dumps(r)}))
EOF
cat > "$T/twitch.py" <<'EOF'
import json, time
from http.server import BaseHTTPRequestHandler, HTTPServer
T0 = time.time() + 5
n = {"clips": 0}
def clip(i, dt, dur, views):
    t = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(T0 + dt))
    return {"id": i, "url": "https://clips.twitch.tv/" + i, "broadcaster_name": "xQc", "title": "Titel " + i,
            "view_count": views, "created_at": t, "thumbnail_url": "", "duration": dur}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, v):
        b = json.dumps(v).encode(); self.send_response(200); self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self): self.send({"access_token": "t", "expires_in": 3600})
    def do_GET(self):
        if self.path.startswith("/users"): return self.send({"data": [{"id": "42"}]})
        if self.path.startswith("/games"): return self.send({"data": []})
        if self.path.startswith("/videos"):  # Aufzeichnung 999 begann vor 5 Tagen
            alt = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(T0 - 5 * 86400))
            return self.send({"data": [{"id": "999", "created_at": alt, "duration": "3h0m0s", "title": "alt"}]})
        n["clips"] += 1
        data = [clip("SzeneA", 0, 30, 5), clip("SzeneB", 2, 30, 50), clip("SzeneC", 3, 60, 50), clip("Spaeter", 200, 30, 1),
                clip("Weiter", 70, 30, 1)]  # 37 s nach Szene C: Nachbar, Sonnet entscheidet (sagt „gleich“)
        # frisch geclippt, aber aus einem 5 Tage alten Stream → darf nirgends auftauchen
        data.append(dict(clip("Uralt", 400, 30, 999), video_id="999", vod_offset=600))
        if n["clips"] >= 3:
            data.append(clip("SzeneE", 10, 30, 80))  # kommt erst im nächsten Poll – Szene hat schon einen Treffer
        self.send({"data": data, "pagination": {}})
HTTPServer(("127.0.0.1", 9923), H).serve_forever()
EOF
chmod +x "$T/claude"
python3 "$T/twitch.py" & TP=$!
export APP_PASSWORD= DATA_DIR="$T/data" PORT=18082 CLAUDE_BIN="$T/claude" STAGE2_MODEL=sonnet STAGE1_MODEL=haiku \
  TWITCH_CLIENT_ID=x TWITCH_CLIENT_SECRET=y TWITCH_API_URL=http://127.0.0.1:9923 TWITCH_AUTH_URL=http://127.0.0.1:9923/token \
  TWITCH_CHANNELS=xqc WHISPER_BIN=/bin/false
sleep 1
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18082/api
fail=0
curl -s -XPUT $A/settings -H 'content-type: application/json' -d '{"thumbnail":false,"parallel":5}' >/dev/null
warte() { # bis $1 Clips bewertet sind
  for i in $(seq 1 60); do
    n=$(curl -s $A/state | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["recent"]))'); [ "$n" -ge "$1" ] && return; sleep 1
  done
}
# 1. Poll legt „ab jetzt“ fest, 2. findet die vier Clips, 3. den fünften
curl -s -XPOST $A/poll >/dev/null; sleep 2; curl -s -XPOST $A/poll >/dev/null; sleep 2
# Szene C steckt noch in Sonnet → SzeneE (gleiche Szene) muss zurückgestellt werden, der Poll wartet nicht
curl -s -XPOST $A/poll >/dev/null; sleep 2
curl -s $A/state | python3 -c '
import json,sys; d=json.load(sys.stdin); ids=[r["clip"]["id"] for r in d["recent"]]
print("während der Prüfung:", ids, d["pruefung"]); assert "SzeneE" not in ids and d["pruefung"]["aktiv"] >= 1' || fail=1
warte 5; sleep 1
curl -s -XPOST $A/poll >/dev/null; warte 6
curl -s $A/state | python3 -c '
import json,sys
d=json.load(sys.stdin)
print("last_error:", d["last_error"])
hits=[(h["clip"]["id"], h.get("auch", 0)) for h in d["hits"]]
rec={r["clip"]["id"]: ((r.get("doppelt_von") or {}).get("id"), bool(r.get("stage2"))) for r in d["recent"]}
print("Treffer:", hits); print("Verlauf:", rec)
assert sorted(hits) == [("Spaeter", 0), ("SzeneC", 4)], hits
assert rec["SzeneA"] == ("SzeneC", False) and rec["SzeneB"] == ("SzeneC", False) and rec["SzeneE"] == ("SzeneC", False), rec
assert rec["SzeneC"] == (None, True) and rec["Spaeter"] == (None, True), rec
assert rec["Weiter"] == ("SzeneC", True), rec
assert "Uralt" not in rec and all(h != "Uralt" for h, _ in hits), "Clip aus altem Stream wurde aufgenommen"
' || fail=1
grep -q "1 Clips aus alten Streams übersprungen" "$T/server.log" || { echo "alter Stream nicht aussortiert"; fail=1; }
grep -q "Uralt" "$T/haiku.txt" 2>/dev/null && { echo "Haiku hat den alten Clip gesehen"; fail=1; }
echo "--- Sonnet-Prompts"
n=$(grep -c "=====" "$T/sonnet.txt"); echo "Sonnet-Aufrufe: $n"; [ "$n" = 3 ] || fail=1
# nur der Nachbar bekam die Liste – mit Sonnets eigener Beschreibung, ohne fremden Titel
[ "$(grep -c "gleiche_szene_wie" "$T/sonnet.txt")" -ge 1 ] || { echo "Nachbar-Hinweis fehlt"; fail=1; }
grep -q "1. 37 s davor, 60 s lang: Streamer singt stark den ganzen Song" "$T/sonnet.txt" || { echo "Nachbar-Text fehlt"; fail=1; }
grep -q "Diese Szene haben noch 2 weitere Zuschauer geclippt (30 s, 30 s)" "$T/sonnet.txt" || { echo "Hinweis fehlt"; fail=1; }
grep -q "SzeneA\|Titel SzeneB" "$T/sonnet.txt" && { echo "fremde Titel im Hinweis"; fail=1; }
# zwei verschiedene Szenen (SzeneC, Spaeter) laufen gleichzeitig, Clips derselben Szene nie
echo "gleichzeitig (jetzt hoch): $(cat "$T/parallel.txt")"; [ "$(cut -d' ' -f2 "$T/parallel.txt")" = 2 ] || fail=1
kill $BP $TP 2>/dev/null
[ $fail = 0 ] && echo "OK" || { echo "FEHLER"; tail -20 "$T/server.log"; }
exit $fail
