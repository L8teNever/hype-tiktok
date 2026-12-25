#!/usr/bin/env bash
# VPN-Test ohne FritzBox: eine zweite wireproxy-Instanz spielt die FritzBox (WireGuard-Server auf 127.0.0.1:51820)
# und reicht stub-studio + eine IP-Antwort nur IM Tunnel unter 10.66.0.1 weiter. Klappt der Login, ging der
# Browser also wirklich durch den Tunnel. Danach „FritzBox aus“ → es muss abgebrochen werden.
# Voraussetzung: cargo build, wireproxy (WIREPROXY_BIN), node + playwright in /opt/tiktok-web, openssl, curl.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WP=${WIREPROXY_BIN:-wireproxy}
T=$(mktemp -d)
mkdir -p "$T/data"
key() { openssl genpkey -algorithm X25519 -outform DER | tail -c 32 | base64; }
pub() { echo "$1" | base64 -d | cat <(printf '\x30\x2e\x02\x01\x00\x30\x05\x06\x03\x2b\x65\x6e\x04\x22\x04\x20') - |
  openssl pkey -inform DER -pubout -outform DER | tail -c 32 | base64; }
SK=$(key); CK=$(key); SP=$(pub "$SK"); CP=$(pub "$CK")

cat > "$T/fritz.conf" <<EOF
[Interface]
PrivateKey = $SK
Address = 10.66.0.1/32
ListenPort = 51820

[Peer]
PublicKey = $CP
AllowedIPs = 10.66.0.2/32

[TCPServerTunnel]
ListenPort = 9911
Target = 127.0.0.1:9911

[TCPServerTunnel]
ListenPort = 9912
Target = 127.0.0.1:9912
EOF
# so sieht der Export einer FritzBox aus
cat > "$T/client.conf" <<EOF
[Interface]
PrivateKey = $CK
Address = 10.66.0.2/24,fd00::2/64
DNS = 10.66.0.1,fd00::1
DNS = fritz.box

[Peer]
PublicKey = $SP
AllowedIPs = 10.66.0.0/24,0.0.0.0/0,fd00::/64,::/0
Endpoint = 127.0.0.1:51820
PersistentKeepalive = 25
EOF

"$WP" -s -c "$T/fritz.conf" & FP=$!
python3 -c '
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        s.send_response(200); s.end_headers(); s.wfile.write(b"203.0.113.7")
    def log_message(s, *a): pass
http.server.HTTPServer(("127.0.0.1", 9912), H).serve_forever()' & EP=$!
cp "$ROOT/scripts/tiktok-web.mjs" /opt/tiktok-web/tiktok-web.mjs
node "$ROOT/scripts/test/stub-studio.mjs" >/dev/null & SS=$!

export APP_PASSWORD= DATA_DIR="$T/data" PORT=18081 TWITCH_CLIENT_ID= TWITCH_CLIENT_SECRET= WIREPROXY_BIN="$WP"
export VPN_CHECK_URL=http://10.66.0.1:9912/ VPN_SOCKS_PORT=25399
export TIKTOK_WEB_CMD="env TT_BASE_URL=http://10.66.0.1:9911 TT_HEADLESS=1 node /opt/tiktok-web/tiktok-web.mjs"
"$ROOT/target/debug/hype-tiktok" > "$T/server.log" 2>&1 & BP=$!
sleep 2
A=http://127.0.0.1:18081/api
put() { python3 -c 'import json,sys; print(json.dumps({"config": open(sys.argv[1]).read()}))' "$1" | curl -s -XPUT $A/vpn -H 'content-type: application/json' -d @-; echo; }
# Prüfung läuft im Hintergrund → warten, bis sie fertig ist
settle() { for i in $(seq 1 40); do curl -s $A/vpn | grep -q '"busy":true' || break; sleep 1; done; curl -s $A/vpn; echo; }

echo "--- ohne VPN"; curl -s $A/vpn; echo
sed 's/,0.0.0.0\/0//' "$T/client.conf" > "$T/bad.conf"
echo "--- ohne 0.0.0.0/0"; put "$T/bad.conf"
echo "--- FritzBox-Export"; put "$T/client.conf"; settle
echo "--- Datei"; stat -c '%a %n' "$T/data/wireproxy.conf"
echo "--- Login durch den Tunnel"; curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut; x=y"}'; echo
echo "--- FritzBox aus"; kill $FP; wait $FP 2>/dev/null
s=$(date +%s)
curl -s -XPOST $A/tiktok/web/login -H 'content-type: application/json' -d '{"cookie":"sessionid=gut; x=y"}'; echo " ($(( $(date +%s) - s )) s)"
echo "--- Status"; curl -s $A/vpn; echo
echo "--- Entfernen"; curl -s -XDELETE $A/vpn; echo; ls "$T/data" | tr '\n' ' '; echo
for k in "$CK" "$SK"; do grep -qF "$k" "$T/server.log" && echo "!!! Schlüssel im Log"; done
grep -iE "warn|error" "$T/server.log" | tail -5
kill $BP $EP $SS 2>/dev/null
pkill -x wireproxy  # bei SIGTERM bleibt der Tunnel-Prozess sonst übrig (im Container endet er mit)
true
