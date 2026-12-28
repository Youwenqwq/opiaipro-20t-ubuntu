#!/usr/bin/env bash
# Print the source directory. Only the managed checkout may be updated.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
repo=${LINUX_HI1910B_REPO:-https://github.com/Youwenqwq/linux-hi1910b.git}
profile=${KERNEL_PROFILE:-mainline-7.3}
ref=${KERNEL_REF:-}

require_clean() {
    local changes
    changes=$(git -C "$1" status --porcelain --untracked-files=normal)
    if [[ -n $changes ]]; then
        echo "Refusing to use a modified kernel checkout: $1" >&2
        exit 1
    fi
}

if [[ -n ${KERNEL_SRC:-} ]]; then
    src=$(cd "$KERNEL_SRC" && pwd -P)
else
    if [[ -z $ref ]]; then
        read -r ref < "$root/profiles/$profile/kernel.rev"
        [[ $ref =~ ^[a-f0-9]{40}$ ]] || { echo 'Invalid kernel.rev' >&2; exit 1; }
    fi
    sibling=$root/../linux-hi1910b
    if [[ -e $sibling/.git && $(git -C "$sibling" rev-parse HEAD) == "$ref" ]]; then
        src=$(cd "$sibling" && pwd -P)
    else
        build=${BUILD_DIR:-$root/build}
        mkdir -p "$build"
        src=$(cd "$build" && pwd -P)/linux-hi1910b
        if [[ ! -d $src/.git ]]; then
            mkdir "$src"
            git init -q "$src"
        fi
        if [[ $(git -C "$src" rev-parse --verify HEAD 2>/dev/null || :) != "$ref" ]]; then
            require_clean "$src"
            git -C "$src" fetch --quiet --depth=1 --no-tags -- "$repo" "$ref"
            git -C "$src" checkout --quiet --detach FETCH_HEAD
            # A fetched branch or tag need not have a local ref.
            [[ $ref =~ ^[a-f0-9]{40}$ ]] || ref=FETCH_HEAD
        fi
    fi
fi

if [[ ! -e $src/.git || ! -f $src/arch/arm64/configs/hi1910b_defconfig ]]; then
    echo "Not a linux-hi1910b checkout: $src" >&2
    exit 1
fi
require_clean "$src"
if [[ -n $ref ]]; then
    requested=$(git -C "$src" rev-parse --verify --end-of-options "$ref^{commit}")
    actual=$(git -C "$src" rev-parse HEAD)
    [[ $requested == "$actual" ]] || { echo "Kernel checkout $actual does not match $ref" >&2; exit 1; }
fi
printf '%s\n' "$src"
