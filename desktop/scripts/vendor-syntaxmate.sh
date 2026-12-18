#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
  echo 'usage: vendor-syntaxmate.sh <syntaxmate-<version>.crate> <crates.io sha256>' >&2
  exit 2
fi
crate=$1
expected=$2
version=$(basename "$crate" .crate)
version=${version#syntaxmate-}
digest=$(shasum -a 256 "$crate" | cut -d ' ' -f 1)
if [ "$digest" != "$expected" ]; then
  echo "checksum mismatch: $crate is $digest, crates.io lists $expected" >&2
  exit 1
fi
desktop=$(cd "$(dirname "$0")/.." && pwd)
target=$desktop/vendor/syntaxmate

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT HUP INT TERM
tar -xzf "$crate" -C "$work"
unpacked=$work/syntaxmate-$version
mkdir "$work/out"
for path in Cargo.toml LICENSE THIRD_PARTY_LICENSES.md README.md CHANGELOG.md src; do
  cp -R "$unpacked/$path" "$work/out/$path"
done

printf 'syntaxmate %s crate-sha256 %s\n' "$version" "$digest" > "$work/out/SOURCE"
(cd "$work/out" && find . -type f ! -name SOURCE | sed 's|^\./||' | LC_ALL=C sort | while read -r file; do
  printf 'sha256 %s %s\n' "$(shasum -a 256 "$file" | cut -d ' ' -f 1)" "$file"
done) >> "$work/out/SOURCE"

rm -rf "$target"
mv "$work/out" "$target"
echo "syntaxmate: $version; reapply any syntaxmate rows of desktop/vendor/PATCHES.md"
