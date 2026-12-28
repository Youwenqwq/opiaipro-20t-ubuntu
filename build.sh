#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPRESS=0
APT_MIRROR="${APT_MIRROR:-}"
RELEASE_SERIES="${UBUNTU_SERIES:-24.04}"
KERNEL_PROFILE="${KERNEL_PROFILE:-vendor-5.10}"
KERNEL_SRC="${KERNEL_SRC:-}"
KERNEL_REF="${KERNEL_REF:-}"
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
        --kernel)
            shift
            KERNEL_PROFILE="${1:-vendor-5.10}"
            ;;
        --kernel=*)
            KERNEL_PROFILE="${1#*=}"
            ;;
        --kernel-src)
            shift
            KERNEL_SRC="${1:?--kernel-src requires a directory}"
            ;;
        --kernel-src=*)
            KERNEL_SRC="${1#*=}"
            : "${KERNEL_SRC:?--kernel-src requires a directory}"
            ;;
        --kernel-ref)
            shift
            KERNEL_REF="${1:?--kernel-ref requires a revision}"
            ;;
        --kernel-ref=*)
            KERNEL_REF="${1#*=}"
            : "${KERNEL_REF:?--kernel-ref requires a revision}"
            ;;
        -h|--help)
            echo "Usage: $0 [official_20250922.img.xz] [--kernel vendor-5.10|mainline-7.3|mainline-7.3-npu] [--release 24.04|26.04] [--compress] [--mirror ustc]"
            echo ""
            echo "Builds a clean, reproducible Ubuntu Minimal image for Orange Pi AI Pro 20T."
            echo ""
            echo "Options:"
            echo "  --kernel vendor-5.10|mainline-7.3|mainline-7.3-npu"
            echo "                                      Kernel profile (aliases: 5.10, npu, 7.3, mainline, 7.3-npu, mainline-npu; default: vendor-5.10)"
            echo "  --kernel-src <dir>                  Use a local linux-hi1910b checkout (mainline-7.3* only)"
            echo "  --kernel-ref <ref>                  Override the pinned kernel commit, or verify --kernel-src"
            echo "  --release 24.04|26.04               Ubuntu LTS series (default: 24.04)"
            echo "  --mirror ustc                       Use USTC mirror during build (restored in final image)"
            echo "  --compress                          Produce .img.xz and .sha256"
            exit 0
            ;;
        *) OFFICIAL_IMG="$1" ;;
    esac
    shift
done

case "$KERNEL_PROFILE" in
    vendor-5.10|5.10|npu)
        KERNEL_PROFILE="vendor-5.10"
        ;;
    mainline-7.3|7.3|mainline)
        KERNEL_PROFILE="mainline-7.3"
        ;;
    mainline-7.3-npu|7.3-npu|mainline-npu)
        KERNEL_PROFILE="mainline-7.3-npu"
        ;;
    *)
        echo "Error: unsupported --kernel '$KERNEL_PROFILE' (supported: vendor-5.10, mainline-7.3, mainline-7.3-npu)" >&2
        exit 1
        ;;
esac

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

# 1. Ensure vendor assets (boot_head.bin is needed for both profiles; Ascend bundle only for vendor-5.10)
NEED_EXTRACT=0
if [ ! -f "$REPO_DIR/vendor/boot_head.bin" ]; then
    NEED_EXTRACT=1
elif [ "$KERNEL_PROFILE" = "vendor-5.10" ] && [ ! -f "$REPO_DIR/vendor/ascend-310b1-25.2.0.tar.gz" ]; then
    NEED_EXTRACT=1
fi
if [ "$NEED_EXTRACT" = "1" ]; then
    if [ -z "$OFFICIAL_IMG" ]; then
        echo "Error: vendor/boot_head.bin (and Ascend assets for vendor-5.10) not found." >&2
        echo "Pass path to official 20250922 .img.xz image:" >&2
        echo "  $0 /path/to/opiaipro_20t_ubuntu22.04_minimal_aarch64_20250922.img.xz --kernel $KERNEL_PROFILE --release $RELEASE_SERIES" >&2
        exit 1
    fi
    bash "$REPO_DIR/scripts/extract_vendor.sh" "$OFFICIAL_IMG"
fi

# 2. Resolve the pinned kernel or a clean local override.
if [ "$KERNEL_PROFILE" = "mainline-7.3" ] || [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    image_rev=$("$REPO_DIR/scripts/image-revision.sh")
    export KERNEL_SRC KERNEL_REF
    OUT_DIR="$REPO_DIR/out" KERNEL_PROFILE="$KERNEL_PROFILE" "$REPO_DIR/profiles/mainline-7.3/build_kernel.sh"
    printf '%s\n' "$image_rev" > "$REPO_DIR/out/image.rev"
fi

# 3. Ensure arm64 binfmt emulation is registered on x86_64 hosts
if [ "$(uname -m)" != "aarch64" ]; then
    if ! compgen -G "/proc/sys/fs/binfmt_misc/*arm64*" >/dev/null && ! compgen -G "/proc/sys/fs/binfmt_misc/*aarch64*" >/dev/null; then
        echo "==> Registering arm64 binfmt via tonistiigi/binfmt"
        docker run --rm --privileged tonistiigi/binfmt --install arm64
    fi
fi

# 4. Build p2.ext4 inside a linux/arm64 container
mkdir -p "$REPO_DIR/cache" "$REPO_DIR/out"
echo "==> Building Ubuntu ${UBUNTU_RELEASE} (${KERNEL_PROFILE}) p2.ext4 inside linux/arm64 container"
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
    -e KERNEL_PROFILE="$KERNEL_PROFILE" \
    -v "$REPO_DIR:/work" \
    ubuntu:24.04 \
    bash /work/scripts/build_p2_in_container.sh

# 5. Assemble final bootable image on host (no sudo needed)
KERNEL_PROFILE="$KERNEL_PROFILE" \
UBUNTU_SERIES="$UBUNTU_SERIES" \
PATCH_CGROUP_V2="$PATCH_CGROUP_V2" \
COMPRESS="$COMPRESS" \
    bash "$REPO_DIR/scripts/assemble_img.sh"
