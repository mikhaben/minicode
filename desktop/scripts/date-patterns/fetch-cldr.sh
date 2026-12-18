#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: fetch-cldr.sh <empty folder>; then: cargo run --locked --manifest-path desktop/scripts/date-patterns/Cargo.toml -- <folder> [--check]" >&2
  exit 2
fi
out=$1
version=48.2.0
packages=(
  "cldr-core sha512-zfmLothncSwfv2jlevoSrgI2VGgH8SDGHXst6jUEotHA8nq9Igeg9jzdJDFtBso9pgJuG89DK16TzrmZDdo2Bg=="
  "cldr-dates-full sha512-zMrKvjMO414HDftLr6vKH1fNQHakFNe+F1h4S0eg+zmL4WRi9pI41fxB3UrTJDY42MEM87jCuAw/qlqCgYKcAQ=="
  "cldr-cal-buddhist-full sha512-bdc08W3e/uGGypQYUCNIrM2TldixnIQpW0Ybr2ynxQkojmqgkPk9f6FpOR370eblCMTO57SEgSx59ZXYaBE/og=="
  "cldr-cal-persian-full sha512-U3p2xvA1aDgcinhWgM+P3aQtsAV4S2nb1fjcutcS71FID1IjhqfVet54QNjAw6HrSjy+y0QP60KCiwUA7u9EnQ=="
)
mkdir -p "$out"
for entry in "${packages[@]}"; do
  read -r name integrity <<<"$entry"
  tarball="$out/$name-$version.tgz"
  curl -fsSL "https://registry.npmjs.org/$name/-/$name-$version.tgz" -o "$tarball"
  actual="sha512-$(openssl dgst -sha512 -binary "$tarball" | openssl base64 -A)"
  if [[ $actual != "$integrity" ]]; then
    echo "fetch-cldr: $name-$version.tgz is $actual, npm's integrity is $integrity" >&2
    exit 1
  fi
  rm -rf "${out:?}/$name"
  mkdir -p "$out/$name"
  tar -xzf "$tarball" -C "$out/$name"
done
echo "fetch-cldr: CLDR $version in $out"
