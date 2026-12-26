#!/usr/bin/env bash
# Run as root on an idle Orange Pi AI Pro 20T. No mounts or flash writes.
set -euo pipefail
export LC_ALL=C
fail() { echo "FAIL: $*" >&2; exit 1; }
check() { "$@" || fail "$*"; }
compliance=false
display=false
fan=false
for arg; do
    case $arg in
        --compliance) compliance=true ;;
        --display) display=true ;;
        --fan) fan=true ;;
        *) echo "Usage: $0 [--compliance] [--display] [--fan]" >&2; exit 2 ;;
    esac
done
(( EUID == 0 )) || fail 'run with sudo'
grep -aq 'xunlong,orangepi-aipro-20t' /proc/device-tree/compatible || fail 'unexpected board'
echo "$(uname -r) $(cat /proc/cmdline)"
[[ $(</sys/devices/system/cpu/online) == 0-3 ]] || fail 'expected four online CPUs'
for node in /dev/kvm /dev/dri/renderD128 /dev/spidev0.0 /dev/i2c-{3,5,6,7,8,9}; do
    check test -c "$node"
done
check test -d /sys/class/net/can0
check test ! -e /dev/mem
check grep -qw backup /sys/class/reboot-mode/hi1910b-sysctrl/reboot_modes
sysctrl=/sys/bus/platform/devices/c0140000.system-controller
check grep -qx '0x00002823' "$sysctrl/sysctrl_board_id"
check grep -qx '0x00000080 0x00000000 0x00000028 0x00000023' "$sysctrl/dts_board_id"
check test -d /sys/class/udc/a5080000.usb
check test -d /sys/class/bluetooth/hci0
check test -d /sys/bus/usb/drivers/rtw88_8821cu/*:*.2
check test -d /sys/bus/platform/drivers/panfrost/404000000.gpu
check test -d /sys/bus/platform/drivers/hi1910b-usb-host/a5100000.usb
check test -d /sys/bus/platform/drivers/hi1910b-usb-host/a5180000.usb
check lsusb -d 05e3:0610
check lsusb -d 0bda:c820
eth=(/sys/bus/pci/drivers/r8169/*/net/*)
(( ${#eth[@]} == 2 )) || fail 'expected both Ethernet adapters'
if $display; then
    check grep -qx connected /sys/class/drm/card*-HDMI-*/status
    check grep -q hi1910b /sys/class/graphics/fb0/name
    echo "HDMI framebuffer $(cat /sys/class/graphics/fb0/virtual_size)"
fi

for h in /sys/class/hwmon/hwmon*; do
    [[ -e $h/name && $(<"$h/name") == hi1910b_hwmon ]] && break
done
[[ -e $h/name && $(<"$h/name") == hi1910b_hwmon ]] || fail 'missing board hwmon'
[[ -r $h/pwm1 && $(<"$h/pwm1_enable") == 2 ]] || fail 'fan not in automatic mode'
for t in "$h"/temp{1..5}_input; do
    temp=$(<"$t")
    (( temp > -40000 && temp < 110000 )) || fail "invalid sensor $t: $temp"
done
echo "SoC $(cat "$h/temp1_input") mC; PWM $(cat "$h/pwm1")/255"
if $fan; then
    trap 'echo 2 > "$h/pwm1_enable"' EXIT
    echo 255 > "$h/pwm1"
    [[ $(<"$h/pwm1_enable") == 1 && $(<"$h/pwm1") == 255 ]] || fail 'manual full speed'
    echo 2 > "$h/pwm1_enable"
    [[ $(<"$h/pwm1_enable") == 2 ]] || fail 'return to auto'
    trap - EXIT
fi

cores=(/sys/bus/platform/devices/*.vdec /sys/bus/platform/devices/*.venc)
(( ${#cores[@]} == 7 )) || fail 'missing DVPP cores'
for core in "${cores[@]}"; do
    idx=$(sed -n 's/^powered=.* subsys_index=\([0-9]*\) .*/\1/p' "$core/status")
    [[ -n $idx ]] || fail "missing index: $core"
    name=hi1910b-${core##*.}$idx
    check grep -aqE "[[:space:]]$name$" /proc/interrupts
    check grep -q 'smmu_attached=1' "$core/status"
    before=$(<"$core/irq_count")
    if [[ $core == *.vdec ]]; then
        for vector in 0 1; do
            echo "$vector" > "$core/selftest"
            check grep -q "selftest\[$vector\]: PASS .*via_irq=1" "$core/status"
        done
    else
        check grep -q 'chip_id=0x1911 chip_type=5 ' "$core/status"
        echo 1 > "$core/selftest"
        check grep -q 'selftest: .*pass=1 .*via_irq=1' "$core/status"
        check grep -q 'bitstream: size=[1-9].*slice_packs=[1-9]' "$core/status"
    fi
    (( $(<"$core/irq_count") > before )) || fail "$name did not interrupt"
    echo "$name: self-test passed"
done

for video in /sys/class/video4linux/video*; do
    case $(<"$video/name") in
        hi1910b-venc-pool) encoder=/dev/${video##*/} ;;
        hi1910b_vdec_pool) decoder=$video ;;
    esac
done
[[ -n ${encoder:-} && -n ${decoder:-} ]] || fail 'missing codec pool'
for fmt in H264 HEVC; do
    check timeout 15 v4l2-ctl -d "$encoder" \
        --set-fmt-video-out=width=320,height=240,pixelformat=NV12 \
        --set-fmt-video=width=320,height=240,pixelformat="$fmt" \
        --stream-out-mmap=4 --stream-mmap=4 --stream-count=8 --stream-to=/dev/null
done
if $compliance; then
    media=("$decoder"/device/media*)
    check timeout 90 v4l2-compliance -m "/dev/${media[0]##*/}"
    check timeout 90 v4l2-compliance -d "$encoder"
fi
# Default ALSA timing can negotiate fractional periods without the driver's
# integer-period constraint. Wrap both rings and discard all recorded data.
pcm=(-q -t raw -r 48000 -c 2 -f S32_LE -d 2)
check timeout 8 aplay -D hw:hi1910b,0 "${pcm[@]}" /dev/zero
check timeout 8 arecord -D hw:hi1910b,1 "${pcm[@]}" /dev/null
check timeout 8 aplay -D hw:hi1910b,0 "${pcm[@]}" -M --period-size=1024 --buffer-size=4096 /dev/zero
check timeout 8 arecord -D hw:hi1910b,1 "${pcm[@]}" -M --period-size=1024 --buffer-size=4096 /dev/null
for core in "${cores[@]}"; do
    check grep -qx 0 "$core/err_count"
    check grep -qx suspended "$core/power/runtime_status"
done
if dmesg | grep -Ei 'BUG:|Oops:|WARNING: |arm-smmu.*(fault|event 0x)|xhci.*(halt failed|can.t setup)|DMA-API:|Call trace:|Booted with LPIs enabled|Expected reserved range|Failed to disable LPIs'; then
    fail 'unexpected kernel diagnostic'
fi
lsusb -d 05e3:0620 || fail 'GL3523 SuperSpeed hub missing; compare after a full power cycle'
echo 'Hi1910B smoke tests passed'
