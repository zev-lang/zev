# Stage 1: Build the Zev compiler
FROM rust:alpine AS builder

RUN apk add --no-cache musl-dev

WORKDIR /usr/src/zev
COPY . .

RUN cargo build --release --bin zev

# Stage 2: Minimal runtime image
FROM alpine:latest

LABEL org.opencontainers.image.source=https://github.com/zev-lang/zev
LABEL org.opencontainers.image.description="Zev Programming Language Compiler"
LABEL org.opencontainers.image.licenses="MIT"

# Install clang, lld, and musl dev headers needed for compiling/linking Zev programs
RUN apk add --no-cache clang lld musl-dev

# Copy the compiled compiler binary and standard library from the builder stage
COPY --from=builder /usr/src/zev/target/release/zev /usr/local/bin/zev
COPY --from=builder /usr/src/zev/std /usr/local/std

WORKDIR /workspace

ENTRYPOINT ["zev"]
