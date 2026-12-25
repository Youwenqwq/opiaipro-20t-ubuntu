#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOOT_HEAD="${BOOT_HEAD:-$REPO_DIR/vendor/boot_head.bin}"
P2_EXT4="${P2_EXT4:-$REPO_DIR/out/p2.ext4}"
OUT_IMG="${OUT_IMG:-$REPO_DIR/out/opiaipro_20t_ubuntu24.04_minimal_arm64.img}"
COMPRESS="${COMPRESS:-0}"

P2_START_SECTOR=561152

if [ ! -f "$BOOT_HEAD" ] || [ ! -f "$P2_EXT4" ]; then
    echo "Missing $BOOT_HEAD or $P2_EXT4" >&2
    exit 1
fi

# Extract exact PARTUUID expected by vendor boot_head.bin (differs between official desktop/minimal images)
P2_PARTUUID="${P2_PARTUUID:-$(grep -aoE 'PARTUUID=[0-9a-fA-F-]+' "$BOOT_HEAD" | head -n 1 | cut -d= -f2 || true)}"
if [ -z "$P2_PARTUUID" ]; then
    echo "Error: failed to detect PARTUUID from $BOOT_HEAD" >&2
    exit 1
fi
echo "==> Detected root PARTUUID from boot_head.bin: $P2_PARTUUID"

mkdir -p "$(dirname "$OUT_IMG")"

P2_BYTES=$(stat -c%s "$P2_EXT4")
P2_SECTORS=$(( (P2_BYTES + 511) / 512 ))
TOTAL_SECTORS=$(( P2_START_SECTOR + P2_SECTORS + 2048 ))
TOTAL_BYTES=$(( TOTAL_SECTORS * 512 ))

echo "==> Assembling $OUT_IMG ($(( TOTAL_BYTES / 1024 / 1024 )) MiB)"
rm -f "$OUT_IMG"
truncate -s "$TOTAL_BYTES" "$OUT_IMG"

dd if="$BOOT_HEAD" of="$OUT_IMG" bs=512 conv=notrunc status=progress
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
