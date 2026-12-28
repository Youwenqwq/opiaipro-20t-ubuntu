#!/usr/bin/env bash
set -euo pipefail
# shellcheck source=docker/kernel/kbuild.sh
source /builder/kbuild.sh
init_kbuild /workspace "$1" "$2" "$3"
build_modules=${4:-nomodules}
kmake hi1910b_defconfig
require_builtin KVM R8169 BPF_SYSCALL CGROUPS DRM_PANFROST HI1910B_GPU_PD SND_SOC_HI1910B \
    VIDEO_HI1910B_VDEC VIDEO_HI1910B_VENC V4L2_H264 VIDEOBUF2_DMA_CONTIG V4L2_MEM2MEM_DEV \
    MEDIA_CONTROLLER USB_HIUSBC_UDC SPI_HISI_KUNPENG CAN_M_CAN_PLATFORM
grep -qx 'CONFIG_INITRAMFS_SOURCE=""' "$obj/.config"
cc -Wall -Wextra -Werror -Itools/include drivers/hwmon/hi1910b_hwmon_test.c -o "$obj/fan-test"
"$obj/fan-test"
build_board_dtb "$obj/$board.dtb"
kmake Image
if [[ $build_modules == modules ]]; then
    grep -qx 'CONFIG_HI1910B_NPU_TS=m' "$obj/.config" || { echo 'Missing CONFIG_HI1910B_NPU_TS=m' >&2; exit 1; }
    kmake modules
    rm -rf "$obj/modroot" "$obj/modules-7.3.tar.gz"
    kmake INSTALL_MOD_PATH="$obj/modroot" INSTALL_MOD_STRIP=1 modules_install
    find "$obj/modroot/lib/modules" -maxdepth 2 \( -name build -o -name source \) -delete
    tar -C "$obj/modroot" --owner=0 --group=0 -czf "$obj/modules-7.3.tar.gz" lib/modules
fi
