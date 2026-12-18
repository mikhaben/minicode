#!/bin/sh
set -eu
for file in "$@"; do
  magic="$(od -A n -t x1 -j 8 -N 3 "$file" | tr -d ' \n')"
  if [ "$magic" != "414902" ]; then
    echo "clear-appimage-magic: $file has '$magic' at bytes 8-10, not the AppImage type 2 magic 414902" >&2
    exit 1
  fi
  printf '\000\000\000' | dd of="$file" bs=1 seek=8 conv=notrunc status=none
done
