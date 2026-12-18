#!/bin/sh
set -eu
sonames="$(sed -n 's/.*"soname": *"\([^"]*\)".*/\1/p' "$1")"
[ -n "$sonames" ] || { echo "sonames: $1 lists no soname" >&2; exit 1; }
resolved="$(ldconfig -p | awk 'NR > 1 { print $1 }')"
missing=""
count=0
for soname in $sonames; do
  count=$((count + 1))
  printf '%s\n' "$resolved" | grep -qxF "$soname" || missing="$missing $soname"
done
if [ -n "$missing" ]; then
  echo "sonames: the package installed, but$missing did not resolve; its dependencies in desktop/packaging/linux.json do not provide them" >&2
  exit 1
fi
echo "sonames: $count audited libraries resolve after installing only the package"
