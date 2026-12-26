FROM ubuntu:24.04

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    bc bison build-essential ca-certificates cpio device-tree-compiler flex \
    gcc-aarch64-linux-gnu git kmod libc6-dev-arm64-cross libelf-dev libssl-dev \
    python3 xz-utils zstd \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace
