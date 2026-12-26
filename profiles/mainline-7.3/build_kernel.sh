#!/usr/bin/env bash
set -euo pipefail

# Build mainline Linux 7.3 LTS Image + DTB from Youwenqwq/linux-hi1910b
# into out/Image-7.3 and out/hi1910b-orangepi-aipro-20t.dtb.

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
KERNEL_REPO="${LINUX_HI1910B_REPO:-https://github.com/Youwenqwq/linux-hi1910b.git}"
KERNEL_REF="${LINUX_HI1910B_REF:-hi1910b-7.3}"
KERNEL_SRC="${KERNEL_SRC:-$REPO_DIR/build/linux-hi1910b}"
OUT_DIR="${OUT_DIR:-$REPO_DIR/out}"
JOBS="${JOBS:-$(nproc)}"
BUILDER_IMAGE="${KERNEL_DOCKER_IMAGE:-hi1910b-kernel-build:latest}"

while [ $# -gt 0 ]; do
    case "$1" in
        --kernel-src)
            KERNEL_SRC="$2"
            shift 2
            ;;
        --kernel-ref)
            KERNEL_REF="$2"
            shift 2
            ;;
        --jobs|-j)
            JOBS="$2"
            shift 2
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 2
            ;;
    esac
done

mkdir -p "$OUT_DIR" "$REPO_DIR/build"

if [ ! -d "$KERNEL_SRC/.git" ]; then
    echo "==> Shallow cloning $KERNEL_REPO ($KERNEL_REF) into $KERNEL_SRC"
    git clone --depth 1 --branch "$KERNEL_REF" --single-branch "$KERNEL_REPO" "$KERNEL_SRC"
fi

if ! docker image inspect "$BUILDER_IMAGE" >/dev/null 2>&1; then
    echo "==> Building cross-compile container image $BUILDER_IMAGE"
    TMP_DOCKER=$(mktemp -d)
    trap 'rm -rf "$TMP_DOCKER"' EXIT
    cat > "$TMP_DOCKER/Dockerfile" <<'EOF'
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \
    bc bison build-essential ca-certificates cpio flex gcc-aarch64-linux-gnu \
    git kmod libelf-dev libssl-dev make python3 xz-utils \
    && rm -rf /var/lib/apt/lists/*
EOF
    docker build -t "$BUILDER_IMAGE" "$TMP_DOCKER"
fi

mkdir -p "$REPO_DIR/build/kbuild-7.3"
echo "==> Cross-compiling mainline Linux 7.3 Image & DTB (-j$JOBS)"
docker run --rm \
    --user "$(id -u):$(id -g)" \
    -e HOME=/tmp \
    -v "$KERNEL_SRC:/src:ro" \
    -v "$REPO_DIR/build/kbuild-7.3:/kbuild" \
    -v "$OUT_DIR:/out" \
    -w /src \
    "$BUILDER_IMAGE" bash -euo pipefail -c "
        make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=/kbuild hi1910b_defconfig
        make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=/kbuild -j${JOBS} Image hisilicon/hi1910b-orangepi-aipro-20t.dtb
        cp /kbuild/arch/arm64/boot/Image /out/Image-7.3
        cp /kbuild/arch/arm64/boot/dts/hisilicon/hi1910b-orangepi-aipro-20t.dtb /out/hi1910b-orangepi-aipro-20t.dtb
    "

ls -lh "$OUT_DIR/Image-7.3" "$OUT_DIR/hi1910b-orangepi-aipro-20t.dtb"
