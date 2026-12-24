#!/usr/bin/env bash
set -euo pipefail

# Extract vendor/boot_head.bin, vendor/ascend-310b1-25.2.0.tar.gz, and
# vendor/linux-headers-linux-5.10.0_1.0_arm64.deb from an official
# Orange Pi AI Pro 20T Ubuntu 22.04 (20250922, Driver 25.2.0) .img.xz image.

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMG_XZ="${1:-}"
VENDOR_DIR="$REPO_DIR/vendor"

if [ -z "$IMG_XZ" ] || [ ! -f "$IMG_XZ" ]; then
    echo "Usage: $0 <official_20250922.img.xz>" >&2
    exit 1
fi

TMP=$(mktemp -d)
trap 'chmod -R u+w "$TMP" 2>/dev/null || true; rm -rf "$TMP"' EXIT
mkdir -p "$VENDOR_DIR"

echo "==> Decompressing $IMG_XZ"
xzcat "$IMG_XZ" > "$TMP/official.img"

echo "==> Extracting boot_head.bin (first 561152 sectors)"
dd if="$TMP/official.img" of="$VENDOR_DIR/boot_head.bin" bs=512 count=561152 status=none

P2_START=$(sgdisk -i 2 "$TMP/official.img" | awk '/First sector:/ {print $3}')
P2_SIZE=$(sgdisk -i 2 "$TMP/official.img" | awk '/Partition size:/ {print $3}')
dd if="$TMP/official.img" of="$TMP/p2.ext4" bs=512 skip="$P2_START" count="$P2_SIZE" status=none
rm -f "$TMP/official.img"

# Extract vendor kernel headers deb for building pwm_patched.ko from source
if grep -q "Inode:" < <(debugfs -R "stat /opt/linux-headers-linux-5.10.0_1.0_arm64.deb" "$TMP/p2.ext4" 2>/dev/null); then
    echo "==> Extracting linux-headers-linux-5.10.0_1.0_arm64.deb"
    debugfs -R "dump /opt/linux-headers-linux-5.10.0_1.0_arm64.deb $VENDOR_DIR/linux-headers-linux-5.10.0_1.0_arm64.deb" "$TMP/p2.ext4" 2>/dev/null
fi

STAGE="$TMP/stage"
mkdir -p "$STAGE"

extract_path() {
    local p="$1"
    if grep -q "Inode:" < <(debugfs -R "stat $p" "$TMP/p2.ext4" 2>/dev/null); then
        local parent
        parent=$(dirname "$p")
        mkdir -p "$STAGE$parent"
        debugfs -R "rdump $p $STAGE$parent" "$TMP/p2.ext4" 2>/dev/null || \
        debugfs -R "dump $p $STAGE$p" "$TMP/p2.ext4" 2>/dev/null || true
    fi
}

echo "==> Extracting Ascend 310B1 25.2.0 driver assets"
for p in \
    /lib/modules/5.10.0+ \
    /lib/firmware \
    /usr/local/Ascend/driver \
    /usr/local/Ascend/firmware \
    /usr/local/scripts \
    /usr/local/sbin/npu-smi \
    /usr/lib64 \
    /usr/bin/mdc \
    /etc/mdc \
    /usr/bin/boot_tool \
    /usr/bin/gpio_operate \
    /etc/ascend_install.info \
    /etc/hdcBasic.cfg \
    /etc/slog.conf \
    /etc/sys_version.conf \
    /etc/ld.so.conf.d/mind_so.conf \
    /etc/ld.so.conf.d/mdc_hiva_ld.conf \
    /etc/modules-load.d/10-atlas-default.conf \
    /lib/systemd/system/start-davinci.service
do
    extract_path "$p"
done

# Normalize start-davinci.service location and usrmerge /lib -> /usr/lib
if [ -f "$STAGE/lib/systemd/system/start-davinci.service" ]; then
    mkdir -p "$STAGE/etc/systemd/system"
    mv "$STAGE/lib/systemd/system/start-davinci.service" "$STAGE/etc/systemd/system/"
    rmdir -p "$STAGE/lib/systemd/system" 2>/dev/null || true
fi
if [ -d "$STAGE/lib" ]; then
    mkdir -p "$STAGE/usr/lib"
    cp -a "$STAGE/lib/." "$STAGE/usr/lib/"
    chmod -R u+w "$STAGE/lib" 2>/dev/null || true
    rm -rf "${STAGE:?}/lib"
fi

# Extract all non-standard Huawei /var files (davinci, Ascend, tsch_fw.bin, teecd, tlogcat, yamls, daemons)
for item in $(debugfs -R "ls -p /var" "$TMP/p2.ext4" 2>/dev/null | awk -F/ 'NF>=6 && $6!="" && $6!="." && $6!=".." && $6!~/^(backups|cache|lib|local|lock|log|mail|opt|run|spool|tmp|snap|crash|driver)$/ {print $6}'); do
    extract_path "/var/$item"
done

tar --numeric-owner --owner=0 --group=0 -czf "$VENDOR_DIR/ascend-310b1-25.2.0.tar.gz" -C "$STAGE" .
ls -lh "$VENDOR_DIR/"
