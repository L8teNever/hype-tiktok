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

# 2) Laufzeit: Node + Claude Code CLI (Bewertungen laufen über das Claude-Abo, kein API-Key)
#    + ffmpeg/yt-dlp für die TikTok-Videos (yt-dlp wird beim Start nach /data/bin kopiert und aktualisiert sich dort selbst)
FROM node:22-bookworm-slim
ARG CLAUDE_CODE_VERSION=latest
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini curl ffmpeg python3 fonts-dejavu-core \
 && npm install -g @anthropic-ai/claude-code@${CLAUDE_CODE_VERSION} \
 && curl -fsSL -o /usr/local/bin/yt-dlp https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp \
 && chmod 755 /usr/local/bin/yt-dlp \
 && npm cache clean --force \
 && rm -rf /var/lib/apt/lists/*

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
