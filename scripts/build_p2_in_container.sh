#!/usr/bin/env bash
set -euo pipefail

# Runs inside a linux/arm64 container with /work mounted to the repository root.
WORK="/work"
CACHE="$WORK/cache"
OUT="$WORK/out"
ROOTFS="/tmp/rootfs"

KERNEL_PROFILE="${KERNEL_PROFILE:-vendor-5.10}"
UBUNTU_RELEASE="${UBUNTU_RELEASE:-24.04.5}"
UBUNTU_SERIES="${UBUNTU_SERIES:-24.04}"
BASE_TAR="$CACHE/ubuntu-base-${UBUNTU_RELEASE}-base-arm64.tar.gz"
BASE_URL="https://cdimage.ubuntu.com/ubuntu-base/releases/${UBUNTU_SERIES}/release/ubuntu-base-${UBUNTU_RELEASE}-base-arm64.tar.gz"
VENDOR_TAR="$WORK/vendor/ascend-310b1-25.2.0.tar.gz"
HEADERS_DEB="$WORK/vendor/linux-headers-linux-5.10.0_1.0_arm64.deb"
HWMON_SRC="$WORK/profiles/vendor-5.10/opiai_hwmon"
SHARED_OVERLAY="$WORK/rootfs-overlay"
MAINLINE_DIR="$WORK/profiles/mainline-7.3"
PROFILE_DIR="$WORK/profiles/$KERNEL_PROFILE"
PROFILE_OVERLAY="$PROFILE_DIR/rootfs-overlay"
NPU_CLI_SRC="$WORK/profiles/mainline-7.3-npu/userspace/hi1910b-npu"

cleanup() {
    for m in dev/pts dev proc sys run; do
        mountpoint -q "$ROOTFS/$m" 2>/dev/null && umount -lf "$ROOTFS/$m" || true
    done
}
trap cleanup EXIT

mkdir -p "$CACHE" "$OUT"

export DEBIAN_FRONTEND=noninteractive
if [ "${APT_MIRROR:-}" = "ustc" ]; then
    echo "==> Using USTC mirror during build (will restore official Ubuntu sources in final image)"
    sed -i -E 's|https?://ports\.ubuntu\.com/ubuntu-ports|http://mirrors.ustc.edu.cn/ubuntu-ports|g; s|https?://archive\.ubuntu\.com/ubuntu|http://mirrors.ustc.edu.cn/ubuntu|g' /etc/apt/sources.list.d/ubuntu.sources 2>/dev/null || true
fi
apt-get update -qq
BUILDER_PKGS=(ca-certificates curl e2fsprogs gcc make libc6-dev bison flex libssl-dev kmod)
if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    BUILDER_PKGS+=(cargo)
fi
apt-get install -y -qq --no-install-recommends "${BUILDER_PKGS[@]}" >/dev/null

# 1b. mainline-7.3-npu only: build zero-dependency hi1910b-npu / npu-smi natively in builder container
NPU_CLI_BIN=""
if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    echo "==> Building hi1910b-npu / npu-smi from Rust source (zero external crates)"
    BUILD_NPU_CLI="/tmp/hi1910b_npu_cli_build"
    rm -rf "$BUILD_NPU_CLI"
    cp -a "$NPU_CLI_SRC" "$BUILD_NPU_CLI"
    rm -rf "$BUILD_NPU_CLI/target" "$BUILD_NPU_CLI/Cargo.lock"
    cargo test --manifest-path "$BUILD_NPU_CLI/Cargo.toml" --offline -q
    cargo build --manifest-path "$BUILD_NPU_CLI/Cargo.toml" --release --offline -q
    NPU_CLI_BIN="$BUILD_NPU_CLI/target/release/hi1910b-npu"
    ls -lh "$NPU_CLI_BIN"
fi

# 1. vendor-5.10 only: build Linux native opiai_hwmon.ko from source against vendor 5.10.0+ headers
HWMON_KO=""
if [ "$KERNEL_PROFILE" = "vendor-5.10" ] && [ -f "$HEADERS_DEB" ] && [ -d "$HWMON_SRC" ]; then
    echo "==> Building opiai_hwmon.ko from source"
    dpkg -i "$HEADERS_DEB" >/dev/null
    shopt -s nullglob
    header_dirs=(/usr/src/linux-headers-*)
    shopt -u nullglob
    KDIR="${header_dirs[0]}"
    BUILD_HWMON="/tmp/opiai_hwmon_build"
    rm -rf "$BUILD_HWMON"
    cp -a "$HWMON_SRC" "$BUILD_HWMON"
    make -C "$KDIR" M="$BUILD_HWMON" modules
    HWMON_KO="$BUILD_HWMON/opiai_hwmon.ko"
    ls -lh "$HWMON_KO"
fi

# 2. Download and extract official Ubuntu Base rootfs
if [ ! -f "$BASE_TAR" ]; then
    echo "==> Downloading $BASE_URL"
    curl -fL --retry 3 -o "$BASE_TAR" "$BASE_URL"
fi

echo "==> Extracting Ubuntu base rootfs ($UBUNTU_RELEASE)"
rm -rf "$ROOTFS"
mkdir -p "$ROOTFS"
tar -xpf "$BASE_TAR" -C "$ROOTFS"

cp /etc/resolv.conf "$ROOTFS/etc/resolv.conf"

mount --bind /dev "$ROOTFS/dev"
mount --bind /dev/pts "$ROOTFS/dev/pts"
mount -t proc proc "$ROOTFS/proc"
mount -t sysfs sysfs "$ROOTFS/sys"
mount -t tmpfs tmpfs "$ROOTFS/run"

echo "==> Installing minimal Ubuntu packages inside arm64 chroot ($KERNEL_PROFILE)"
if [ "${APT_MIRROR:-}" = "ustc" ]; then
    sed -i -E 's|https?://ports\.ubuntu\.com/ubuntu-ports|http://mirrors.ustc.edu.cn/ubuntu-ports|g; s|https?://archive\.ubuntu\.com/ubuntu|http://mirrors.ustc.edu.cn/ubuntu|g' "$ROOTFS/etc/apt/sources.list.d/ubuntu.sources" 2>/dev/null || true
fi
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive KERNEL_PROFILE="$KERNEL_PROFILE" bash -e << 'CHROOT_EOF'
apt-get update
apt-get install -y --no-install-recommends \
    systemd \
    systemd-sysv \
    systemd-resolved \
    systemd-timesyncd \
    udev \
    dbus \
    kmod \
    openssh-server \
    sudo \
    iproute2 \
    iputils-ping \
    ca-certificates \
    curl \
    libyaml-0-2 \
    netplan.io \
    gdisk \
    parted \
    e2fsprogs \
    cloud-guest-utils \
    vim-tiny \
    less \
    locales \
    tzdata \
    ethtool \
    pciutils \
    usbutils \
    rfkill \
    wpasupplicant \
    wireless-regdb \
    alsa-ucm-conf \
    bash-completion \
    cron \
    procps

sed -i 's/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' /etc/locale.gen
locale-gen
update-locale LANG=en_US.UTF-8

if id ubuntu >/dev/null 2>&1; then
    userdel -r ubuntu 2>/dev/null || true
fi

if [ "$KERNEL_PROFILE" = "vendor-5.10" ]; then
    # Ascend service accounts (exact UIDs/GIDs required by DaVinci driver stack)
    groupadd -g 1000 HwHiAiUser
    useradd -m -u 1000 -g 1000 -s /usr/sbin/nologin HwHiAiUser
    groupadd -g 1100 HwSysUser
    useradd -M -u 1100 -g 1100 -s /usr/sbin/nologin HwSysUser
    groupadd -g 1101 HwDmUser
    useradd -M -u 1101 -g 1101 -s /usr/sbin/nologin HwDmUser
    groupadd -g 1102 HwBaseUser
    useradd -M -u 1102 -g 1102 -s /usr/sbin/nologin HwBaseUser
    usermod -aG HwBaseUser,HwHiAiUser HwDmUser

    groupadd -g 1001 ubuntu
    useradd -m -u 1001 -g 1001 -s /bin/bash -G sudo,HwHiAiUser,HwBaseUser,dialout,adm ubuntu
else
    # Clean mainline rootfs: standard ubuntu user with media/GPU groups, zero Huawei accounts
    apt-get install -y --no-install-recommends alsa-utils iw v4l-utils
    groupadd -g 1000 ubuntu
    GROUPS_LIST="sudo,audio,video,render,input,dialout,adm"
    if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
        groupadd --system npu
        GROUPS_LIST="${GROUPS_LIST},npu"
    fi
    useradd -m -u 1000 -g 1000 -s /bin/bash -G "$GROUPS_LIST" ubuntu
fi

echo "ubuntu:ubuntu" | chpasswd
chage -d 0 ubuntu
passwd -l root

apt-get clean
rm -rf /var/lib/apt/lists/*
CHROOT_EOF

if [ "${APT_MIRROR:-}" = "ustc" ]; then
    sed -i -E 's|http://mirrors\.ustc\.edu\.cn/ubuntu-ports|http://ports.ubuntu.com/ubuntu-ports|g; s|http://mirrors\.ustc\.edu\.cn/ubuntu|http://archive.ubuntu.com/ubuntu|g' "$ROOTFS/etc/apt/sources.list.d/ubuntu.sources" 2>/dev/null || true
fi

if [ "$KERNEL_PROFILE" = "vendor-5.10" ]; then
    echo "==> Injecting Ascend 310B1 25.2.0 vendor bundle"
    mkdir -p "$ROOTFS/lib64"
    tar --numeric-owner --keep-directory-symlink -xzpf "$VENDOR_TAR" -C "$ROOTFS"
    ln -sf /lib/ld-linux-aarch64.so.1 "$ROOTFS/lib64/ld-linux-aarch64.so.1"
    chmod -R a+rX "$ROOTFS/etc/mdc"

    chown 1102:1102 "$ROOTFS/usr/bin/mdc/base-plat/process-manager/proc_launcher" "$ROOTFS/usr/bin/mdc/base-plat/aosservice/iammgr"
    chown 1000:1000 "$ROOTFS/var/slogd" "$ROOTFS/var/sklogd" "$ROOTFS/var/tsdaemon" "$ROOTFS/var/log-daemon" "$ROOTFS/var/queue_schedule" "$ROOTFS/etc/slog.conf"
    chown 1101:1101 "$ROOTFS/etc/sys_version.conf"
    chown 0:1000 "$ROOTFS/var/tsch_fw.bin"
    chmod 444 "$ROOTFS/var/tsch_fw.bin" "$ROOTFS/var/native_packages.xml"
    chmod 550 "$ROOTFS/var/teecd" "$ROOTFS/var/tlogcat" "$ROOTFS/var/slogd" "$ROOTFS/var/sklogd" "$ROOTFS/var/tsdaemon" "$ROOTFS/var/log-daemon" "$ROOTFS/var/queue_schedule"
    chmod 644 "$ROOTFS/etc/systemd/system/start-davinci.service"
    mkdir -p "$ROOTFS/home/HwHiAiUser/hdcd/device0"
    chown -R 1000:1000 "$ROOTFS/home/HwHiAiUser/hdcd"

    if [ -n "$HWMON_KO" ] && [ -f "$HWMON_KO" ]; then
        mkdir -p "$ROOTFS/lib/modules/5.10.0+/extra"
        cp "$HWMON_KO" "$ROOTFS/lib/modules/5.10.0+/extra/opiai_hwmon.ko"
        chmod 644 "$ROOTFS/lib/modules/5.10.0+/extra/opiai_hwmon.ko"
    fi
fi

echo "==> Applying shared rootfs-overlay"
cp -R --no-preserve=ownership "$SHARED_OVERLAY/." "$ROOTFS/"
chmod 600 "$ROOTFS/etc/netplan/01-opiai-net.yaml"
chmod 755 "$ROOTFS/usr/local/sbin/opiai-firstboot-resize.sh"

if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ] && [ -d "$MAINLINE_DIR/rootfs-overlay" ]; then
    echo "==> Applying base mainline-7.3 overlay"
    cp -R --no-preserve=ownership "$MAINLINE_DIR/rootfs-overlay/." "$ROOTFS/"
fi

if [ -d "$PROFILE_OVERLAY" ]; then
    echo "==> Applying profile overlay ($KERNEL_PROFILE)"
    cp -R --no-preserve=ownership "$PROFILE_OVERLAY/." "$ROOTFS/"
fi

if [ "$KERNEL_PROFILE" = "vendor-5.10" ]; then
    chmod 440 "$ROOTFS/etc/sudoers.d/ascend-hwhiai"
    chmod 755 "$ROOTFS/usr/local/bin/opiai-npu"
elif [ "$KERNEL_PROFILE" = "mainline-7.3" ] || [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
    echo "==> Installing ALSA UCM2 profile (hi1910b)"
    mkdir -p "$ROOTFS/usr/share/alsa/ucm2/conf.d/hi1910b"
    cp -R --no-preserve=ownership "$MAINLINE_DIR/userspace/alsa-ucm2/hi1910b/." "$ROOTFS/usr/share/alsa/ucm2/conf.d/hi1910b/"
    install -m 0755 "$WORK/tests/board-smoke.sh" "$ROOTFS/usr/local/sbin/hi1910b-smoke"
    install -d "$ROOTFS/usr/share/hi1910b"
    install -m 0644 "$OUT"/{image.rev,kernel.rev,kernel.sha256} "$ROOTFS/usr/share/hi1910b/"

    if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
        echo "==> Installing mainline-7.3-npu kernel modules, hi1910b-npu, and npu-smi"
        tar --no-same-owner -xzf "$OUT/modules-7.3.tar.gz" -C "$ROOTFS"
        install -m 0755 "$NPU_CLI_BIN" "$ROOTFS/usr/local/bin/hi1910b-npu"
        ln -sf /usr/local/bin/hi1910b-npu "$ROOTFS/usr/local/bin/npu-smi"
        if [ -f "$VENDOR_TAR" ]; then
            echo "==> Extracting optional TS firmware (tsch_fw.bin) from local vendor bundle"
            install -d "$ROOTFS/lib/firmware/hi1910b"
            tar -xzf "$VENDOR_TAR" -O ./var/tsch_fw.bin > "$ROOTFS/lib/firmware/hi1910b/tsch_fw.bin" 2>/dev/null \
                || tar -xzf "$VENDOR_TAR" -O var/tsch_fw.bin > "$ROOTFS/lib/firmware/hi1910b/tsch_fw.bin"
            chmod 644 "$ROOTFS/lib/firmware/hi1910b/tsch_fw.bin"
        else
            echo "==> Note: $VENDOR_TAR not present; place tsch_fw.bin at /lib/firmware/hi1910b/tsch_fw.bin on the board to boot the NPU"
        fi
    fi

    echo "==> Installing Realtek firmware from upstream linux-firmware (r8169, rtw88, btrtl)"
    FW_BASE_URL="https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain"
    for fw in \
        rtl_nic/rtl8125b-2.fw \
        rtw88/rtw8821c_fw.bin \
        rtl_bt/rtl8821c_fw.bin \
        rtl_bt/rtl8821c_config.bin; do
        fw_cache="$CACHE/firmware/$fw"
        fw_dst="$ROOTFS/lib/firmware/$fw"
        if [ ! -f "$fw_cache" ]; then
            mkdir -p "$(dirname "$fw_cache")"
            curl -fL --retry 3 -o "$fw_cache" "$FW_BASE_URL/$fw"
        fi
        mkdir -p "$(dirname "$fw_dst")"
        cp "$fw_cache" "$fw_dst"
        chmod 644 "$fw_dst"
    done
fi

echo "==> Enabling services and refreshing ldconfig"
chroot "$ROOTFS" /usr/bin/env KERNEL_PROFILE="$KERNEL_PROFILE" /bin/bash -e << 'CHROOT_EOF'
ldconfig
systemctl enable ssh.service || systemctl enable ssh.socket
systemctl enable systemd-networkd.service
systemctl enable systemd-resolved.service
systemctl enable systemd-timesyncd.service
systemctl enable opiai-ssh-keygen.service
systemctl enable opiai-firstboot-resize.service
if [ "$KERNEL_PROFILE" = "vendor-5.10" ]; then
    systemctl enable start-davinci.service
    systemctl enable opiai-hwmon.service
else
    # Built-in cfg80211 requests regulatory.db before the rootfs is mounted.
    systemctl enable opiai-regdb.service
    if [ "$KERNEL_PROFILE" = "mainline-7.3-npu" ]; then
        for d in /lib/modules/*; do
            [ -d "$d" ] && depmod -a "$(basename "$d")"
        done
        systemctl enable hi1910b-npu-ts.service
    fi
fi
ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf

# Package installation creates host identities. PID 1 also checks the
# D-Bus ID when /etc/machine-id is empty, so don't ship a second copy.
: > /etc/machine-id
ln -sf /etc/machine-id /var/lib/dbus/machine-id
rm -f /etc/ssh/ssh_host_*_key*
CHROOT_EOF

cleanup

echo "==> Verifying critical system ownership and permissions"
CHECK_DIRS=(/ /usr /usr/local /usr/local/sbin /etc /etc/systemd /etc/systemd/system)
if [ "$KERNEL_PROFILE" = "vendor-5.10" ]; then
    CHECK_DIRS+=(/usr/local/Ascend /lib64)
fi
for p in "${CHECK_DIRS[@]}"; do
    owner=$(stat -c "%u:%g" "$ROOTFS$p")
    if [ "$owner" != "0:0" ]; then
        echo "ERROR: $p has unexpected owner $owner (expected 0:0)" >&2
        exit 1
    fi
done
sudo_mode=$(chroot "$ROOTFS" stat -L -c "%a" /usr/bin/sudo)
if [ "$sudo_mode" != "4755" ]; then
    echo "ERROR: /usr/bin/sudo target has mode $sudo_mode (expected 4755)" >&2
    exit 1
fi

ROOTFS_MB=$(du -sm "$ROOTFS" | awk '{print $1}')
IMG_MB=$(( ((ROOTFS_MB + 350 + 3) / 4) * 4 ))
echo "==> Rootfs size: ${ROOTFS_MB} MiB -> creating ${IMG_MB} MiB ext4 image (-E resize=1T)"

rm -f "$OUT/p2.ext4"
truncate -s "${IMG_MB}M" "$OUT/p2.ext4"
mkfs.ext4 -q -F -L rootfs -E resize=268435456 -d "$ROOTFS" "$OUT/p2.ext4"
# Directory optimization can return 1 (corrected); never ignore fatal errors.
e2fsck -fy "$OUT/p2.ext4" || { rc=$?; (( rc == 1 )) || exit "$rc"; }
ls -lh "$OUT/p2.ext4"
