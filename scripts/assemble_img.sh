#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KERNEL_PROFILE="${KERNEL_PROFILE:-vendor-5.10}"
UBUNTU_SERIES="${UBUNTU_SERIES:-24.04}"
PATCH_CGROUP_V2="${PATCH_CGROUP_V2:-0}"
BOOT_HEAD="${BOOT_HEAD:-$REPO_DIR/vendor/boot_head.bin}"
P2_EXT4="${P2_EXT4:-$REPO_DIR/out/p2.ext4}"
COMPRESS="${COMPRESS:-0}"

if [ "$KERNEL_PROFILE" = "mainline-7.3" ]; then
    DEFAULT_OUT="$REPO_DIR/out/opiaipro_20t_ubuntu${UBUNTU_SERIES}_linux7.3_arm64.img"
elif [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    DEFAULT_OUT="$REPO_DIR/out/opiaipro_20t_ubuntu${UBUNTU_SERIES}_linux7.3_npu_arm64.img"
else
    DEFAULT_OUT="$REPO_DIR/out/opiaipro_20t_ubuntu${UBUNTU_SERIES}_minimal_arm64.img"
fi
OUT_IMG="${OUT_IMG:-$DEFAULT_OUT}"

P2_START_SECTOR=561152

if [ ! -f "$BOOT_HEAD" ] || [ ! -f "$P2_EXT4" ]; then
    echo "Missing $BOOT_HEAD or $P2_EXT4" >&2
    exit 1
fi

P2_PARTUUID="${P2_PARTUUID:-$(grep -aoE 'PARTUUID=[0-9a-fA-F-]+' "$BOOT_HEAD" | head -n 1 | cut -d= -f2 || true)}"
if [ -z "$P2_PARTUUID" ]; then
    echo "Error: failed to detect PARTUUID from $BOOT_HEAD" >&2
    exit 1
fi
echo "==> Detected root PARTUUID from boot_head.bin: $P2_PARTUUID"

# Also check separately supplied filesystems before replacing any image.
e2fsck -fn "$P2_EXT4"

mkdir -p "$(dirname "$OUT_IMG")"

P2_BYTES=$(stat -c%s "$P2_EXT4")
P2_SECTORS=$(( (P2_BYTES + 511) / 512 ))
TOTAL_SECTORS=$(( P2_START_SECTOR + P2_SECTORS + 2048 ))
TOTAL_BYTES=$(( TOTAL_SECTORS * 512 ))

BOOT_HEAD_SRC="$BOOT_HEAD"
BOOT_HEAD_TMP=""

if [ "$KERNEL_PROFILE" = "mainline-7.3" ] || [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    out=$REPO_DIR/out
    IMAGE_73=$out/Image-7.3
    DTB_73=$out/hi1910b-orangepi-aipro-20t.dtb
    PACK_PY="$REPO_DIR/profiles/mainline-7.3/pack_image.py"
    if ! "$REPO_DIR/scripts/image-revision.sh" | cmp -s "$out/image.rev" -; then
        echo "Image builder changed; rebuild the mainline image." >&2
        exit 1
    fi
    # Check the exact expected set, not just the entries left in a manifest.
    EXPECTED_FILES=("${IMAGE_73##*/}" "${DTB_73##*/}" kernel.rev)
    if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
        EXPECTED_FILES+=(modules-7.3.tar.gz)
    fi
    if ! (cd "$out" && sha256sum "${EXPECTED_FILES[@]}") | cmp -s "$out/kernel.sha256" -; then
        echo "Kernel or DTB checksum mismatch; rebuild the kernel pair." >&2
        exit 1
    fi
    for marker in image.rev kernel.rev kernel.sha256; do
        if ! debugfs -R "cat /usr/share/hi1910b/$marker" "$P2_EXT4" 2>/dev/null | cmp -s "$out/$marker" -; then
            echo "Rootfs $marker mismatch; rebuild the mainline rootfs." >&2
            exit 1
        fi
    done
    echo "==> Packing mainline Linux 7.3 Image & DTB into primary boot slots (backup slot untouched)"
    UIMG_TMP="$REPO_DIR/out/uimage-mainline.bin"
    DTIMG_TMP="$REPO_DIR/out/dtimg-mainline.bin"
    python3 "$PACK_PY" pack-uimage --template "$BOOT_HEAD" --input "$IMAGE_73" --output "$UIMG_TMP"
    python3 "$PACK_PY" pack-dtimg  --template "$BOOT_HEAD" --input "$DTB_73"   --output "$DTIMG_TMP"

    BOOT_HEAD_TMP="$REPO_DIR/out/boot_head_mainline.bin"
    cp "$BOOT_HEAD" "$BOOT_HEAD_TMP"
    dd if="$UIMG_TMP"  of="$BOOT_HEAD_TMP" bs=1M seek=16 conv=notrunc status=none
    dd if="$DTIMG_TMP" of="$BOOT_HEAD_TMP" bs=1M seek=56 conv=notrunc status=none
    python3 "$PACK_PY" verify "$BOOT_HEAD_TMP"
    cmp -i $((144 * 1024 * 1024)) -n $((44 * 1024 * 1024)) "$BOOT_HEAD" "$BOOT_HEAD_TMP"
    rm -f "$UIMG_TMP" "$DTIMG_TMP"
    BOOT_HEAD_SRC="$BOOT_HEAD_TMP"
elif [ "$PATCH_CGROUP_V2" = "1" ]; then
    echo "==> Patching dt.img bootargs for cgroup v2 (Ubuntu ${UBUNTU_SERIES})"
    BOOT_HEAD_TMP="$REPO_DIR/out/boot_head_cgroupv2.bin"
    python3 "$REPO_DIR/scripts/patch_dt_cgroupv2.py" "$BOOT_HEAD" "$BOOT_HEAD_TMP"
    BOOT_HEAD_SRC="$BOOT_HEAD_TMP"
fi

echo "==> Assembling $OUT_IMG ($(( TOTAL_BYTES / 1024 / 1024 )) MiB)"
rm -f "$OUT_IMG"
truncate -s "$TOTAL_BYTES" "$OUT_IMG"

dd if="$BOOT_HEAD_SRC" of="$OUT_IMG" bs=512 conv=notrunc status=progress
[ -n "$BOOT_HEAD_TMP" ] && rm -f "$BOOT_HEAD_TMP"
dd if="$P2_EXT4" of="$OUT_IMG" bs=512 seek="$P2_START_SECTOR" conv=notrunc status=progress

sgdisk -d 3 -d 2 -e \
       -n "2:${P2_START_SECTOR}:$(( P2_START_SECTOR + P2_SECTORS - 1 ))" \
       -t "2:8300" \
       -c "2:primary" \
       -u "2:${P2_PARTUUID}" \
       "$OUT_IMG"

echo "==> Verifying GPT & partition 2"
sgdisk -v "$OUT_IMG"
sgdisk -p "$OUT_IMG"
sgdisk -i 2 "$OUT_IMG"
ls -lh "$OUT_IMG"

if [ "$COMPRESS" = "1" ]; then
    echo "==> Compressing $OUT_IMG with xz -T0"
    xz -T0 -k -f "$OUT_IMG"
    (cd "$(dirname "$OUT_IMG")" && sha256sum "$(basename "$OUT_IMG").xz" > "$(basename "$OUT_IMG").xz.sha256")
    ls -lh "${OUT_IMG}.xz" "${OUT_IMG}.xz.sha256"
fi
