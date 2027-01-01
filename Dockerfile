# ---- tts: Piper + voices + ffmpeg ------------------------------------------
FROM python:3.12-slim-bookworm AS tts
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && pip install --no-cache-dir piper-tts
ARG VOICES="es/es_MX/claude/high/es_MX-claude-high fr/fr_FR/siwis/medium/fr_FR-siwis-medium"
RUN mkdir -p /voices && for v in $VOICES; do \
      name=$(basename "$v"); \
      curl -fsSL -o "/voices/$name.onnx" "https://huggingface.co/rhasspy/piper-voices/resolve/main/$v.onnx"; \
      curl -fsSL -o "/voices/$name.onnx.json" "https://huggingface.co/rhasspy/piper-voices/resolve/main/$v.onnx.json"; \
    done

# ---- build: server binary + web app ----------------------------------------
FROM rust:1-bookworm AS build
ARG TRUNK_VERSION=0.22.2
RUN rustup target add wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-x86_64-unknown-linux-gnu.tar.gz" \
    | tar -xz -C /usr/local/bin trunk
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY core core
COPY server server
COPY app app
RUN cargo build --release -p lingo-server \
 && cp target/release/lingo-server /usr/local/bin/lingo-server
RUN cd app && trunk build --release --dist /dist

# ---- runtime ----------------------------------------------------------------
FROM tts
COPY --from=build /usr/local/bin/lingo-server /usr/local/bin/lingo-server
COPY --from=build /dist /app/dist
COPY outline /app/outline
# A proxy on the Docker host, such as cloudflared, connects through the
# container's gateway.
ENV LINGO_BIND=0.0.0.0:3300 \
    LINGO_TRUSTED_PROXIES=127.0.0.1,::1,gateway \
    LINGO_DATA_DIR=/data \
    LINGO_OUTLINE_DIR=/app/outline \
    LINGO_STATIC_DIR=/app/dist \
    LINGO_BACKUP_DIR=/backups \
    PIPER_VOICE_ES=/voices/es_MX-claude-high.onnx \
    PIPER_VOICE_FR=/voices/fr_FR-siwis-medium.onnx \
    HOME=/tmp
EXPOSE 3300
CMD ["lingo-server"]
