#!/usr/bin/env python3
"""Nachbau von NVIDIAs gehostetem Riva-ASR (gRPC, ohne TLS) für e2e-untertitel.sh.
STUB_RIVA=gut (Wörter mit Zeiten) | ohne_zeiten (nur Text) | limit (RESOURCE_EXHAUSTED).
Kurzer Ton (Probe mit 1 s Stille, < 20 KB FLAC) → immer leere Antwort. Falscher Schlüssel → UNAUTHENTICATED."""
import os
from concurrent import futures

import grpc
from riva.client.proto import riva_asr_pb2 as asr, riva_asr_pb2_grpc as asr_grpc

KEY = "nvapi-test-0123456789abcdef"
MODUS = os.environ.get("STUB_RIVA", "gut")
WOERTER = [(200, 800, "Das"), (1000, 1500, "fuck"), (1600, 2200, "Alter.")]


class Stub(asr_grpc.RivaSpeechRecognitionServicer):
    def Recognize(self, req, ctx):
        meta = dict(ctx.invocation_metadata())
        if meta.get("authorization") != "Bearer " + KEY or not meta.get("function-id"):
            ctx.abort(grpc.StatusCode.UNAUTHENTICATED, "falscher Schlüssel")
        assert req.config.enable_word_time_offsets and req.config.sample_rate_hertz == 16000
        print("Anfrage:", len(req.audio), "Bytes, Sprache", req.config.language_code, flush=True)
        if len(req.audio) < 20000:
            return asr.RecognizeResponse()
        if MODUS == "limit":
            ctx.abort(grpc.StatusCode.RESOURCE_EXHAUSTED, "zu viele Anfragen")
        alt = asr.SpeechRecognitionAlternative(transcript="Das fuck Alter.")
        if MODUS == "gut":
            alt.words.extend(asr.WordInfo(start_time=a, end_time=b, word=w) for a, b, w in WOERTER)
        return asr.RecognizeResponse(results=[asr.SpeechRecognitionResult(alternatives=[alt], audio_processed=4.0)])


s = grpc.server(futures.ThreadPoolExecutor(max_workers=4))
asr_grpc.add_RivaSpeechRecognitionServicer_to_server(Stub(), s)
s.add_insecure_port("127.0.0.1:50077")
s.start()
s.wait_for_termination()
