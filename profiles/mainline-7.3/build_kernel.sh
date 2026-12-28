#!/usr/bin/env bash
# Build an Image and firmware-ready DTB. Only packaging needs the vendor template.
set -euo pipefail
profile=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$profile/../.." && pwd -P)
out=${OUT_DIR:-$root/out}
obj=${BUILD_DIR:-$root/build}/arm64/stage2
jobs=${JOBS:-$(nproc)}
kernel_profile=${KERNEL_PROFILE:-mainline-7.3}
template=
usage() {
    echo "Usage: $0 [--profile mainline-7.3|mainline-7.3-npu] [--kernel-src DIR] [--kernel-ref REF] [--jobs N] [--template boot_head.bin]"
}
while (($#)); do
    case $1 in
        --profile) kernel_profile=${2:?missing kernel profile} ;;
        --kernel-src) export KERNEL_SRC=${2:?missing kernel source} ;;
        --kernel-ref) export KERNEL_REF=${2:?missing kernel revision} ;;
        --jobs|-j) jobs=${2:?missing job count} ;;
        --template) template=${2:?missing template} ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift 2
done
case $kernel_profile in
    mainline-7.3|mainline-7.3-npu) ;;
    *) echo "Unsupported mainline profile: $kernel_profile" >&2; exit 2 ;;
esac
[[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid job count' >&2; exit 2; }
if [[ -n $template && ! -f $template ]]; then
    echo "Missing template: $template" >&2
    exit 1
fi

mkdir -p "$obj" "$out"
# Never mix a failed or unpackaged build with an earlier flash pair.
rm -f "$out/kernel.sha256" "$out/kernel.rev" "$out/uimage-7.3.bin" "$out/dtimg-7.3.bin" "$out/modules-7.3.tar.gz"
src=$(KERNEL_PROFILE="$kernel_profile" "$root/scripts/fetch-kernel.sh")
revision=$(git -C "$src" rev-parse HEAD)
epoch=${SOURCE_DATE_EPOCH:-$(git -C "$src" show -s --format=%ct "$revision")}
build_modules=nomodules
if [[ $kernel_profile == mainline-7.3-npu ]]; then
    build_modules=modules
fi
echo "==> Building linux-hi1910b $revision ($kernel_profile) from $src"
KERNEL_SRC="$src" "$root/scripts/kernel-container.sh" "$obj" bash /builder/build.sh "$jobs" "$revision" "$epoch" "$build_modules"

dtb=hi1910b-orangepi-aipro-20t.dtb
install -m 0644 "$obj/arch/arm64/boot/Image" "$out/Image-7.3"
install -m 0644 "$obj/$dtb" "$out/$dtb"
checksum_files=(Image-7.3 "$dtb" kernel.rev)
if [[ $build_modules == modules ]]; then
    install -m 0644 "$obj/modules-7.3.tar.gz" "$out/modules-7.3.tar.gz"
    checksum_files+=(modules-7.3.tar.gz)
fi
if [[ -n $template ]]; then
    python3 "$profile/pack_image.py" pack-uimage --template "$template" --input "$out/Image-7.3" --output "$out/uimage-7.3.bin"
    python3 "$profile/pack_image.py" pack-dtimg --template "$template" --input "$out/$dtb" --output "$out/dtimg-7.3.bin"
fi
printf '%s\n' "$revision" > "$out/kernel.rev"
(cd "$out" && sha256sum "${checksum_files[@]}" > kernel.sha256)
if [[ $build_modules == modules ]]; then
    ls -lh "$out/Image-7.3" "$out/$dtb" "$out/modules-7.3.tar.gz"
else
    ls -lh "$out/Image-7.3" "$out/$dtb"
fi
