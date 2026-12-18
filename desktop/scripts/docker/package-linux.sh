#!/usr/bin/env bash
set -euo pipefail

if (( $# != 7 )); then
  echo "Usage: $0 <payload target> <identity> <backend rev> <product> <executable> <package base> <supplied payload or empty>" >&2
  exit 2
fi
payload_target="$1"
identity="$2"
rev="$3"
product="$4"
executable="$5"
base="$6"
supplied="$7"
payload="${supplied:-/out/host-payload}"
out=/out
pack=/tmp/pack
logs="$out/logs"
mkdir -p "$logs"

say() { echo "package-linux: $*"; }

validate() {
  node --input-type=module -e "import { assertPayloadMatches, verifyHash } from '/work/desktop/scripts/payload.mjs'; import { join } from 'node:path'; for (const [name, hash] of [['manifest.json', process.env.PAYLOAD_MANIFEST_SHA256], ['version.json', process.env.PAYLOAD_VERSION_SHA256]]) if (hash) await verifyHash(join(process.argv[2], name), hash); await assertPayloadMatches(process.argv[2], process.argv[1], { target: process.argv[3], platform: 'linux' });" "$1" "$payload" "$payload_target"
  say "assertPayloadMatches passed on ${1#/tmp/}"
}

notices() {
  local dir="$1/licenses" count=0 file
  while IFS= read -r -d '' file; do
    cmp "$file" "/work/${file#"$dir"/}"
    count=$((count + 1))
  done < <(find "$dir" -type f -print0)
  if [[ ! -f "$dir/LICENSE" || ! -f "$dir/THIRD_PARTY_NOTICES.md" ]] || (( count != ${2:-$count} )); then
    echo "Expected ${2:-the} notice files from THIRD_PARTY_NOTICES.md under ${dir#/tmp/}, actual $count" >&2
    exit 1
  fi
  echo "$count"
}

say "packaging layout tests"
(cd /work/desktop && cargo nextest run --locked -p minicode-package)
say "GPU adapter ranking test"
(cd /work/desktop && cargo nextest run --locked -p minicode-ui --test adapter_rank --no-tests fail)

if [[ -z "$supplied" && ! -f "$payload/manifest.json" ]]; then
  say "payload of backend $rev for $payload_target"
  git config --global --add safe.directory '*'
  backend="$out/backend-source/backend"
  if [[ "$(git -C "$backend" log -1 --format=%H -- .)" != "$rev" ]]; then
    echo "package-linux: $backend is not at backend revision $rev" >&2
    exit 1
  fi
  mkdir -p "$backend/target"
  ln -sfn /opt/backend-tools "$backend/target/tools"
  node --input-type=module -e "import { buildPayload } from '/work/desktop/scripts/build-payload.mjs'; process.exitCode = await buildPayload({ targetDir: '/target/payload', backend: process.argv[2], target: process.argv[1], output: '/out/host-payload' })" "$payload_target" "$backend"
fi

node --input-type=module -e "import { requirePayloadFrom } from '/work/desktop/scripts/package-macos.mjs'; import { readAppDescriptor } from '/work/desktop/scripts/app-identity.mjs'; import { readFile } from 'node:fs/promises'; await requirePayloadFrom(process.argv[1], process.argv[2]); const version = JSON.parse(await readFile(process.argv[1] + '/version.json')).version; if (process.argv[3] === 'release' && readAppDescriptor('minicode').version !== version) throw new Error('Descriptor version differs from supplied payload ' + version);" "$payload" "$rev" "$identity"
validate "$payload"

rm -rf "$pack"
(cd /work/desktop && cargo run --locked -p minicode-package -- --app minicode --identity "$identity" --target "$payload_target" --backend-rev "$rev" --payload "$payload" --out "$pack")

shopt -s nullglob
debs=("$pack"/bundle/deb/*.deb)
rpms=("$pack"/bundle/rpm/*.rpm)
images=("$pack"/bundle/appimage/*.AppImage)
for kind in debs rpms images; do
  declare -n files="$kind"
  if (( ${#files[@]} != 1 )); then
    echo "Expected one ${kind%s} package under $pack/bundle, actual ${#files[@]}" >&2
    exit 1
  fi
done

bash /work/desktop/scripts/docker/repack-appimage.sh "${images[0]}" "$pack/$executable" "$payload" "$product"

check="$(mktemp -d)"
dpkg-deb -x "${debs[0]}" "$check/deb"
validate "$check/deb/usr/lib/$product/host-payload"
notice_count="$(notices "$check/deb/usr/lib/$product")"
mkdir "$check/rpm" && bsdtar -xf "${rpms[0]}" -C "$check/rpm"
validate "$check/rpm/usr/lib/$product/host-payload"
notices "$check/rpm/usr/lib/$product" "$notice_count" >/dev/null
magic="$(od -A n -t x1 -j 8 -N 3 "${images[0]}" | tr -d ' \n')"
if [[ "$magic" != 414902 ]]; then
  echo "Expected the AppImage type 2 magic 414902 at bytes 8-10 of the shipped AppImage, actual '$magic'" >&2
  exit 1
fi
cp "${images[0]}" "$check/inspect.AppImage"
clear-appimage-magic "$check/inspect.AppImage"
(cd "$check" && APPIMAGE_EXTRACT_AND_RUN=1 ./inspect.AppImage --appimage-extract >/dev/null)
appdir="$check/squashfs-root"
validate "$appdir/usr/lib/$product/host-payload"
notices "$appdir/usr/lib/$product" "$notice_count" >/dev/null
say "deb, rpm and AppImage carry the same $notice_count notice files as the source"
libraries="$(find "$appdir" \( -name '*.so' -o -name '*.so.*' \) | wc -l)"
if (( libraries != 0 )) || [[ -e "$appdir/apprun-hooks" ]]; then
  echo "Expected no shared libraries and no apprun-hooks in the AppImage, actual $libraries libraries$( [[ -e "$appdir/apprun-hooks" ]] && echo ' and apprun-hooks')" >&2
  exit 1
fi
cmp "$appdir/usr/bin/$executable" "$pack/$executable"
say "AppImage holds no shared libraries, no linuxdeploy hooks and the built $executable"

dpkg-deb -I "${debs[0]}" > "$logs/deb-info.txt"
dpkg-deb -c "${debs[0]}" > "$logs/deb-contents.txt"
rpm -qip "${rpms[0]}" > "$logs/rpm-info.txt"
rpm -qRp "${rpms[0]}" > "$logs/rpm-requires.txt"
rpm -qlvp "${rpms[0]}" > "$logs/rpm-contents.txt"
(cd "$appdir" && find . | sort) > "$logs/appimage-contents.txt"
objdump -p "$pack/$executable" > "$logs/objdump-p.txt"
rm -rf "$check"

cp "${debs[0]}" "$out/$base.deb"
cp "${rpms[0]}" "$out/$base.rpm"
cp "${images[0]}" "$out/$base.AppImage"
(cd "$out" && sha256sum "$base.deb" "$base.rpm" "$base.AppImage" > "$base.SHA256SUMS")
say "built $base.deb, $base.rpm and $base.AppImage"
