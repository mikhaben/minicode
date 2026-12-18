#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
out="${TMPDIR:-/tmp}/minicode-widget-snapshot"
swiftc targets/_shared/Snapshot.swift scripts/widget-snapshot/main.swift -o "$out"
"$out" src/widgets/__fixtures__/snapshot.json
