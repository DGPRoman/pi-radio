#!/bin/bash
# Run cargo inside the cross-build image: scripts/cargo.sh build --release --target aarch64-unknown-linux-gnu
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
img=pi-radio-cross
docker image inspect "$img" >/dev/null 2>&1 || docker build -t "$img" -f "$root/docker/Dockerfile.cross" "$root/docker"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/pi-radio-cargo"
mkdir -p "$cache"
exec docker run --rm -u "$(id -u):$(id -g)" \
    -e CARGO_HOME=/cargo -v "$cache:/cargo" \
    -v "$root:/src" -w /src "$img" cargo "$@"
