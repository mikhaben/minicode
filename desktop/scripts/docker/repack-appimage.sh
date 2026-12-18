#!/usr/bin/env bash
set -euo pipefail

if (( $# != 4 )); then
  echo "Usage: $0 <AppImage> <built executable> <host payload> <product>" >&2
  exit 2
fi
appimage="$(readlink -f "$1")"
binary="$(readlink -f "$2")"
payload="$(readlink -f "$3")"
product="$4"
executable="$(basename "$binary")"
appimagetool=/opt/appimagetool/appimagetool.AppImage
case "$(uname -m)" in
  x86_64) payload_target=linux-x64 ;;
  aarch64) payload_target=linux-arm64 ;;
  *) echo "Expected x86_64 or aarch64, actual $(uname -m)" >&2; exit 1 ;;
esac
[[ -x "$appimagetool" ]] || { echo "No appimagetool at $appimagetool; the linux-native image provides it" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

inspect="$work/inspect.AppImage"
cp "$appimage" "$inspect"
clear-appimage-magic "$inspect"
chmod +x "$inspect"
offset="$(APPIMAGE_EXTRACT_AND_RUN=1 "$inspect" --appimage-offset | tr -d '[:space:]')"
size="$(wc -c < "$appimage")"
if ! [[ "$offset" =~ ^[0-9]+$ ]] || (( offset <= 0 || offset >= size )); then
  echo "Expected runtime offset between 0 and AppImage size $size, actual '$offset'" >&2
  exit 1
fi
head -c "$offset" "$appimage" > "$work/runtime"
(cd "$work" && APPIMAGE_EXTRACT_AND_RUN=1 "$inspect" --appimage-extract >/dev/null)
appdir="$work/squashfs-root"
resources="$appdir/usr/lib/$product"
if [[ ! -x "$appdir/usr/bin/$executable" || ! -x "$resources/host-payload/$payload_target/minicode-host" || ! -f "$resources/licenses/THIRD_PARTY_NOTICES.md" ]]; then
  echo "Expected executable usr/bin/$executable, usr/lib/$product/host-payload/$payload_target/minicode-host and usr/lib/$product/licenses/THIRD_PARTY_NOTICES.md in $appimage" >&2
  exit 1
fi

mv "$resources/licenses" "$work/licenses"
rm -rf "$appdir/usr/lib" "$appdir/usr/share/doc" "$appdir/usr/share/glib-2.0" "$appdir/apprun-hooks" "$appdir/AppRun.wrapped" "$appdir/AppRun"
mkdir -p "$resources"
mv "$work/licenses" "$resources/licenses"
cp -a "$payload" "$resources/host-payload"
cp -a "$binary" "$appdir/usr/bin/$executable"
printf '#!/bin/sh\nHERE="$(dirname "$(readlink -f "$0")")"\nexec "$HERE/usr/bin/%s" "$@"\n' "$executable" > "$appdir/AppRun"
chmod 0755 "$appdir/AppRun"

leftover="$(find "$appdir" \( -name '*.so' -o -name '*.so.*' \) -print -quit)"
if [[ -n "$leftover" ]]; then
  echo "Bundled shared library remains after repacking: ${leftover#"$appdir"/}" >&2
  exit 1
fi

(cd "$work" && ARCH="$(uname -m)" APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" --appimage-extract-and-run \
  --no-appstream --runtime-file "$work/runtime" "$appdir" "$work/out.AppImage")
chmod 0755 "$work/out.AppImage"
mv "$work/out.AppImage" "$appimage"
echo "repack-appimage: $appimage holds no shared libraries, the built $executable, the unchanged host payload and the notices"
