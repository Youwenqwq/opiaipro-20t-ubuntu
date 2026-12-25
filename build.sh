#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPRESS=0
APT_MIRROR="${APT_MIRROR:-}"
RELEASE_SERIES="${UBUNTU_SERIES:-24.04}"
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
        --release)
            shift
            RELEASE_SERIES="${1:-24.04}"
            ;;
        --release=*)
            RELEASE_SERIES="${1#*=}"
            ;;
        -h|--help)
            echo "Usage: $0 [official_20250922.img.xz] [--release 24.04|26.04] [--compress] [--mirror ustc]"
            echo ""
            echo "Builds a clean Ubuntu Minimal image (24.04.5 LTS or 26.04.1 LTS) for Orange Pi AI Pro 20T."
            echo "If vendor/ assets are not present, pass the path to an official 20250922 Ubuntu .img.xz image."
            echo "Use --release 26.04 to build Ubuntu 26.04.1 LTS with in-place dt.img cgroup v2 bootargs patching."
            echo "Use --mirror ustc to speed up apt downloads during build (restored to official Ubuntu sources in final image)."
            exit 0
            ;;
        *) OFFICIAL_IMG="$1" ;;
    esac
    shift
done

case "$RELEASE_SERIES" in
    24.04)
        UBUNTU_SERIES="24.04"
        UBUNTU_RELEASE="${UBUNTU_RELEASE:-24.04.5}"
        PATCH_CGROUP_V2=0
        ;;
    26.04)
        UBUNTU_SERIES="26.04"
        UBUNTU_RELEASE="${UBUNTU_RELEASE:-26.04.1}"
        PATCH_CGROUP_V2=1
        ;;
    *)
        echo "Error: unsupported --release '$RELEASE_SERIES' (supported: 24.04, 26.04)" >&2
        exit 1
        ;;
esac

# 1. Extract vendor assets from official image if not yet extracted
if [ ! -f "$REPO_DIR/vendor/boot_head.bin" ] || [ ! -f "$REPO_DIR/vendor/ascend-310b1-25.2.0.tar.gz" ]; then
    if [ -z "$OFFICIAL_IMG" ]; then
        echo "Error: vendor/ assets not found. Pass path to official 20250922 .img.xz image:" >&2
        echo "  $0 /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz [--release 24.04|26.04] [--compress]" >&2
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
echo "==> Building Ubuntu ${UBUNTU_RELEASE} minimal p2.ext4 inside linux/arm64 container"
DOCKER_PROXY_ARGS=()
if [ "$APT_MIRROR" = "ustc" ]; then
    DOCKER_PROXY_ARGS=(-e http_proxy= -e https_proxy= -e HTTP_PROXY= -e HTTPS_PROXY=)
fi
docker run --rm --privileged \
    --network host \
    --platform linux/arm64 \
    "${DOCKER_PROXY_ARGS[@]}" \
    -e APT_MIRROR="$APT_MIRROR" \
    -e UBUNTU_SERIES="$UBUNTU_SERIES" \
    -e UBUNTU_RELEASE="$UBUNTU_RELEASE" \
    -v "$REPO_DIR:/work" \
    ubuntu:24.04 \
    bash /work/scripts/build_p2_in_container.sh

# 4. Assemble final bootable image on host (no sudo needed)
UBUNTU_SERIES="$UBUNTU_SERIES" PATCH_CGROUP_V2="$PATCH_CGROUP_V2" COMPRESS="$COMPRESS" \
    bash "$REPO_DIR/scripts/assemble_img.sh"
