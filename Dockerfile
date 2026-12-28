# hype-tiktok – Rust-Backend + Web-Seite + Claude-Code-CLI in einem Image.
# 1) Rust bauen
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# Abhängigkeiten vorab bauen (Docker-Cache), dann der echte Code
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src
COPY src ./src
COPY web ./web
RUN touch src/main.rs && cargo build --release --locked

# 1b) whisper.cpp (Ton der Clips → Text für die Sonnet-Prüfung), statisch, ohne CPU-Sonderbefehle des Build-Rechners
FROM debian:bookworm-slim AS whisper
ARG WHISPER_VERSION=v1.7.6
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake git ca-certificates curl \
 && git clone --depth 1 --branch ${WHISPER_VERSION} https://github.com/ggml-org/whisper.cpp /w \
 && cmake -S /w -B /w/build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF \
      -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF \
 && cmake --build /w/build -j --config Release --target whisper-cli \
 && mkdir -p /out && cp /w/build/bin/whisper-cli /out/ \
 && curl -fsSL -o /out/ggml-base.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin

# 2) Laufzeit: Node + Claude Code CLI (Bewertungen laufen über das Claude-Abo, kein API-Key)
#    + ffmpeg/yt-dlp für die TikTok-Videos (yt-dlp wird beim Start nach /data/bin kopiert und aktualisiert sich dort selbst)
FROM node:22-bookworm-slim
ARG CLAUDE_CODE_VERSION=latest
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini curl ffmpeg python3 python3-pip fonts-dejavu-core libcairo2 bzip2 \
 && pip3 install --no-cache-dir --break-system-packages nvidia-riva-client==2.29.0 pillow cairocffi sherpa-onnx==2.0.4 numpy \
 && mkdir -p /opt/hype/sprecher && cd /opt/hype/sprecher \
 && curl -fsSL -o seg.tar.bz2 https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2 \
 && curl -fsSL -o stimme.onnx https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx \
 && echo "24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488  seg.tar.bz2" | sha256sum -c - \
 && echo "f1ee61be04000b50392a63442e5dd9feaea7e81dddd494d3647cf1c3d88a1498  stimme.onnx" | sha256sum -c - \
 && tar xjf seg.tar.bz2 sherpa-onnx-pyannote-segmentation-3-0/model.onnx \
 && mv sherpa-onnx-pyannote-segmentation-3-0/model.onnx segmentierung.onnx && rm -rf seg.tar.bz2 sherpa-onnx-pyannote-segmentation-3-0 && cd / \
 && npm install -g @anthropic-ai/claude-code@${CLAUDE_CODE_VERSION} \
 && curl -fsSL -o /usr/local/bin/yt-dlp https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp \
 && chmod 755 /usr/local/bin/yt-dlp \
 && npm cache clean --force \
 && rm -rf /var/lib/apt/lists/*

# 3) Browser-Upload zu TikTok (inoffiziell): Playwright + Chromium, sichtbar in einem virtuellen Bildschirm (xvfb)
ENV PLAYWRIGHT_BROWSERS_PATH=/opt/pw
WORKDIR /opt/tiktok-web
RUN apt-get update \
 && apt-get install -y --no-install-recommends xvfb xauth \
 && echo '{"name":"tiktok-web","private":true,"type":"module"}' > package.json \
 && npm install --omit=dev playwright@1.57.0 \
 && npx playwright install --with-deps chromium \
 && chmod -R a+rX /opt/pw /opt/tiktok-web \
 && npm cache clean --force \
 && rm -rf /var/lib/apt/lists/*
COPY scripts/tiktok-web.mjs /opt/tiktok-web/tiktok-web.mjs
COPY scripts/youtube-web.mjs /opt/tiktok-web/youtube-web.mjs
COPY assets/outro.mp4 /opt/hype/outro.mp4
COPY assets/intro-spoiler.mp4 /opt/hype/intro-spoiler.mp4
COPY scripts/nvidia-asr.py /opt/hype/nvidia-asr.py
COPY scripts/sprecher.py /opt/hype/sprecher.py
COPY scripts/marker /opt/hype/marker
WORKDIR /

# 4) VPN nur für den TikTok-Browser: wireproxy (WireGuard im Userspace → SOCKS5, kein NET_ADMIN, Host bleibt unberührt)
ARG WIREPROXY_VERSION=v1.1.3
ARG WIREPROXY_SHA256=e88c1d090740373fc606c1bafd81d9a5eadc642cce5667616e20e9d7a444f51c
RUN curl -fsSL -o /tmp/wp.tgz https://github.com/windtf/wireproxy/releases/download/${WIREPROXY_VERSION}/wireproxy_linux_amd64.tar.gz \
 && echo "${WIREPROXY_SHA256}  /tmp/wp.tgz" | sha256sum -c - \
 && tar -xzf /tmp/wp.tgz -C /usr/local/bin wireproxy \
 && chmod 755 /usr/local/bin/wireproxy \
 && rm /tmp/wp.tgz

COPY --from=whisper /out/whisper-cli /usr/local/bin/whisper-cli
COPY --from=whisper /out/ggml-base.bin /opt/whisper/ggml-base.bin
COPY --from=build /src/target/release/hype-tiktok /usr/local/bin/hype-tiktok

# ohne Root; /data ist das Volume (Claude-Login, Einstellungen, Treffer)
RUN mkdir -p /data && chown -R node:node /data
USER node
ENV DATA_DIR=/data PORT=8080 HOME=/home/node
VOLUME /data
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8080/api/health || exit 1

ENTRYPOINT ["tini", "--"]
CMD ["hype-tiktok"]
