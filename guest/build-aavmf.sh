#!/usr/bin/env bash
# Build branded AAVMF CODE (plain and secure boot) from the edk2 source that
# build-ovmf.sh pins; Debian remains the source of every aarch64 VARS template.
# Run through build/run.sh in the vmlab-build container, after
# `guest/fetch-firmware.sh aarch64`. See guest/OVMF.md, "Build branded AAVMF".
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CACHE="$SCRIPT_DIR/.cache/edk2"
OUT="$SCRIPT_DIR/dist/firmware/aarch64"
# The same pins as build-ovmf.sh: one edk2 source for every arch.
DEBIAN_VERSION="2026.08+ds-2"
EDK2_TAG="edk2-stable202608"
EDK2_COMMIT="2970e5699ba6267f3384ffab20f96647578aebc8"
ORIG="edk2_2026.08+ds.orig.tar.xz"
ORIG_SHA256="ac1c2ba6dc2f7bdfc197668a6addfc2e61736ade9182b298e54012c9b6d7e424"
DEBIAN="edk2_$DEBIAN_VERSION.debian.tar.xz"
DEBIAN_SHA256="35ff83d0b1fe7d1804ae6cd3c2e5673168ddc6750c745977e048a494bcba502b"
# Debian's qemu-efi-aarch64 pads each image to 64 MiB; vmlab keeps that layout.
FLASH_SIZE=67108864
export SOURCE_DATE_EPOCH=1786522436
export TZ=UTC LC_ALL=C PYTHON3_ENABLE=TRUE PYTHONHASHSEED=0
umask 022

die() { echo "build-aavmf: error: $*" >&2; exit 1; }
log() { echo "build-aavmf: $*" >&2; }

fetch() {
  local name="$1" sha="$2" snapshot="$3"
  [ -n "$CACHE" ] && [ "$CACHE" != / ] || { echo "VML-88: CACHE is empty or /" >&2; exit 1; }
  # Only a verified archive enters the cache, and one that fails its digest
  # (left by an older script) is downloaded again rather than kept.
  if [[ -f "$CACHE/$name" ]] && ! echo "$sha  $CACHE/$name" | sha256sum -c --quiet - >/dev/null 2>&1; then
    log "cached $name fails its digest; downloading it again"
    rm -f "$CACHE/$name"
  fi
  [[ -f "$CACHE/$name" ]] && return 0
  rm -f "$CACHE/$name.tmp"
  curl -fSL --retry 3 "https://deb.debian.org/debian/pool/main/e/edk2/${name//+/%2B}" \
    -o "$CACHE/$name.tmp" ||
    curl -fSL --retry 3 "https://snapshot.debian.org/file/$snapshot" -o "$CACHE/$name.tmp" ||
    { rm -f "$CACHE/$name.tmp"; die "download failed: $name"; }
  echo "$sha  $CACHE/$name.tmp" | sha256sum -c --quiet - ||
    { rm -f "$CACHE/$name.tmp"; die "digest mismatch: $name"; }
  mv "$CACHE/$name.tmp" "$CACHE/$name"
}

# The aarch64 cross compiler prefix: GCC_AARCH64_PREFIX when set, else the
# pinned ARM GNU toolchain of scripts/guest-toolchains.sh (stage aarch64),
# else a distro aarch64-linux-gnu-gcc on PATH.
cross_prefix() {
  local pinned="${AARCH64_GCC_DIR:-$HOME/.local/opt/arm-gnu-toolchain}/bin/aarch64-none-linux-gnu-"
  if [[ -n "${GCC_AARCH64_PREFIX:-}" ]]; then
    echo "$GCC_AARCH64_PREFIX"
  elif [[ -x "${pinned}gcc" ]]; then
    echo "$pinned"
  elif command -v aarch64-linux-gnu-gcc >/dev/null; then
    echo aarch64-linux-gnu-
  else
    die "no aarch64 cross compiler; run scripts/guest-toolchains.sh aarch64, or build through ./build/run.sh bash guest/build-firmware.sh aarch64"
  fi
}

main() {
  local tool
  for tool in curl tar xz patch make gcc g++ iasl python3 sha256sum dpkg-buildflags truncate; do
    command -v "$tool" >/dev/null || die "missing $tool; run through the build container: ./build/run.sh bash guest/build-firmware.sh aarch64"
  done
  local prefix
  prefix="$(cross_prefix)"
  "${prefix}gcc" --version >/dev/null || die "${prefix}gcc does not run"
  [[ -s "$OUT/AAVMF_VARS.fd" && -s "$OUT/AAVMF_VARS.ms.fd" ]] ||
    die "run guest/fetch-firmware.sh aarch64 first"
  grep -qx "qemu-efi-aarch64=$DEBIAN_VERSION" "$OUT/VERSION" ||
    die "Debian VARS version differs from this build's source pin"
  mkdir -p "$CACHE"
  fetch "$ORIG" "$ORIG_SHA256" 26b37cdbdecda731c4dce01705f70b457d7c12fa
  fetch "$DEBIAN" "$DEBIAN_SHA256" 74f040449371006e44653e23eb331dd620652fa7

  local work
  work="$(mktemp -d "$CACHE/build-aavmf.XXXXXX")"
  [ -n "$work" ] && [ -d "$work" ] || { echo "VML-88: work is empty or missing" >&2; exit 1; }
  # shellcheck disable=SC2064
  trap "rm -rf '$work'" EXIT
  tar -xJf "$CACHE/$ORIG" --strip-components=1 -C "$work"
  tar -xJf "$CACHE/$DEBIAN" -C "$work"
  local patch
  while IFS= read -r patch; do
    [[ -z "$patch" || "$patch" == \#* ]] && continue
    patch -d "$work" -p1 <"$work/debian/patches/$patch"
  done <"$work/debian/patches/series"
  # ArmVirtQemu.dsc includes OvmfPkg's network DSC: the same iSCSI pin.
  sed -i 's/\r$//' "$work/OvmfPkg/Include/Dsc/NetworkComponents.dsc.inc"
  patch -d "$work" -p1 <"$SCRIPT_DIR/ovmf/reproducible-iscsi-pcd.patch"
  sed -i 's/\r$//' "$work/BaseTools/Source/C/GenFw/Elf64Convert.c"
  patch -d "$work" -p1 <"$SCRIPT_DIR/ovmf/reproducible-debug-path.patch"
  sed -i 's/\r$//' "$work/ArmVirtPkg/ArmVirt.dsc.inc"
  patch -d "$work" -p1 <"$SCRIPT_DIR/aavmf/reproducible-source-path.patch"
  sed -i 's/\r$//' "$work/MdeModulePkg/Logo/Logo.c" "$work/MdeModulePkg/Logo/LogoDxe.inf"
  patch -d "$work" -p1 <"$SCRIPT_DIR/edk2/boot-logo-fw-cfg.patch"
  [ -n "$SCRIPT_DIR" ] && [ "$SCRIPT_DIR" != / ] || { echo "VML-88: SCRIPT_DIR is empty or /" >&2; exit 1; }
  cp "$SCRIPT_DIR/logo/Logo.bmp" "$work/MdeModulePkg/Logo/Logo.bmp"

  (
    cd "$work"
    unset WORKSPACE EDK_TOOLS_PATH CONF_PATH ECP_SOURCE EDK_SOURCE EFI_SOURCE ELF_PACKAGE_METADATA
    export GCC_AARCH64_PREFIX="$prefix"
    export DEB_BUILD_MAINT_OPTIONS=hardening=+all
    EXTRA_OPTFLAGS="$(dpkg-buildflags --get CFLAGS)"
    EXTRA_LDFLAGS="$(dpkg-buildflags --get LDFLAGS)"
    export EXTRA_OPTFLAGS EXTRA_LDFLAGS
    # edksetup uses unset variables internally.
    set +u
    # shellcheck disable=SC1091
    . ./edksetup.sh
    set -u
    make -C BaseTools -j "${VMLAB_OVMF_JOBS:-8}"
    python3 "$SCRIPT_DIR/ovmf/test-genfw-reproducible.py" "$work/BaseTools/Source/C/bin/GenFw"
    # The LTO stub archive Debian builds before any AArch64 platform.
    "${prefix}gcc" -c -fpic BaseTools/Bin/GccLto/liblto-aarch64.s -o BaseTools/Bin/GccLto/liblto-aarch64.a
    # debian/rules: COMMON_FLAGS, then AAVMF_NO_SECBOOT_FLAGS or
    # AAVMF_SECBOOT_FLAGS; the PCDs identify vmlab instead of Debian.
    local -a flags=(
      -a AARCH64 -t GCC -p ArmVirtPkg/ArmVirtQemu.dsc
      -n "${VMLAB_OVMF_JOBS:-8}" -b RELEASE
      -DCC_MEASUREMENT_ENABLE=TRUE -DNETWORK_HTTP_BOOT_ENABLE=TRUE
      -DNETWORK_IP6_ENABLE=TRUE -DNETWORK_TLS_ENABLE
      --pcd 'PcdFirmwareVendor=Lvmlab\0'
      --pcd 'PcdFirmwareVersionString=L2026.08+ds-2-vmlab\0'
      --pcd 'PcdFirmwareReleaseDateString=L08/12/2026\0'
      --pcd PcdUninstallMemAttrProtocol=TRUE
    )
    local mode
    for mode in plain secboot; do
      local -a extra=()
      [[ "$mode" == plain ]] || extra=(
        -DTPM2_ENABLE=TRUE -DTPM2_CONFIG_ENABLE=TRUE -DCAVIUM_ERRATUM_27456=TRUE
        -DBUILD_SHELL=FALSE -DSECURE_BOOT_ENABLE=TRUE
      )
      log "building $mode from $EDK2_TAG ($EDK2_COMMIT) with ${prefix}gcc"
      {
        printf 'RELEASE/%s:' "$mode"
        printf ' %q' "${flags[@]}" "${extra[@]}"
        printf '\n'
      } >>"$work/flags.txt"
      # ArmVirtPkg links edk2's StackCheckLib, whose per-module cookie
      # comes from two lists build.py fills from `secrets` unless they exist.
      # Seed them from fixed labels: the build repeats, and the cookies of a
      # shipped image are readable from its bytes either way.
      mkdir -p Build/ArmVirtQemu-AArch64/RELEASE_GCC
      python3 - Build/ArmVirtQemu-AArch64/RELEASE_GCC <<'PY'
import hashlib, json, os, sys
for bits in (32, 64):
    values = [
        int.from_bytes(hashlib.sha256(f"vmlab-aavmf-stack-cookie-{bits}-{i}".encode()).digest(), "little")
        % ((1 << bits) - 1)
        for i in range(100)
    ]
    with open(os.path.join(sys.argv[1], f"StackCookieValues{bits}.json"), "w") as out:
        json.dump(values, out)
PY
      build "${flags[@]}" "${extra[@]}"
      local fv="Build/ArmVirtQemu-AArch64/RELEASE_GCC/FV" dest=AAVMF_CODE.fd
      [[ "$mode" == plain ]] || dest=AAVMF_CODE.secboot.fd
      [[ "$(stat -c %s "$fv/QEMU_EFI.fd")" -le "$FLASH_SIZE" ]] || die "CODE larger than the flash"
      truncate -s "$FLASH_SIZE" "$fv/QEMU_EFI.fd" "$fv/QEMU_VARS.fd"
      cmp "$fv/QEMU_VARS.fd" "$OUT/AAVMF_VARS.fd" || die "VARS layout/content differs from Debian"
      [ -n "$fv" ] && [ "$fv" != / ] || { echo "VML-88: fv is empty or /" >&2; exit 1; }
      cp --sparse=always "$fv/QEMU_EFI.fd" "$work/$dest"
      # Defines change between modes; never reuse modules from the other build.
      rm -rf Build
    done
  )
  [ -n "$OUT" ] && [ "$OUT" != / ] || { echo "VML-88: OUT is empty or /" >&2; exit 1; }
  local dest
  for dest in AAVMF_CODE.fd AAVMF_CODE.secboot.fd; do
    cp --sparse=always "$work/$dest" "$OUT/$dest"
    chmod 0644 "$OUT/$dest"
  done
  {
    printf 'edk2_tag=%s\nedk2_commit=%s\ndebian_source=%s\nsource_date_epoch=%s\n' \
      "$EDK2_TAG" "$EDK2_COMMIT" "$DEBIAN_VERSION" "$SOURCE_DATE_EPOCH"
    printf 'source_sha256=%s\ndebian_sha256=%s\n' "$ORIG_SHA256" "$DEBIAN_SHA256"
    cat "$work/flags.txt"
    "${prefix}gcc" --version | head -n1
    "${prefix}ld" --version | head -n1
    gcc --version | head -n1
    iasl -v | grep -m1 -i version || true
    python3 --version
    sha256sum "$SCRIPT_DIR/build-aavmf.sh" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/ovmf/reproducible-iscsi-pcd.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/ovmf/reproducible-debug-path.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/aavmf/reproducible-source-path.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/ovmf/test-genfw-reproducible.py" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/edk2/boot-logo-fw-cfg.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/logo/Logo.bmp" | sed "s|$SCRIPT_DIR/||"
    (cd "$OUT" && sha256sum AAVMF_CODE.fd AAVMF_CODE.secboot.fd AAVMF_VARS.fd AAVMF_VARS.ms.fd)
  } >"$OUT/BUILDINFO"
  log "built CODE and BUILDINFO in $OUT; Debian VARS unchanged"
}

main "$@"
