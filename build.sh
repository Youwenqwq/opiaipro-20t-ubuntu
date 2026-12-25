#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPRESS=0
APT_MIRROR="${APT_MIRROR:-}"
OFFICIAL_IMG=""

while [ $# -gt 0 ]; do
    case "$1" in
        --compress) COMPRESS=1 ;;
        --mirror)
            shift
            APT_MIRROR="${1:-ustc}"
            ;;
        --mirror=*)
            APT_MIRROR="${1#*=}"
            ;;
        -h|--help)
            echo "Usage: $0 [official_20250922.img.xz] [--compress] [--mirror ustc]"
            echo ""
            echo "Builds a clean Ubuntu 24.04.5 Minimal image for Orange Pi AI Pro 20T on any Linux host."
            echo "If vendor/ assets are not present, pass the path to an official 20250922 Ubuntu .img.xz image."
            echo "Use --mirror ustc to speed up apt downloads during build (restored to official Ubuntu sources in final image)."
            exit 0
            ;;
        *) OFFICIAL_IMG="$1" ;;
    esac
    shift
done

# 1. Extract vendor assets from official image if not yet extracted
if [ ! -f "$REPO_DIR/vendor/boot_head.bin" ] || [ ! -f "$REPO_DIR/vendor/ascend-310b1-25.2.0.tar.gz" ]; then
    if [ -z "$OFFICIAL_IMG" ]; then
        echo "Error: vendor/ assets not found. Pass path to official 20250922 .img.xz image:" >&2
        echo "  $0 /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz [--compress]" >&2
        exit 1
    fi
    bash "$REPO_DIR/scripts/extract_vendor.sh" "$OFFICIAL_IMG"
fi

# 2. Ensure arm64 binfmt emulation is registered on x86_64 hosts
if [ "$(uname -m)" != "aarch64" ]; then
    if ! compgen -G "/proc/sys/fs/binfmt_misc/*arm64*" >/dev/null && ! compgen -G "/proc/sys/fs/binfmt_misc/*aarch64*" >/dev/null; then
        echo "==> Registering arm64 binfmt via tonistiigi/binfmt"
        docker run --rm --privileged tonistiigi/binfmt --install arm64
    fi
fi

# 3. Build p2.ext4 (and opiai_hwmon.ko from source) inside a linux/arm64 container
mkdir -p "$REPO_DIR/cache" "$REPO_DIR/out"
echo "==> Building Ubuntu 24.04.5 minimal p2.ext4 inside linux/arm64 container"
docker run --rm --privileged \
    --network host \
    --platform linux/arm64 \
    -e APT_MIRROR="$APT_MIRROR" \
    -v "$REPO_DIR:/work" \
    ubuntu:24.04 \
    bash /work/scripts/build_p2_in_container.sh

# 4. Assemble final bootable image on host (no sudo needed)
COMPRESS="$COMPRESS" bash "$REPO_DIR/scripts/assemble_img.sh"
