#!/usr/bin/env bash
# Assemble and test-sign the install bundle from the component outputs.
#
#   build/package/build.sh
#
# Needs out/{kmd,mesa,vulkan-sdk,d3d12}/ (scripts/build.sh builds them) and
# the test certificate in WIN3D_SIGNING_DIR (build/signing/make-test-cert.sh).
# Writes out/package/:
#   vmlab-win3d-<version>/        the bundle (layout in docs/install.md)
#   vmlab-win3d-<version>.zip     the same, zipped with fixed timestamps
#   SHA256SUMS
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=$REPO/out/package
SIGNING_DIR=${WIN3D_SIGNING_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/vmlab/signing/win3d}
VERSION=$(cat "$REPO/installer/VERSION")
NAME=vmlab-win3d-$VERSION
B=$OUT/$NAME

need() { for f in "$@"; do [ -f "$REPO/$f" ] || { echo "missing $f; run scripts/build.sh" >&2; exit 1; }; done; }
need out/kmd/viogpu3d_x64_wow64.inf.template out/kmd/x64/viogpu3d.sys out/kmd/x64/vgpusrv.exe out/kmd/x64/viogpuap.exe
need out/kmd/BUILDINFO
# Require an explicit release build even for scripts/build.sh --package-only.
KMD_HASH=$(awk '
    $1 == "trace_build" { modes++; if (NF != 2 || $2 != "0") bad = 1 }
    $1 == "sha256" && $3 == "./x64/viogpu3d.sys" { images++; hash = $2 }
    END { if (bad || modes != 1 || images != 1) exit 1; print hash }
' "$REPO/out/kmd/BUILDINFO") || {
    echo "trace build or invalid KMD BUILDINFO; rebuild with KMD_TRACE=0" >&2
    exit 1
}
check_kmd() {
    local digest
    digest=$(sha256sum <"$1")
    [ "${digest%% *}" = "$KMD_HASH" ] || { echo "KMD image differs from BUILDINFO" >&2; exit 1; }
}
check_kmd "$REPO/out/kmd/x64/viogpu3d.sys"
[ -f "$SIGNING_DIR/test-signing.cer" ] || { echo "missing test-signing certificate" >&2; exit 1; }
for a in x64 x86; do
    need out/mesa/$a/viogpu_d3d10.dll out/mesa/$a/viogpu_wgl.dll out/mesa/$a/libvulkan_virtio.dll out/mesa/$a/virtio_icd.json \
         out/vulkan-sdk/$a/vulkan-1.dll out/vulkan-sdk/$a/vulkaninfo.exe \
         out/d3d12/$a/d3d12.dll out/d3d12/$a/vkd3dcore.dll out/d3d12/$a/dxgi-vulkan.dll
done

[ -n "$OUT" ] && [ "$OUT" != / ] || { echo "VML-88: OUT is empty or /" >&2; exit 1; }
rm -rf "$OUT"
mkdir -p "$B/driver/x64" "$B/driver/x86" "$B/runtime/x64" "$B/runtime/x86"

echo "== driver package"
[ -n "$B" ] && [ "$B" != / ] || { echo "VML-88: B is empty or /" >&2; exit 1; }
[ -n "$REPO" ] && [ "$REPO" != / ] || { echo "VML-88: REPO is empty or /" >&2; exit 1; }
cp "$REPO"/out/kmd/x64/{viogpu3d.sys,vgpusrv.exe,viogpuap.exe} "$B/driver/"
check_kmd "$B/driver/viogpu3d.sys"
python3 "$HERE/make-inf.py" "$REPO/out/kmd/viogpu3d_x64_wow64.inf.template" "$B/driver/viogpu3d.inf"
for a in x64 x86; do
    for f in viogpu_d3d10 viogpu_wgl libvulkan_virtio; do
        cp "$REPO/out/mesa/$a/$f.dll" "$B/driver/$a/${f}_$a.dll"
    done
done
# The INF names the ICD manifests by architecture; each is installed next
# to its DLL, and its library_path is relative to it.
cp "$REPO/out/mesa/x64/virtio_icd.json" "$B/driver/x64/virtio_icd.x86_64.json"
cp "$REPO/out/mesa/x86/virtio_icd.json" "$B/driver/x86/virtio_icd.x86.json"
python3 "$HERE/check-inf.py" "$B/driver/viogpu3d.inf"
"$REPO/build/signing/sign-driver.sh" "$B/driver"

echo "== runtime"
for a in x64 x86; do
    cp "$REPO"/out/vulkan-sdk/$a/{vulkan-1.dll,vulkaninfo.exe} "$B/runtime/$a/"
    cp "$REPO"/out/d3d12/$a/{d3d12.dll,vkd3dcore.dll,dxgi-vulkan.dll} "$B/runtime/$a/"
done

echo "== installer"
cp "$REPO/installer/vmlab-win3d.ps1" "$B/"
# cmd.exe needs CRLF line endings.
for f in Install.cmd Uninstall.cmd; do sed 's/\r*$/\r/' "$REPO/installer/$f" >"$B/$f"; done
sed 's/\r*$/\r/' "$REPO/installer/README.txt" >"$B/README.txt"
[ -n "$SIGNING_DIR" ] && [ "$SIGNING_DIR" != / ] || { echo "VML-88: SIGNING_DIR is empty or /" >&2; exit 1; }
cp "$SIGNING_DIR/test-signing.cer" "$B/vmlab-win3d-test.cer"

cp -r "$REPO/licenses" "$B/"
cp "$REPO/../../THIRD_PARTY_NOTICES" "$B/"

echo "== manifest and zip"
COMMIT=$(git -C "$REPO" log -1 --format=%H -- . 2>/dev/null || echo unknown)
[ -z "$(git -C "$REPO" status --porcelain -- . 2>/dev/null)" ] || COMMIT="$COMMIT-dirty"
python3 "$HERE/manifest.py" "$B" "$VERSION" "$COMMIT" "$OUT/$NAME.zip"
(cd "$OUT" && sha256sum "$NAME.zip" "$NAME/manifest.json" >SHA256SUMS)
cat "$OUT/SHA256SUMS"
echo "bundle: $B"
