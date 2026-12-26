#!/usr/bin/env python3
"""Untertitel über NVIDIAs gehostetes Whisper (build.nvidia.com, Riva-gRPC).

Aufruf: nvidia-asr.py <ton.flac> <ziel.srt>   (Ton: FLAC, 16 kHz, mono)
Umgebung: NVIDIA_API_KEY (Pflicht, nie ausgeben), NVIDIA_ASR_SERVER, NVIDIA_ASR_FUNCTION,
          NVIDIA_ASR_SPRACHE ("multi" = automatisch), NVIDIA_ASR_SSL (1/0, 0 nur für den Test-Stub).
Ausgabe: SRT mit einem Wort je Block (wie whisper.cpp -ml 1 -sow), Zeiten aus den Wort-Offsets.
Exit: 0 ok · 2 Anfragelimit · 3 keine Wortzeiten · 1 sonstiger Fehler. Auf stderr nur eine kurze Zeile ohne Schlüssel.
"""
import os
import sys

TIMEOUT_S = 150


def fehler(code, text):
    print(text[:200], file=sys.stderr)
    sys.exit(code)


def srt_zeit(ms):
    ms = max(0, int(ms))
    return "%02d:%02d:%02d,%03d" % (ms // 3600000, ms // 60000 % 60, ms // 1000 % 60, ms % 1000)


def main():
    if len(sys.argv) != 3:
        fehler(1, "Aufruf: nvidia-asr.py <ton.flac> <ziel.srt>")
    key = os.environ.get("NVIDIA_API_KEY", "").strip()
    if not key:
        fehler(1, "kein Schlüssel")
    server = os.environ.get("NVIDIA_ASR_SERVER") or "grpc.nvcf.nvidia.com:443"
    funktion = os.environ.get("NVIDIA_ASR_FUNCTION") or "b702f636-f60c-4a3d-a6f4-f3568c13bd7d"
    sprache = os.environ.get("NVIDIA_ASR_SPRACHE") or "multi"
    ssl = os.environ.get("NVIDIA_ASR_SSL", "1") != "0"
    try:
        import grpc
        from riva.client.proto import riva_asr_pb2 as asr, riva_audio_pb2 as audio, riva_asr_pb2_grpc as asr_grpc
    except Exception:
        fehler(1, "nvidia-riva-client fehlt")
    with open(sys.argv[1], "rb") as f:
        daten = f.read()

    opts = [("grpc.max_send_message_length", 64 << 20), ("grpc.max_receive_message_length", 64 << 20)]
    kanal = grpc.secure_channel(server, grpc.ssl_channel_credentials(), opts) if ssl else grpc.insecure_channel(server, opts)
    stub = asr_grpc.RivaSpeechRecognitionStub(kanal)
    cfg = asr.RecognitionConfig(
        encoding=audio.AudioEncoding.FLAC,
        sample_rate_hertz=16000,
        audio_channel_count=1,
        language_code=sprache,
        max_alternatives=1,
        enable_automatic_punctuation=True,
        enable_word_time_offsets=True,
        verbatim_transcripts=False,
    )
    meta = [("function-id", funktion), ("authorization", "Bearer " + key)]
    try:
        antwort = stub.Recognize(asr.RecognizeRequest(config=cfg, audio=daten), metadata=meta, timeout=TIMEOUT_S)
    except grpc.RpcError as e:
        code = e.code() if hasattr(e, "code") else None
        name = code.name if code else "UNBEKANNT"
        if name == "RESOURCE_EXHAUSTED":
            fehler(2, "Anfragelimit erreicht")
        fehler(1, "NVIDIA-Fehler " + name)
    finally:
        kanal.close()

    woerter, text_da = [], False
    for r in antwort.results:
        if not r.alternatives:
            continue
        alt = r.alternatives[0]
        if alt.transcript.strip():
            text_da = True
        for w in alt.words:
            wort = " ".join(w.word.split())
            if wort and w.end_time >= w.start_time:
                woerter.append((w.start_time, w.end_time, wort))
    if text_da and not woerter:
        fehler(3, "keine Wortzeiten")
    woerter.sort(key=lambda x: x[0])
    with open(sys.argv[2], "w", encoding="utf-8") as f:
        for i, (a, b, wort) in enumerate(woerter, 1):
            f.write("%d\n%s --> %s\n%s\n\n" % (i, srt_zeit(a), srt_zeit(b), wort))
    print("%d Wörter" % len(woerter), file=sys.stderr)


if __name__ == "__main__":
    main()
