#!/usr/bin/env bash
# Build the micro-VM guest boot asset: a kernel + initramfs pair per
# architecture, under guest/dist/<arch>/{vmlinuz,initramfs.img,VERSION}.
#
# The initramfs contains:
#   /init                 vmlab-cinit (static musl, built from guest/cinit)
#   /vmlab-agent          the guest agent (terminals/exec/files over the
#                         vmlab.agent.0 port; spawned by cinit — guest/agent),
#                         built by guest/build-agent.sh with its stamp
#   /bin/busybox (+sh)    busybox-static: sh, modprobe, ip, udhcpc, ifconfig...
#   /etc/udhcpc/...       the udhcpc hook script cinit drives (see cinit net.rs)
#   /sbin/mkfs.ext4       e2fsprogs (dynamic, against the bundled musl + its
#                         pinned .so closure — every byte checksum-verified)
#   /lib/modules/...      trimmed module tree (squashfs/overlay/ext4/cifs/virtio
#                         + deps from modules.dep), loaded via /etc/vmlab-modules
#
# All Alpine packages are pinned (version + sha256) and fetched from the
# v3.22 main/community repos. apk files are plain tar.gz — unpacked without
# root; the cpio owner flag maps everything to root:root.
#
# The same run fetches Debian's VARS and AAVMF and builds branded x86_64
# OVMF CODE into guest/dist/firmware/<arch>/, so everything that installs
# the guest asset installs the firmware with it.
#
# Usage: guest/build-asset.sh [arch...]      (default: x86_64 aarch64)
# VMLAB_SKIP_FIRMWARE=1 omits the firmware step when it is built separately.
# The e2e image uses this for its cached firmware stage. Unset by default,
# so guest-install, release bundles and CI still include firmware.

set -euo pipefail

ALPINE_VERSION=3.22
MIRROR="${VMLAB_ALPINE_MIRROR:-https://dl-cdn.alpinelinux.org/alpine}"

# Pinned packages: repo|name|version|sha256(x86_64)|sha256(aarch64)
# When revisions differ, version is x86_64,aarch64 in the same order as the hashes.
PACKAGES=(
  "main|linux-virt|6.12.122-r0|b65dfdaf64aeb1fc9873d2d210d98052dc6c6f0a66c04f62951c50ae65839693|2ecbf8a7f16832efa51e916b9bce0be6469be0b59df52228b2acefb55f42420d"
  "main|busybox-static|1.37.0-r24,1.37.0-r21|df999906665ef6e59baf870715fc8a19bd350788ba016747f726f29ed3040f22|0abd6363fa000084690b08e3df5500c3ea890a641d6807666c06ad2b0fa60541"
  "main|musl|1.2.5-r13|359890bc7c4dc5fee7a85192de60a471c987e4664767288578beca60a44db2c8|d616c430bcbe0bf452b7f6ea2669f2cad14e85644a7599f4f495115d021742ef"
  "main|e2fsprogs|1.47.2-r2|4e59067f388ba8338dca3babd5784799d2d434eb6c19076d17ff96e50fbb1a49|3f57194ef8a75326d95ea2ab72ef92a82349230b1686c988c09e7ee869a1d24f"
  "main|e2fsprogs-libs|1.47.2-r2|4aeee327c9d8465ca403e4283e07055c353a2e3446f69113e624c91eab2e7e9e|43118bb26b5b631affeca249dc394055b14240f40a1754b093322bf9f1623344"
  "main|libcom_err|1.47.2-r2|bb138d264fbf92ae95b355b43b0cf2ab59ce4abcb0594024bb687e3eecc490a4|f0f5ea8a160fe0ff6d0b18eff222f80a6a83eb1ca6abb913db7a902d5bd25c43"
  "main|libblkid|2.41.6-r1|ab85cd837c906979c24e5a006a81789ae9715e6e913c421c71950bdf1450164c|76a8fbfae2ab5ff50c7f30e22812c403a2d9375de85a0a0f2c288ab906d24fb4"
  "main|libuuid|2.41.6-r1|eb8fa9e042b51443a6ac8c9fa4d1dca5a1a458c5f3980bffa5167f005f47a504|24e944e8270c0626a0c2083bcdd4f3ee636923ca1f86fc32caa22c5462ce26b9"
  "main|libeconf|0.6.3-r0|fe4fbf324f84f7c8b475cfc708c5505aa630bced7b5f6289bf5ca36d9b587829|cdd4311aff72d53056134468b68a68f22829f995627b434d2f88960884319de9"
)

# Modules cinit needs (deps resolved from modules.dep below). virtio core,
# virtio-pci and virtio_console are built into linux-virt; virtio_blk and
# virtio_net are not. crc32c_generic is a runtime (request_module) dependency
# of ext4 that modules.dep cannot see — without it the scratch mount fails
# with "Cannot load crc32c driver". af_packet backs udhcpc's raw DHCP socket.
# cifs mounts the SMB volume shares (PRD §18); cmac/gcm/ccm/ctr/ghash_generic
# are its request_module crypto deps for SMB3 signing/encryption (hmac, sha*,
# aes are builtin everywhere) and nls_utf8 backs the default iocharset — none
# visible to modules.dep, same story as crc32c_generic. Which of the crypto
# set are modules varies per arch (aarch64 builds ctr/gcm/ghash in);
# resolve_modules skips the builtin ones. virtiofs mounts the vhost-user-fs
# volume devices (proto v4; fuse comes along via modules.dep).
WANTED_MODULES=(
  virtio_blk virtio_net virtio_balloon af_packet squashfs overlay crc32c_generic ext4
  cifs cmac gcm ccm ctr ghash_generic nls_utf8 virtiofs
)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CACHE_DIR="${VMLAB_APK_CACHE_DIR:-${XDG_CACHE_HOME:-${HOME:?}/.cache}/vmlab/alpine-apk}"
DIST_DIR="$SCRIPT_DIR/dist"
AGENT_DIST_DIR="${VMLAB_AGENT_DIST_DIR:-$DIST_DIR/agent}"

die() {
  echo "build-asset: error: $*" >&2
  exit 1
}

log() {
  echo "build-asset: $*" >&2
}

need() {
  local tool
  for tool in "$@"; do
    command -v "$tool" >/dev/null 2>&1 || die "missing host tool: $tool"
  done
}

rust_target_for() {
  case "$1" in
    x86_64) echo "x86_64-unknown-linux-musl" ;;
    aarch64) echo "aarch64-unknown-linux-musl" ;;
    *) die "unsupported arch '$1' (supported: x86_64 aarch64)" ;;
  esac
}

package_dir() {
  printf '%s/v%s/%s/%s\n' "$MIRROR" "$ALPINE_VERSION" "$1" "$2"
}

# The directory listing includes subpackages. Match only this package's APK.
latest_version() {
  local name="$1"
  sed -nE "s/.*href=\"$name-([0-9][0-9A-Za-z._+]*-r[0-9]+)\\.apk\".*/\\1/p" |
    LC_ALL=C sort -V | tail -n 1
}

verify_pkg() {
  local sha="$1" file="$2"
  [[ -n "$sha" ]] && printf '%s  %s\n' "$sha" "$file" |
    sha256sum -c --quiet - >/dev/null 2>&1
}

# Only publish verified downloads. Each writer uses a separate temporary file.
fetch_pkg() (
  local repo="$1" name="$2" ver="$3" sha="$4" arch="$5" temp url
  local file="$CACHE_DIR/${arch}--${name}-${ver}.apk"
  if [[ ! -f "$file" ]]; then
    mkdir -p -- "$CACHE_DIR"
    temp="$(mktemp "$CACHE_DIR/.download.XXXXXX")" || die "cannot write to $CACHE_DIR"
    [ -n "$temp" ] && [ "$temp" != / ] || exit 1
    trap 'rm -f -- "$temp"' EXIT
    log "fetching $name-$ver ($arch)"
    url="$(package_dir "$repo" "$arch")/$name-$ver.apk"
    curl -fsSL -o "$temp" "$url" ||
      die "download failed: $url (restore the pinned APK in $CACHE_DIR or run just assets-repin $name)"
    verify_pkg "$sha" "$temp" || die "sha256 mismatch for $url"
    [ -n "$file" ] && [ "$file" != / ] || exit 1
    chmod 0644 "$temp"
    mv -fT -- "$temp" "$file" || die "cannot publish $file"
  else
    verify_pkg "$sha" "$file" || die "sha256 mismatch for $file (delete it to re-download)"
  fi
  printf '%s\n' "$file"
)

# Set the caller's local repo, name, ver and sha for one architecture.
read_pin() {
  local versions sha_x86 sha_arm
  IFS='|' read -r repo name versions sha_x86 sha_arm <<<"$2"
  case "$1" in
    x86_64) ver="${versions%%,*}"; sha="$sha_x86" ;;
    aarch64) ver="${versions##*,}"; sha="$sha_arm" ;;
    *) die "unsupported arch '$1' (supported: x86_64 aarch64)" ;;
  esac
}

fetch_busybox() {
  local entry repo name ver sha
  for entry in "${PACKAGES[@]}"; do
    read_pin "$1" "$entry"
    if [[ "$name" == busybox-static ]]; then
      fetch_pkg "$repo" "$name" "$ver" "$sha" "$1"
      return
    fi
  done
  die "no pin for busybox-static"
}

cache_packages() {
  local arch entry repo name ver sha
  for arch in "$@"; do
    for entry in "${PACKAGES[@]}"; do
      read_pin "$arch" "$entry"
      fetch_pkg "$repo" "$name" "$ver" "$sha" "$arch" >/dev/null
    done
  done
}

# Upstream checks are separate from fetch_pkg so a cache hit needs no network.
# Check one listing per repository/architecture and warn once per pin.
check_upstream() {
  local arch entry repo name ver sha latest
  local -A listings=() warned=()
  for arch in "$@"; do
    for entry in "${PACKAGES[@]}"; do
      read_pin "$arch" "$entry"
      [[ ! -v 'warned[$name]' ]] || continue
      if [[ ! -v 'listings[$repo/$arch]' ]]; then
        listings[$repo/$arch]="$(curl -fsSL --connect-timeout 5 --max-time 15 \
          "$(package_dir "$repo" "$arch")/" 2>/dev/null)" || listings[$repo/$arch]=''
      fi
      latest="$(latest_version "$name" <<<"${listings[$repo/$arch]}")"
      if [[ -n "$latest" && "$latest" != "$ver" &&
        "$(printf '%s\n' "$ver" "$latest" | LC_ALL=C sort -V | tail -n 1)" == "$latest" ]]; then
        log "warning: Alpine lists $name-$latest for $arch in place of $name-$ver. Using the cached pin. Run just assets-repin $name to update it."
        warned[$name]=1
      fi
    done
  done
}

build_guest_bin() {
  local crate="$1" target="$2"
  rustup target list --installed | grep -qx "$target" \
    || die "rust target $target not installed — run: rustup target add $target"
  local -a extra_env=()
  # Cross-linking the static binary: use rustc's bundled lld unless the user
  # already configured a linker for the target.
  if [[ "$target" == aarch64-* && "$(uname -m)" != "aarch64" ]]; then
    if [[ -z "${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-}" ]]; then
      extra_env+=("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld")
    fi
  fi
  log "building $crate for $target"
  env "${extra_env[@]}" cargo build --release --target "$target" \
    --manifest-path "$SCRIPT_DIR/$crate/Cargo.toml" \
    || die "cargo build for $target failed"
}

# Resolve the wanted module names to a dependency-first, de-duplicated list
# of module paths (as they appear in modules.dep). A wanted module that is
# built into the kernel (modules.builtin, sibling of modules.dep) is skipped —
# arches differ on which of the crypto helpers are modules.
resolve_modules() {
  local depfile="$1"
  local builtinfile="${depfile%modules.dep}modules.builtin"
  shift
  local -A seen=()
  local -a order=()

  resolve_one() {
    local path="$1"
    [[ -n "${seen[$path]:-}" ]] && return 0
    seen[$path]=1
    local deps d
    deps="$(awk -F': ' -v p="$path" '$1 == p { print $2 }' "$depfile")"
    local -a dep_list=()
    read -ra dep_list <<<"$deps" || true
    for d in "${dep_list[@]}"; do
      resolve_one "$d"
    done
    order+=("$path")
  }

  local want path
  for want in "$@"; do
    path="$(awk -v w="$want" -F: '{
        p = $1; n = p
        sub(/^.*\//, "", n); sub(/\.ko(\.gz)?$/, "", n); gsub(/-/, "_", n)
        if (n == w) { print p; exit }
      }' "$depfile")"
    if [[ -z "$path" ]]; then
      if [[ -f "$builtinfile" ]] && awk -v w="$want" '{
          n = $0; sub(/^.*\//, "", n); sub(/\.ko(\.gz)?$/, "", n); gsub(/-/, "_", n)
          if (n == w) { found = 1; exit }
        } END { exit !found }' "$builtinfile"; then
        log "module $want is builtin, skipping"
        continue
      fi
      die "module $want not found in $depfile (nor builtin)"
    fi
    resolve_one "$path"
  done
  printf '%s\n' "${order[@]}"
}

stage_modules() {
  local arch="$1" root="$2" kextract="$3" kmoddir="$4"
  [ -n "$kmoddir" ] && [ -d "$kmoddir" ] && [ "$kmoddir" != / ] || die "invalid module directory"
  local kver="${kmoddir##*/}"
  local moddest="$root/lib/modules/$kver"
  mkdir -p "$moddest"
  local meta
  for meta in modules.dep modules.alias modules.builtin modules.builtin.modinfo \
    modules.symbols modules.order; do
    [ -n "$moddest" ] && [ "$moddest" != / ] || { echo "VML-88: moddest is empty or /" >&2; exit 1; }
    [[ -f "$kmoddir/$meta" ]] && cp "$kmoddir/$meta" "$moddest/"
  done

  local -a module_paths=()
  # No process substitution: die inside resolve_modules must stop the script,
  # and builtin skips make a count-based check meaningless.
  local resolved="$kextract/resolved-modules"
  resolve_modules "$kmoddir/modules.dep" "${WANTED_MODULES[@]}" >"$resolved"
  mapfile -t module_paths <"$resolved"
  [[ ${#module_paths[@]} -gt 0 ]] || die "module resolution produced no modules"
  : >"$root/etc/vmlab-modules"
  local mpath mname
  for mpath in "${module_paths[@]}"; do
    mkdir -p "$moddest/$(dirname "$mpath")"
    cp "$kmoddir/$mpath" "$moddest/$mpath"
    mname="$(basename "$mpath")"
    mname="${mname%.gz}"
    mname="${mname%.ko}"
    echo "${mname//-/_}" >>"$root/etc/vmlab-modules"
  done
  log "$arch: modules: $(tr '\n' ' ' <"$root/etc/vmlab-modules")"
}

# The udhcpc hook applies the lease and records the IP and resolver settings.
# See guest/cinit/src/net.rs for why udhcpc rather than a native DHCP client.
write_udhcpc_script() {
  local root="$1"
  mkdir -p "$root/etc/udhcpc"
  cat >"$root/etc/udhcpc/default.script" <<'EOF'
#!/bin/sh
# vmlab micro-VM udhcpc hook. busybox exports: $1 (event), $interface, $ip,
# $subnet, $router, $staticroutes, $dns, $domain. Records the lease under
# /run/vmlab-net/ for vmlab-cinit (resolv.conf + the net_up event).
set -efu
BB=/bin/busybox
STATE=/run/vmlab-net
routes="$STATE/$interface.routes"
# Give each NIC its own metric so it can renew without replacing another NIC's
# routes for the same destination. Lower-numbered NICs take precedence.
metric=$((100 + ${interface#eth}))

lease_route() {
  if [ "$3" = 0.0.0.0 ]; then
    $BB ip route "$1" "$2" dev "$interface" metric "$metric"
  else
    $BB ip route "$1" "$2" via "$3" dev "$interface" metric "$metric"
  fi
}

clear_routes() {
  if [ -f "$routes" ]; then
    while read -r destination gateway; do
      lease_route del "$destination" "$gateway" 2>/dev/null || :
    done < "$routes"
  fi
  : > "$routes"
}

apply_route() {
  if lease_route replace "$1" "$2"; then
    printf '%s %s\n' "$1" "$2" >> "$routes"
  fi
}

$BB mkdir -p "$STATE"
case "$1" in
  deconfig)
    clear_routes
    : > "$STATE/$interface.ip"
    : > "$STATE/$interface.dns"
    : > "$STATE/$interface.domain"
    $BB ifconfig "$interface" 0.0.0.0
    ;;
  bound|renew)
    clear_routes
    $BB ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}"
    if [ "${staticroutes+x}" = x ]; then
      set -- $staticroutes
      while [ "$#" -ge 2 ]; do
        apply_route "$1" "$2"
        shift 2
      done
    elif [ -n "${router:-}" ]; then
      for r in $router; do
        if lease_route replace default "$r"; then
          printf 'default %s\n' "$r" >> "$routes"
          break
        fi
      done
    fi
    printf '%s\n' ${dns:-} > "$STATE/$interface.dns"
    printf '%s\n' "${domain:-}" > "$STATE/$interface.domain"
    printf '%s\n' "$ip" > "$STATE/$interface.ip"
    ;;
esac
exit 0
EOF
  [ -n "$root" ] && [ "$root" != / ] || { echo "VML-88: root is empty or /" >&2; exit 1; }
  chmod 0755 "$root/etc/udhcpc/default.script"
}

build_arch() {
  local arch="$1"
  local target
  target="$(rust_target_for "$arch")"
  build_guest_bin cinit "$target"
  # The agent is build-agent.sh's: the same stamp and cargo environment as the
  # standalone linux-<arch> agent, so a later build-agent.sh run finds cargo's
  # fingerprint fresh instead of recompiling the crate with a different stamp.
  "$SCRIPT_DIR/build-agent.sh" "linux-$arch"

  local work root extract kextract
  work="$(mktemp -d "${TMPDIR:-/tmp}/vmlab-guest-asset.XXXXXX")"
  # shellcheck disable=SC2064  # expand $work now, not at trap time
  trap "rm -rf '$work'" RETURN
  root="$work/root"
  extract="$work/extract"
  kextract="$work/kernel"
  mkdir -p "$root" "$extract" "$kextract"

  # -- fetch + unpack the pinned packages (apk = tar.gz, no root needed) -----
  local entry repo name ver sha apk
  for entry in "${PACKAGES[@]}"; do
    read_pin "$arch" "$entry"
    apk="$(fetch_pkg "$repo" "$name" "$ver" "$sha" "$arch")"
    local dest="$extract"
    [[ "$name" == "linux-virt" ]] && dest="$kextract"
    tar -xzf "$apk" -C "$dest" --warning=no-unknown-keyword 2>/dev/null \
      || die "unpack failed: $apk"
  done

  # -- initramfs skeleton -----------------------------------------------------
  local d
  for d in bin sbin etc lib usr/bin usr/lib run proc sys dev tmp \
    rootfs rootfs-ro scratch vmlab-cfg; do
    mkdir -p "$root/$d"
  done

  # /init: the static cinit binary.
  [ -n "$SCRIPT_DIR" ] && [ "$SCRIPT_DIR" != / ] || { echo "VML-88: SCRIPT_DIR is empty or /" >&2; exit 1; }
  [ -n "$root" ] && [ "$root" != / ] || { echo "VML-88: root is empty or /" >&2; exit 1; }
  install -m 0755 "$SCRIPT_DIR/cinit/target/$target/release/vmlab-cinit" "$root/init"

  # /vmlab-agent: terminals/exec/files over vmlab.agent.0 (spawned by cinit).
  [ -n "$AGENT_DIST_DIR" ] && [ "$AGENT_DIST_DIR" != / ] || { echo "VML-88: AGENT_DIST_DIR is empty or /" >&2; exit 1; }
  install -m 0755 "$AGENT_DIST_DIR/linux-$arch/vmlab-agent" "$root/vmlab-agent"

  # busybox + the /bin/sh the udhcpc hook needs (cinit calls applets as
  # `busybox <applet>`, so no other symlinks are required).
  [ -n "$extract" ] && [ "$extract" != / ] || { echo "VML-88: extract is empty or /" >&2; exit 1; }
  install -m 0755 "$extract/bin/busybox.static" "$root/bin/busybox"
  ln -sf busybox "$root/bin/sh"
  write_udhcpc_script "$root"

  # mkfs.ext4 (+ config) and every shared library the pinned packages carry:
  # the musl loader in /lib and the dependency closure of mkfs.ext4
  # (libext2fs/libe2p/libcom_err/libblkid→libeconf/libuuid, readelf-verified).
  cp -a "$extract/sbin/mke2fs" "$extract/sbin/mkfs.ext4" "$root/sbin/"
  cp -a "$extract/etc/mke2fs.conf" "$root/etc/"
  cp -a "$extract/lib/." "$root/lib/"
  find "$extract/usr/lib" -maxdepth 1 -name '*.so*' -exec cp -a {} "$root/usr/lib/" \;

  # -- kernel + trimmed module tree -------------------------------------------
  local kver kmoddir vmlinuz
  kmoddir="$(find "$kextract/lib/modules" -mindepth 1 -maxdepth 1 -type d | head -n1)"
  [[ -n "$kmoddir" ]] || die "no module tree in linux-virt package"
  kver="$(basename "$kmoddir")"
  vmlinuz="$kextract/boot/vmlinuz-virt"
  [[ -f "$vmlinuz" ]] || die "no boot/vmlinuz-virt in linux-virt package"

  stage_modules "$arch" "$root" "$kextract" "$kmoddir"

  # -- pack --------------------------------------------------------------------
  local out="$DIST_DIR/$arch"
  mkdir -p "$out"
  (cd "$root" && find . -print0 | LC_ALL=C sort -z |
    cpio --null -o -H newc --owner=+0:+0 --quiet) | gzip -9 >"$out/initramfs.img"
  [ -n "$out" ] && [ "$out" != / ] || { echo "VML-88: out is empty or /" >&2; exit 1; }
  cp "$vmlinuz" "$out/vmlinuz"

  local cinit_rev="unknown"
  if git -C "$SCRIPT_DIR" rev-parse --short HEAD >/dev/null 2>&1; then
    cinit_rev="$(git -C "$SCRIPT_DIR" rev-parse --short HEAD)"
    # Untracked files count as dirty too (git diff alone would miss them).
    if [[ -n "$(git -C "$SCRIPT_DIR" status --porcelain -- "$SCRIPT_DIR" 2>/dev/null)" ]]; then
      cinit_rev="$cinit_rev-dirty"
    fi
  fi
  printf 'alpine=%s kernel=%s cinit=%s\n' "$ALPINE_VERSION" "$kver" "$cinit_rev" >"$out/VERSION"

  log "$arch: $(du -h "$out/initramfs.img" | cut -f1) initramfs, kernel $kver → $out"
}

main() {
  local mode=build
  case "${1:-}" in
    --package-cache-dir) printf '%s\n' "$CACHE_DIR"; return ;;
    --cache-packages|--check-upstream) mode="$1"; shift ;;
  esac
  local -a arches=("$@")
  [[ ${#arches[@]} -gt 0 ]] || arches=(x86_64 aarch64)
  case "$mode" in
    --cache-packages) cache_packages "${arches[@]}"; return ;;
    --check-upstream) check_upstream "${arches[@]}"; return ;;
  esac
  need curl tar gzip cpio sha256sum awk cargo rustup git install find
  mkdir -p "$DIST_DIR"
  local arch
  for arch in "${arches[@]}"; do
    log "building guest asset for $arch"
    build_arch "$arch"
  done
  if [[ "${VMLAB_APK_CHECK_UPSTREAM:-1}" == 1 ]]; then
    check_upstream "${arches[@]}"
  fi
  if [[ "${VMLAB_SKIP_FIRMWARE:-}" == 1 ]]; then
    log "skipping firmware build (VMLAB_SKIP_FIRMWARE=1)"
  else
    bash "$SCRIPT_DIR/build-firmware.sh" "${arches[@]}"
  fi
  log "done"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
