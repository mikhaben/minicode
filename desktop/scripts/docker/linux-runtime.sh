#!/usr/bin/env bash
set -euo pipefail

arch="${1:-arm64}"
case "$arch" in
  arm64) platform=linux/arm64 tag=arm64 ;;
  x64) platform=linux/amd64 tag=amd64 ;;
  *) echo "usage: linux-runtime.sh [arm64|x64]" >&2; exit 2 ;;
esac
docker_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$docker_dir/../../.." && pwd)"
out="/tmp/minicode-native-linux/$arch"
runtime="$out/runtime"
install_image="minicode-native-install-ubuntu-22.04:$tag"
runtime_image="minicode-native-runtime:$tag"
registry="${CARGO_HOME:-$HOME/.cargo}/registry"
build_deadline=$((60 * 60))
check_deadline=$((15 * 60))

say() { echo "linux-runtime: $*"; }

with_deadline() {
  local seconds="$1" container="$2"
  shift 2
  "$@" &
  local job=$!
  ( sleep "$seconds"; say "$container passed its $seconds s deadline" >&2; docker kill "$container" >/dev/null 2>&1; kill "$job" 2>/dev/null ) &
  local timer=$!
  local code=0
  wait "$job" || code=$?
  kill "$timer" 2>/dev/null || true
  wait "$timer" 2>/dev/null || true
  return "$code"
}

if [[ ! -f "$out/mock/mock-server.mjs" ]] || ! docker image inspect "$install_image" >/dev/null 2>&1; then
  say "needs C-PACK-LINUX's outputs for $arch ($out/mock/mock-server.mjs and the $install_image image); run node desktop/scripts/package-linux.mjs --arch $arch first" >&2
  exit 1
fi
rm -rf "$runtime"
mkdir -p "$runtime/bin"

say "build the driver tests offline"
with_deadline "$build_deadline" "minicode-native-drivers-$tag-$$" docker run --rm --name "minicode-native-drivers-$tag-$$" \
  --network none --platform "$platform" --memory 7g \
  -v "$repo:/work:ro" -v "$registry:/usr/local/cargo/registry:ro" -v "minicode-native-linux-target-$tag:/target" -v "$runtime:/runtime" \
  -e CARGO_TARGET_DIR=/target/native -e CARGO_NET_OFFLINE=true -e CARGO_BUILD_JOBS=2 \
  "minicode-native-linux:$tag" bash /work/desktop/scripts/docker/build-drivers.sh

say "build $runtime_image on $install_image; the only step with network"
docker build --platform "$platform" --build-arg BASE="$install_image" -t "$runtime_image" -f "$docker_dir/linux-runtime.Dockerfile" "$docker_dir"

say "run x11, wayland, ime, keyring and notify as a non-root user, offline"
with_deadline "$check_deadline" "minicode-native-runtime-$tag-$$" docker run --rm --name "minicode-native-runtime-$tag-$$" \
  --network none --platform "$platform" --user tester \
  -v "$docker_dir:/scripts:ro" -v "$out:/out" \
  "$runtime_image" node /scripts/linux-runtime.mjs --out /out/runtime --mock /out/mock/mock-server.mjs --bin /out/runtime/bin
