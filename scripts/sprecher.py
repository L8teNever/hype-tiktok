#!/usr/bin/env python3
"""Wer spricht wann? (Sprecher-Erkennung für farbige Untertitel)

Aufruf: sprecher.py TON.wav  (16 kHz, mono, 16 Bit)
Modelle (sherpa-onnx, laufen auf der CPU) im Ordner SPRECHER_MODELLE (Standard /opt/hype/sprecher):
  segmentierung.onnx (pyannote-segmentation-3.0), stimme.onnx (3D-Speaker ERes2Net)
Ausgabe auf stdout: JSON-Liste [{"von": s, "bis": s, "sprecher": 0..}] nach Zeit sortiert.
Exit 0 auch bei „niemand erkannt“ (leere Liste); alles andere = Fehler.
"""
import json
import os
import sys
import wave


def main():
    if len(sys.argv) != 2:
        sys.exit("Aufruf: sprecher.py TON.wav")
    import numpy as np
    import sherpa_onnx

    ordner = os.environ.get("SPRECHER_MODELLE", "/opt/hype/sprecher")
    seg, stimme = os.path.join(ordner, "segmentierung.onnx"), os.path.join(ordner, "stimme.onnx")
    for p in (seg, stimme):
        if not os.path.isfile(p):
            sys.exit("Modell fehlt")
    # höher = vorsichtiger: lieber ein Sprecher zu wenig als einer, der ständig die Farbe wechselt
    schwelle = float(os.environ.get("SPRECHER_SCHWELLE", "0.6"))
    with wave.open(sys.argv[1], "rb") as w:
        if w.getnchannels() != 1 or w.getsampwidth() != 2 or w.getframerate() != 16000:
            sys.exit("Ton muss 16 kHz mono 16 Bit sein")
        ton = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0
    if len(ton) < 16000:
        print("[]")
        return
    cfg = sherpa_onnx.OfflineSpeakerDiarizationConfig(
        segmentation=sherpa_onnx.OfflineSpeakerSegmentationModelConfig(
            pyannote=sherpa_onnx.OfflineSpeakerSegmentationPyannoteModelConfig(model=seg), num_threads=2
        ),
        embedding=sherpa_onnx.SpeakerEmbeddingExtractorConfig(model=stimme, num_threads=2),
        clustering=sherpa_onnx.FastClusteringConfig(num_clusters=-1, threshold=schwelle),
        min_duration_on=0.3,
        min_duration_off=0.5,
    )
    if not cfg.validate():
        sys.exit("Einstellungen ungültig")
    sd = sherpa_onnx.OfflineSpeakerDiarization(cfg)
    teile = sd.process(ton).sort_by_start_time()
    print(json.dumps([{"von": round(float(t.start), 2), "bis": round(float(t.end), 2), "sprecher": int(t.speaker)} for t in teile]))


if __name__ == "__main__":
    main()
