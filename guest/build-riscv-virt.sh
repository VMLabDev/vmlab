#!/usr/bin/env bash
# Build vmlab's EDK2 RISCV_VIRT (CODE and VARS) with the vmlab boot logo and
# the UEFI shell, from the edk2 source that build-ovmf.sh pins (phase 3b
# DESIGN.md F1). Run through build/run.sh in the vmlab-build container,
# after `guest/fetch-firmware.sh riscv64`, which supplies OpenSBI and its
# notice. See guest/OVMF.md, "Build EDK2 RISCV_VIRT".
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CACHE="$SCRIPT_DIR/.cache/edk2"
OUT="$SCRIPT_DIR/dist/firmware/riscv64"
# The same pins as build-ovmf.sh: one edk2 source for every arch.
DEBIAN_VERSION="2026.08+ds-2"
EDK2_TAG="edk2-stable202608"
EDK2_COMMIT="2970e5699ba6267f3384ffab20f96647578aebc8"
ORIG="edk2_2026.08+ds.orig.tar.xz"
ORIG_SHA256="ac1c2ba6dc2f7bdfc197668a6addfc2e61736ade9182b298e54012c9b6d7e424"
DEBIAN="edk2_$DEBIAN_VERSION.debian.tar.xz"
DEBIAN_SHA256="35ff83d0b1fe7d1804ae6cd3c2e5673168ddc6750c745977e048a494bcba502b"
# Debian's qemu-efi-riscv64 pads each image to 32 MiB, the size of each
# flash bank of the riscv64 `virt` machine.
FLASH_SIZE=33554432
export SOURCE_DATE_EPOCH=1786522436
export TZ=UTC LC_ALL=C PYTHON3_ENABLE=TRUE PYTHONHASHSEED=0
umask 022

die() { echo "build-riscv-virt: error: $*" >&2; exit 1; }
log() { echo "build-riscv-virt: $*" >&2; }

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

# The riscv64 cross compiler prefix: GCC_RISCV64_PREFIX when set, else the
# pinned Bootlin toolchain of scripts/guest-toolchains.sh (stage riscv64),
# else a distro riscv64-linux-gnu-gcc on PATH.
cross_prefix() {
  local pinned="${RISCV64_GCC_DIR:-$HOME/.local/opt/riscv64-gnu-toolchain}/bin/riscv64-buildroot-linux-gnu-"
  if [[ -n "${GCC_RISCV64_PREFIX:-}" ]]; then
    echo "$GCC_RISCV64_PREFIX"
  elif [[ -x "${pinned}gcc" ]]; then
    echo "$pinned"
  elif command -v riscv64-linux-gnu-gcc >/dev/null; then
    echo riscv64-linux-gnu-
  else
    die "no riscv64 cross compiler; run scripts/guest-toolchains.sh riscv64, or build through ./build/run.sh bash guest/build-firmware.sh riscv64"
  fi
}

main() {
  local tool
  for tool in curl tar xz patch make gcc g++ iasl python3 sha256sum dpkg-buildflags truncate; do
    command -v "$tool" >/dev/null || die "missing $tool; run through the build container: ./build/run.sh bash guest/build-firmware.sh riscv64"
  done
  local prefix
  prefix="$(cross_prefix)"
  "${prefix}gcc" --version >/dev/null || die "${prefix}gcc does not run"
  [[ -s "$OUT/fw_dynamic.bin" && -s "$OUT/COPYRIGHT" ]] ||
    die "run guest/fetch-firmware.sh riscv64 first"
  mkdir -p "$CACHE"
  fetch "$ORIG" "$ORIG_SHA256" 26b37cdbdecda731c4dce01705f70b457d7c12fa
  fetch "$DEBIAN" "$DEBIAN_SHA256" 74f040449371006e44653e23eb331dd620652fa7

  local work
  work="$(mktemp -d "$CACHE/build-riscv-virt.XXXXXX")"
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
  sed -i 's/\r$//' "$work/BaseTools/Source/C/GenFw/Elf64Convert.c"
  patch -d "$work" -p1 <"$SCRIPT_DIR/ovmf/reproducible-debug-path.patch"
  sed -i 's/\r$//' "$work/OvmfPkg/RiscVVirt/RiscVVirtQemu.dsc"
  patch -d "$work" -p1 <"$SCRIPT_DIR/riscv-virt/reproducible-source-path.patch"
  sed -i 's/\r$//' "$work/MdeModulePkg/Logo/Logo.c" "$work/MdeModulePkg/Logo/LogoDxe.inf"
  patch -d "$work" -p1 <"$SCRIPT_DIR/edk2/boot-logo-fw-cfg.patch"
  [ -n "$SCRIPT_DIR" ] && [ "$SCRIPT_DIR" != / ] || { echo "VML-88: SCRIPT_DIR is empty or /" >&2; exit 1; }
  cp "$SCRIPT_DIR/logo/Logo.bmp" "$work/MdeModulePkg/Logo/Logo.bmp"

  (
    cd "$work"
    unset WORKSPACE EDK_TOOLS_PATH CONF_PATH ECP_SOURCE EDK_SOURCE EFI_SOURCE ELF_PACKAGE_METADATA
    export GCC_RISCV64_PREFIX="$prefix"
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
    # debian/rules: RISCV64_FLAGS (COMMON_FLAGS); the PCDs identify vmlab
    # instead of Debian. The shell is the platform's default, said here so
    # that the image is known to carry it.
    local -a flags=(
      -a RISCV64 -t GCC -p OvmfPkg/RiscVVirt/RiscVVirtQemu.dsc
      -n "${VMLAB_OVMF_JOBS:-8}" -b RELEASE
      -DCC_MEASUREMENT_ENABLE=TRUE -DNETWORK_HTTP_BOOT_ENABLE=TRUE
      -DNETWORK_IP6_ENABLE=TRUE -DNETWORK_TLS_ENABLE
      -DBUILD_SHELL=TRUE
      --pcd 'PcdFirmwareVendor=Lvmlab\0'
      --pcd 'PcdFirmwareVersionString=L2026.08+ds-2-vmlab\0'
      --pcd 'PcdFirmwareReleaseDateString=L08/12/2026\0'
    )
    log "building RISCV_VIRT from $EDK2_TAG ($EDK2_COMMIT) with ${prefix}gcc"
    {
      printf 'RELEASE:'
      printf ' %q' "${flags[@]}"
      printf '\n'
    } >"$work/flags.txt"
    # StackCheckLib's per-module cookies come from two lists build.py fills
    # from `secrets` unless they exist. Seed them from fixed labels: the
    # build repeats, and the cookies of a shipped image are readable from
    # its bytes either way.
    mkdir -p Build/RiscVVirtQemu/RELEASE_GCC
    python3 - Build/RiscVVirtQemu/RELEASE_GCC <<'PY'
import hashlib, json, os, sys
for bits in (32, 64):
    values = [
        int.from_bytes(hashlib.sha256(f"vmlab-riscv-virt-stack-cookie-{bits}-{i}".encode()).digest(), "little")
        % ((1 << bits) - 1)
        for i in range(100)
    ]
    with open(os.path.join(sys.argv[1], f"StackCookieValues{bits}.json"), "w") as out:
        json.dump(values, out)
PY
    build "${flags[@]}"
    local fv="Build/RiscVVirtQemu/RELEASE_GCC/FV" name
    for name in RISCV_VIRT_CODE.fd RISCV_VIRT_VARS.fd; do
      [[ "$(stat -c %s "$fv/$name")" -le "$FLASH_SIZE" ]] || die "$name larger than the flash"
      truncate -s "$FLASH_SIZE" "$fv/$name"
      [ -n "$fv" ] && [ "$fv" != / ] || { echo "VML-88: fv is empty or /" >&2; exit 1; }
      cp --sparse=always "$fv/$name" "$work/$name"
    done
    # The image carries the UEFI shell (a file of its DXE volume).
    [[ -s "Build/RiscVVirtQemu/RELEASE_GCC/RISCV64/Shell.efi" ]] || die "the build has no Shell.efi"
  )
  [ -n "$OUT" ] && [ "$OUT" != / ] || { echo "VML-88: OUT is empty or /" >&2; exit 1; }
  local name
  for name in RISCV_VIRT_CODE.fd RISCV_VIRT_VARS.fd; do
    cp --sparse=always "$work/$name" "$OUT/$name"
    chmod 0644 "$OUT/$name"
  done
  # OpenSBI's notice (fetch-firmware.sh) and then EDK2's, Debian's
  # debian/copyright of the source package, as for OVMF and AAVMF. A rerun
  # replaces the EDK2 part rather than adding a second one.
  sed -i '/^== edk2 /,$d' "$OUT/COPYRIGHT"
  {
    printf '\n== edk2 %s: debian/copyright ==\n\n' "$DEBIAN_VERSION"
    cat "$work/debian/copyright"
  } >>"$OUT/COPYRIGHT"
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
    sha256sum "$SCRIPT_DIR/build-riscv-virt.sh" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/ovmf/reproducible-debug-path.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/riscv-virt/reproducible-source-path.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/ovmf/test-genfw-reproducible.py" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/edk2/boot-logo-fw-cfg.patch" | sed "s|$SCRIPT_DIR/||"
    sha256sum "$SCRIPT_DIR/logo/Logo.bmp" | sed "s|$SCRIPT_DIR/||"
    (cd "$OUT" && sha256sum RISCV_VIRT_CODE.fd RISCV_VIRT_VARS.fd fw_dynamic.bin)
  } >"$OUT/BUILDINFO"
  log "built CODE, VARS and BUILDINFO in $OUT"
}

main "$@"
