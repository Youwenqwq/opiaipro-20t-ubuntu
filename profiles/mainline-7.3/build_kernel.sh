#!/usr/bin/env bash
# Build an Image and firmware-ready DTB. Only packaging needs the vendor template.
set -euo pipefail
profile=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$profile/../.." && pwd -P)
out=${OUT_DIR:-$root/out}
obj=${BUILD_DIR:-$root/build}/arm64/stage2
jobs=${JOBS:-$(nproc)}
template=
usage() {
    echo "Usage: $0 [--kernel-src DIR] [--kernel-ref REF] [--jobs N] [--template boot_head.bin]"
}
while (($#)); do
    case $1 in
        --kernel-src) export KERNEL_SRC=${2:?missing kernel source} ;;
        --kernel-ref) export KERNEL_REF=${2:?missing kernel revision} ;;
        --jobs|-j) jobs=${2:?missing job count} ;;
        --template) template=${2:?missing template} ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift 2
done
[[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid job count' >&2; exit 2; }
if [[ -n $template && ! -f $template ]]; then
    echo "Missing template: $template" >&2
    exit 1
fi

mkdir -p "$obj" "$out"
# Never mix a failed or unpackaged build with an earlier flash pair.
rm -f "$out/kernel.sha256" "$out/kernel.rev" "$out/uimage-7.3.bin" "$out/dtimg-7.3.bin"
src=$("$root/scripts/fetch-kernel.sh")
revision=$(git -C "$src" rev-parse HEAD)
epoch=${SOURCE_DATE_EPOCH:-$(git -C "$src" show -s --format=%ct "$revision")}
echo "==> Building linux-hi1910b $revision from $src"
KERNEL_SRC="$src" "$root/scripts/kernel-container.sh" "$obj" bash /builder/build.sh "$jobs" "$revision" "$epoch"

dtb=hi1910b-orangepi-aipro-20t.dtb
install -m 0644 "$obj/arch/arm64/boot/Image" "$out/Image-7.3"
install -m 0644 "$obj/$dtb" "$out/$dtb"
if [[ -n $template ]]; then
    python3 "$profile/pack_image.py" pack-uimage --template "$template" --input "$out/Image-7.3" --output "$out/uimage-7.3.bin"
    python3 "$profile/pack_image.py" pack-dtimg --template "$template" --input "$out/$dtb" --output "$out/dtimg-7.3.bin"
fi
printf '%s\n' "$revision" > "$out/kernel.rev"
(cd "$out" && sha256sum Image-7.3 "$dtb" kernel.rev > kernel.sha256)
ls -lh "$out/Image-7.3" "$out/$dtb"
