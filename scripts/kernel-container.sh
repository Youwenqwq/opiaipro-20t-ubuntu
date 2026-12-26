#!/usr/bin/env bash
# Run a cross-build command with a writable workspace and optional read-only kernel.
set -euo pipefail
tools=$(cd "$(dirname "$0")/../docker/kernel" && pwd -P)
workspace=$(cd "${1:?missing workspace}" && pwd -P)
shift
engine=${CONTAINER_ENGINE:-docker}
image=${KERNEL_DOCKER_IMAGE:-hi1910b-kernel-build:24.04}
if [[ ${DOCKER_BUILD:-0} == 1 ]] || ! "$engine" image inspect "$image" >/dev/null 2>&1; then
    "$engine" build -t "$image" "$tools"
fi
mounts=(-v "$workspace:/workspace" -v "$tools:/builder:ro")
if [[ -n ${KERNEL_SRC:-} ]]; then
    mounts+=(-v "$(realpath "$KERNEL_SRC"):/src:ro")
fi
exec "$engine" run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp \
    "${mounts[@]}" -w /workspace "$image" "$@"
