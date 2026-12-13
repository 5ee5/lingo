# Speech recognition for speaking exercises: whisper.cpp's HTTP server on an
# NVIDIA GPU. Only the lingo container talks to it (it isn't published), and
# lingo converts recordings to 16 kHz WAV before sending them.
#
# CUDA 12, not 13: CUDA 13 dropped Pascal cards such as the GTX 10 series.
# CUDA_ARCH is the card's compute capability without the dot (GTX 1070: 61;
# see https://developer.nvidia.com/cuda-gpus).

ARG CUDA_VERSION=12.9.1

FROM nvidia/cuda:${CUDA_VERSION}-devel-ubuntu24.04 AS build
ARG WHISPER_VERSION=v1.9.6
ARG CUDA_ARCH=61
RUN apt-get update \
 && apt-get install -y --no-install-recommends git cmake build-essential ca-certificates \
 && rm -rf /var/lib/apt/lists/*
RUN git clone --depth 1 --branch "${WHISPER_VERSION}" https://github.com/ggml-org/whisper.cpp /src
WORKDIR /src
RUN cmake -B build -DCMAKE_BUILD_TYPE=Release -DGGML_CUDA=ON -DCMAKE_CUDA_ARCHITECTURES="${CUDA_ARCH}" \
      -DBUILD_SHARED_LIBS=OFF -DWHISPER_BUILD_TESTS=OFF \
 && cmake --build build -j"$(nproc)" --target whisper-server

FROM nvidia/cuda:${CUDA_VERSION}-runtime-ubuntu24.04
ARG MODEL=ggml-large-v3-turbo-q8_0.bin
# Voice activity detection: silence comes back empty instead of a made-up
# sentence (Whisper's habit on silent audio).
ARG VAD_MODEL=ggml-silero-v6.2.0.bin
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl ca-certificates libgomp1 \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir /models \
 && curl -fsSL -o "/models/model.bin" "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/${MODEL}" \
 && curl -fsSL -o "/models/vad.bin" "https://huggingface.co/ggml-org/whisper-vad/resolve/main/${VAD_MODEL}"
COPY --from=build /src/build/bin/whisper-server /usr/local/bin/whisper-server
COPY start.sh /usr/local/bin/start-whisper
EXPOSE 8080
# The language is chosen per request. Temperature fallback is off so a
# mumbled recording comes back as what was heard, not a guess.
ENTRYPOINT ["start-whisper"]
CMD ["--language", "auto", "--no-fallback", "--suppress-nst", "--flash-attn", "--vad", "--vad-model", "/models/vad.bin"]
