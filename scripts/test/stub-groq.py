#!/usr/bin/env python3
"""Nachbau von Groqs /audio/transcriptions für e2e-untertitel.sh (Port 9933).
STUB_GROQ=gut (Wörter mit Zeiten) | ohne_zeiten (nur Text) | limit (429 mit retry-after).
Kurzer Ton (Probe mit 1 s Stille, < 20 KB) → leere Antwort. Falscher Schlüssel → 401."""
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

KEY = "gsk_test0123456789abcdefgh"
MODUS = os.environ.get("STUB_GROQ", "gut")
WOERTER = [(0.2, 0.8, " Das"), (1.0, 1.5, " fuck"), (1.6, 2.2, " Alter.")]


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def antwort(self, code, daten, kopf=()):
        b = json.dumps(daten).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b)))
        for k, v in kopf:
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(b)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        if self.path != "/audio/transcriptions":
            return self.antwort(404, {"error": {"message": "unbekannt"}})
        if self.headers.get("authorization") != "Bearer " + KEY:
            return self.antwort(401, {"error": {"message": "Invalid API Key"}})
        assert b'name="timestamp_granularities[]"\r\n\r\nword' in body and b"verbose_json" in body and b"fLaC" in body
        sprache = b'name="language"\r\n\r\nde' in body
        print("Anfrage:", len(body), "Bytes, Sprache de:", sprache, flush=True)
        if len(body) < 20000:
            return self.antwort(200, {"text": "", "words": []})
        if MODUS == "limit":
            return self.antwort(429, {"error": {"message": "Rate limit reached"}}, [("retry-after", "120")])
        d = {"text": " Das fuck Alter."}
        if MODUS == "gut":
            d["words"] = [{"word": w, "start": a, "end": b} for a, b, w in WOERTER]
        self.antwort(200, d)


HTTPServer(("127.0.0.1", 9933), H).serve_forever()
