#!/usr/bin/env bash
set -euo pipefail

ROOT_PART=$(findmnt -n -o SOURCE /)
if [[ ! "$ROOT_PART" =~ ^/dev/ ]]; then
    exit 0
fi

# Derive parent disk and partition number (handles nvme0n1p2, mmcblk0p2, sda2)
DISK=$(lsblk -no PKNAME "$ROOT_PART" | head -n 1)
PARTNUM=$(cat "/sys/class/block/$(basename "$ROOT_PART")/partition")

if [ -n "$DISK" ] && [ -n "$PARTNUM" ]; then
    sgdisk -e "/dev/$DISK" || true
    growpart "/dev/$DISK" "$PARTNUM" || true
    # Use systemd-growfs (EXT4_IOC_RESIZE_FS on mountpoint) instead of resize2fs
    # so online resize works with CONFIG_BLK_DEV_WRITE_MOUNTED=n on mainline 7.3.
    /usr/lib/systemd/systemd-growfs /
fi

mkdir -p /var/lib
touch /var/lib/opiai-resized
