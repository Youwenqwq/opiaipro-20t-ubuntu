#!/usr/bin/env bash
# Called on the host: a linked worktree's .git directory is not mounted in Docker.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -e .git ]] || { echo 'Building a mainline image requires a Git checkout.' >&2; exit 1; }
changes=$(git status --porcelain --untracked-files=normal)
if [[ -n $changes ]]; then
    echo 'Building a mainline image requires a clean checkout of the image builder.' >&2
    exit 1
fi
git rev-parse --verify HEAD
