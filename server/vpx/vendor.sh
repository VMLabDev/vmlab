#!/bin/sh
# Puts the source of libvpx into vendor/libvpx: the release that is named here, without
# the parts that vmlab does not build. Nothing in it is changed. For a new version
# change both lines, run this, and go through "Known faults" in README.md.
set -eu

version=1.17.0
sha256=1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
[ -n "$here" ] && [ "$here" != / ] && [ -n "$work" ] && [ "$work" != / ] || exit 1
trap 'rm -rf -- "${work:?}"' EXIT

curl -fsSL "https://github.com/webmproject/libvpx/archive/refs/tags/v$version.tar.gz" -o "$work/source.tar.gz"
echo "$sha256  $work/source.tar.gz" | sha256sum -c -
tar xzf "$work/source.tar.gz" -C "$work"
cd "$work/libvpx-$version"

# No VP8, no programs, no tests, and only the code for x86.
rm -rf ./build_debug ./examples ./test ./tools ./vp8
find ./third_party -mindepth 1 -maxdepth 1 ! -name x86inc -exec rm -rf {} +
find . -type d \( -name arm -o -name mips -o -name ppc -o -name loongarch \) -prune -exec rm -rf {} +
find . -maxdepth 1 -type f ! -name LICENSE ! -name PATENTS ! -name AUTHORS \
    ! -name CHANGELOG ! -name README ! -name configure ! -name '*.mk' -exec rm -f {} +

rm -rf -- "${here:?}/vendor/libvpx"
mkdir -p "$here/vendor"
cp -R "$work/libvpx-$version" "$here/vendor/libvpx"
