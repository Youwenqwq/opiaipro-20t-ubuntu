#!/usr/bin/env bash
set -euo pipefail
# shellcheck source=docker/kernel/kbuild.sh
source /builder/kbuild.sh
init_kbuild /workspace "$@"
kmake hi1910b_defconfig
require_builtin KVM R8169 BPF_SYSCALL CGROUPS DRM_PANFROST HI1910B_GPU_PD SND_SOC_HI1910B \
    VIDEO_HI1910B_VDEC VIDEO_HI1910B_VENC V4L2_H264 VIDEOBUF2_DMA_CONTIG V4L2_MEM2MEM_DEV \
    MEDIA_CONTROLLER USB_HIUSBC_UDC SPI_HISI_KUNPENG CAN_M_CAN_PLATFORM
grep -qx 'CONFIG_INITRAMFS_SOURCE=""' "$obj/.config"
cc -Wall -Wextra -Werror -Itools/include drivers/hwmon/hi1910b_hwmon_test.c -o "$obj/fan-test"
"$obj/fan-test"
build_board_dtb "$obj/$board.dtb"
kmake Image
