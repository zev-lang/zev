# syntax=docker/dockerfile:1

ARG RUST_VERSION=1.101-alpine3.25
ARG ALPINE_VERSION=3.25

# Stage 1: Build the Zev compiler (pure Rust std, zero external crates)
FROM rust:${RUST_VERSION} AS builder

WORKDIR /usr/src/zev
COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/usr/src/zev/target \
    cargo build --release --locked && \
    cp target/release/zev /usr/local/bin/zev

# Stage 2: Minimal runtime image (no C compiler or libc needed for standalone Zev outputs)
FROM alpine:${ALPINE_VERSION}

LABEL org.opencontainers.image.source=https://github.com/zev-lang/zev
LABEL org.opencontainers.image.description="Zev Programming Language"
LABEL org.opencontainers.image.licenses="MIT"

RUN addgroup -S zev && \
    adduser -S -G zev -h /home/zev zev && \
    mkdir -p /workspace && \
    chown zev:zev /workspace

COPY --from=builder /usr/local/bin/zev /usr/local/bin/zev
COPY --from=builder /usr/src/zev/std /usr/local/share/zev/std
ENV HOME=/tmp

WORKDIR /workspace
USER zev

ENTRYPOINT ["zev"]
