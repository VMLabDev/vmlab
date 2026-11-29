#!/bin/bash
# fetch-ivshmem.sh <dir>: download the Red Hat IVSHMEM driver that
# guest/vdisplay-windows pins (dependencies.json), check its sha256, and put
# ivshmem.inf, ivshmem.cat and ivshmem.sys of Win10/amd64 into <dir>.
set -eu
out=${1:-}
case "$out" in ""|/) echo "fetch-ivshmem.sh: give an output directory" >&2; exit 2;; esac
here=$(cd "$(dirname "$0")" && pwd)
deps=${IVSHMEM_DEPS:-$here/../../../../../guest/vdisplay-windows/dependencies.json}
url=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["ivshmem"]["url"])' "$deps")
sum=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["ivshmem"]["sha256"])' "$deps")
work=$(mktemp -d)
case "$work" in ""|/) exit 1;; esac
trap 'rm -rf -- "$work"' EXIT
curl -fsSL -o "$work/ivshmem.zip" "$url"
echo "$sum  $work/ivshmem.zip" | sha256sum -c --quiet
mkdir -p "$out"
for name in ivshmem.inf ivshmem.cat ivshmem.sys; do
    member=$(unzip -Z1 "$work/ivshmem.zip" | grep -i "Win10/amd64/$name\$" | head -n 1)
    unzip -p "$work/ivshmem.zip" "$member" > "$out/$name"
done
ls -l "$out"
