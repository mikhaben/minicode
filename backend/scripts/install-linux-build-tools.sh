#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

zig_version=0.16.0
zigbuild_version=0.23.4
tools=target/tools
zig_dir="$tools/zig-$zig_version"

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) host=aarch64-macos ;;
  Linux-x86_64) host=x86_64-linux ;;
  Linux-aarch64) host=aarch64-linux ;;
  *) echo "No pinned Zig for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac

toolchain=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
test -n "$toolchain"
rustup target add --toolchain "$toolchain" x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu

if [ ! -x "$zig_dir/zig" ]; then
  mkdir -p "$tools"
  download=$(mktemp -d "$tools/.zig-XXXXXX")
  trap 'rm -rf "$download"' EXIT
  curl --fail --silent --show-error --location https://ziglang.org/download/index.json --output "$download/index.json"
  read -r url sha < <(python3 -I -c '
import json, sys
asset = json.load(open(sys.argv[1]))[sys.argv[2]][sys.argv[3]]
print(asset["tarball"], asset["shasum"])
' "$download/index.json" "$zig_version" "$host")
  curl --fail --silent --show-error --location "$url" --output "$download/zig.tar.xz"
  printf '%s  %s\n' "$sha" "$download/zig.tar.xz" | shasum -a 256 --check
  mkdir "$download/zig"
  tar -xf "$download/zig.tar.xz" --strip-components=1 -C "$download/zig"
  mv "$download/zig" "$zig_dir"
fi

if [ "$("$tools/bin/cargo-zigbuild" --version 2>/dev/null || true)" != "cargo-zigbuild $zigbuild_version" ]; then
  cargo install --locked --root "$tools" cargo-zigbuild --version "=$zigbuild_version"
fi
