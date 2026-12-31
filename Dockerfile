FROM rust:1.101.0-slim-trixie@sha256:80ef3a39857119e38e07dec5b547e64e0834a0454a94786fd3b4addf82d18f97 AS build
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /src

# TinyASR's source and its models, from a fixed commit (git checks their hashes against it)
ARG TINYASR_REV=c2e03f26442ab2e4b9e14c3919a85eede2f86d84
ARG MODELS="pl-cs-sk en-ru-uk"
RUN git init -q vendor/tinyasr && cd vendor/tinyasr \
    && git remote add origin https://github.com/dkaraush/tinyasr.git \
    && git sparse-checkout set --no-cone /Cargo.toml /README.md /LICENSE /src/ \
        /models/silero_vad.onnx.gz /models/tinylid.bin.gz $(printf '/models/%s.tzf.gz ' $MODELS) \
    && git fetch -q --depth 1 --filter=blob:none origin "$TINYASR_REV" \
    && git checkout -q FETCH_HEAD \
    && mkdir -p /models/asr \
    && for m in $MODELS; do gunzip -c "models/$m.tzf.gz" > "/models/asr/$m.tzf" || exit 1; done \
    && for f in silero_vad.onnx tinylid.bin; do gunzip -c "models/$f.gz" > "/models/$f" || exit 1; done

# our changes to TinyASR; the build stops here if one no longer fits a newer TINYASR_REV
COPY patches ./patches
RUN cd vendor/tinyasr && git apply --verbose ../../patches/*.patch

COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo test --release --locked && cargo build --release --locked

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
COPY --from=build /src/target/release/wyoming-tinyasr /usr/bin/wyoming-tinyasr
COPY --from=build /models /models
# less memory kept after several requests at once
ENV MALLOC_ARENA_MAX=2
EXPOSE 10300
ENTRYPOINT ["/usr/bin/wyoming-tinyasr", "--model", "/models/asr", "--vad", "/models/silero_vad.onnx", "--detector", "/models/tinylid.bin"]
