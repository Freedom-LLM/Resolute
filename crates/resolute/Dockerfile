FROM rust:1.97-slim-bookworm

RUN apt-get update \
 && apt-get install -y --no-install-recommends musl-tools \
 && rm -rf /var/lib/apt/lists/*

ENV CC_x86_64_unknown_linux_musl=musl-gcc \
    AR_x86_64_unknown_linux_musl=ar

WORKDIR /build
COPY . .

RUN rustup target add x86_64-unknown-linux-musl \
 && cargo build --release --locked --target x86_64-unknown-linux-musl
