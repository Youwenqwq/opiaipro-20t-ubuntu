#!/usr/bin/env bash
# Common functions for out-of-tree arm64 builds in the cross container.
init_kbuild() {
    obj=$1
    jobs=$2
    local revision=$3 epoch=$4
    board=hi1910b-orangepi-aipro-20t
    export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- LOCALVERSION="-hi1910b-${revision:0:12}"
    KBUILD_BUILD_TIMESTAMP=$(LC_ALL=C date -u -d "@$epoch" '+%a %b %d %T UTC %Y')
    export KBUILD_BUILD_TIMESTAMP KBUILD_BUILD_USER=builder KBUILD_BUILD_HOST=hi1910b KBUILD_BUILD_VERSION=1
    cd /src || exit 1
}

kmake() { make -s O="$obj" -j"$jobs" "$@"; }

require_builtin() {
    local sym
    for sym; do
        grep -qx "CONFIG_$sym=y" "$obj/.config" || { echo "Missing CONFIG_$sym=y" >&2; exit 1; }
    done
}

build_board_dtb() {
    local dtb=$1 input=$obj/arch/arm64/boot/dts/hisilicon/$board.dtb args
    require_builtin ARM_PSCI_FW SERIAL_AMBA_PL011_CONSOLE DEVTMPFS PCI_HOST_GENERIC BLK_DEV_NVME \
        EXT4_FS ARM_SMMU_V3 WATCHDOG_HANDLE_BOOT_ENABLED USB_XHCI_PLATFORM USB_XHCI_HI1910B \
        MMC_SDHCI_ZODIAC DRM_HI1910B_VDP SENSORS_HI1910B_HWMON RESET_HI1910B I2C_HISI \
        GPIO_DWAPB HI1910B_SYSCTRL REBOOT_MODE PINCTRL_SINGLE
    grep -qx '# CONFIG_DEVMEM is not set' "$obj/.config"
    kmake "hisilicon/$board.dtb"
    args=$(fdtget -t s "$input" /chosen bootargs)
    # hboot2 replaces the final root device with PARTUUID=<uuid> in place.
    [[ $args =~ (^|[[:space:]])root=/dev/mmcblk0p2[[:space:]]{34}$ ]] || {
        echo 'Missing hboot2 bootargs padding' >&2; exit 1;
    }
    dtc -q -I dtb -O dtb -p 4096 -o "$dtb" "$input"
    [[ $(fdtget -t s "$dtb" /chosen bootargs) == "$args" ]]
}
