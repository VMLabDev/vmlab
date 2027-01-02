#!/usr/bin/env bash
# Build every release artefact into target/dist/. Runs inside the vmlab-build
# container (`just buildbox::dist`); on a host with the same toolchains it runs
# as well.
#
#   vmlab-<version>-linux-x86_64              the release CLI, named as CI names
#                                             the release asset
#   vmlab-fastpath-<version>-linux-x86_64     the eBPF fast path's privileged
#                                             helper, the only binary that is
#                                             granted CAP_BPF and CAP_NET_ADMIN
#   vmlab-port-<version>-linux-x86_64         the port service of server mode
#                                             (unfinished), a program of its own
#   vmlab-windows-<version>-x86_64.exe        the command on Windows that runs
#                                             vmlab in WSL, from windows/, without
#                                             a signature
#   vmlab-guest-<version>.tar.gz (+ .sha256)  the strict guest bundle, from
#                                             `just guest-package`
#   vmlab-hv-<version>-linux-x86_64.tar.gz    hypervisor, viewer, desktop icons,
#                                             icon installer and virglrenderer
#     (+ .sha256)                             from in-tree hv/ via `just ci::hv-package`
#   vmlab-system-<version>.tar.gz (+ .sha256) what an install for the whole
#                                             machine needs beside the others:
#                                             the unit of the daemon,
#                                             build/vmlab-daemon.service
#   bpf/{fastpath_sockmap,xdp_switch}.bpf.o   the BPF objects rebuilt from
#                                             ebpf/ by `just ebpf-build`
#
# Tracked files are left exactly as they were. A version other than
# Cargo.toml's is stamped into Cargo.toml and into the package's own entry of
# Cargo.lock for the binary build only, and put back afterwards. The build is
# always --locked: a lock that does not match Cargo.toml fails it. The BPF rebuild
# writes over the committed objects, so the working copies are saved first and
# restored after; a rebuilt object that differs from the committed one is
# reported, and fails the build (`just ci::ebpf-verify` would reject it too).
#
# Usage: build/dist.sh [version]     (default: the version in Cargo.toml)

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
OUT="$ROOT/target/dist"
BPF_OBJS=(fastpath_sockmap.bpf.o xdp_switch.bpf.o)
BPF_DIR=src/net/fastpath/bpf
[ -n "$BPF_DIR" ] && [ "$BPF_DIR" != / ] || { echo "VML-88: BPF_DIR is empty or /" >&2; exit 1; }

log() { echo "dist: $*" >&2; }
die() {
  echo "dist: error: $*" >&2
  exit 1
}

cargo_version() { sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1; }

SAVE="$(mktemp -d)"
[ -n "$SAVE" ] && [ -d "$SAVE" ] || { echo "VML-88: SAVE is empty or not a directory" >&2; exit 1; }
restore() {
  local f
  for f in Cargo.toml Cargo.lock "${BPF_OBJS[@]}"; do
    [[ -f "$SAVE/$f" ]] || continue
    [ -n "$f" ] && [ "$f" != / ] || { echo "VML-88: f is empty or /" >&2; exit 1; }
    case "$f" in
      *.bpf.o) cp -p "$SAVE/$f" "$BPF_DIR/$f" ;;
      *) cp -p "$SAVE/$f" "$f" ;;
    esac
  done
  rm -rf "$SAVE"
}
trap restore EXIT

build_binary() {
  local version="$1"
  if [[ "$version" != "$(cargo_version)" ]]; then
    log "stamping $version into Cargo.toml and Cargo.lock for the binary build (restored after)"
    cp -p Cargo.toml Cargo.lock "$SAVE/"
    sed -i '0,/^version = ".*"$/s//version = "'"$version"'"/' Cargo.toml
    # The lock carries the package's own version. Stamp that one line too, so
    # the build stays --locked and every other entry of the lock still binds.
    sed -i '/^name = "vmlab"$/{n;s/^version = ".*"$/version = "'"$version"'"/}' Cargo.lock
    grep -xF -A1 'name = "vmlab"' Cargo.lock | grep -qxF "version = \"$version\"" ||
      die "could not stamp $version into the vmlab entry of Cargo.lock"
  fi
  log "building vmlab $version (release)"
  cargo build --release --locked --bin vmlab --bin vmlab-fastpath
  # Its crate has the version of the workspace, so it gets this one by a variable.
  VMLAB_PORT_BUILD="$version" cargo build --release --locked -p vmlab-port
  [ -n "$OUT" ] && [ "$OUT" != / ] || { echo "VML-88: OUT is empty or /" >&2; exit 1; }
  install -m 0755 target/release/vmlab "$OUT/vmlab-$version-linux-x86_64"
  install -m 0755 target/release/vmlab-fastpath "$OUT/vmlab-fastpath-$version-linux-x86_64"
  install -m 0755 target/release/vmlab-port "$OUT/vmlab-port-$version-linux-x86_64"
  if [[ -f "$SAVE/Cargo.toml" ]]; then
    cp -p "$SAVE/Cargo.toml" Cargo.toml
    cp -p "$SAVE/Cargo.lock" Cargo.lock
    rm "$SAVE/Cargo.toml" "$SAVE/Cargo.lock"
  fi
}

build_bundle() {
  local version="$1" name="vmlab-guest-$1.tar.gz"
  just guest-package "$version"
  cp "target/guest-package/$name" "target/guest-package/$name.sha256" "$OUT/"
}

build_system() {
  local name="vmlab-system-$1.tar.gz"
  # The unit of the machine (docs/plans/machine-install/DESIGN.md, section 7).
  tar -C build --owner=0 --group=0 --numeric-owner --mode=0644 \
    --mtime="@${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}" \
    -cf - vmlab-daemon.service | gzip -9n >"$OUT/$name"
  (cd "$OUT" && sha256sum "$name" >"$name.sha256")
}

# 0 when every rebuilt object matches the committed one.
build_bpf() {
  local f differ=()
  # -p both ways: the binary include_bytes!()s these, so a restored copy with
  # a fresh mtime would make the next build recompile vmlab for nothing.
  for f in "${BPF_OBJS[@]}"; do cp -p "$BPF_DIR/$f" "$SAVE/$f"; done
  just ebpf-build
  mkdir -p "$OUT/bpf"
  for f in "${BPF_OBJS[@]}"; do
    cp "$BPF_DIR/$f" "$OUT/bpf/$f"
    git show "HEAD:$BPF_DIR/$f" | cmp -s - "$OUT/bpf/$f" || differ+=("$f")
  done
  for f in "${BPF_OBJS[@]}"; do cp -p "$SAVE/$f" "$BPF_DIR/$f" && rm "$SAVE/$f"; done
  if [[ ${#differ[@]} -gt 0 ]]; then
    log "the rebuilt BPF objects differ from the committed ones: ${differ[*]}"
    log "  rebuilt copies: $OUT/bpf/ — $BPF_DIR/ is untouched; run \`just ebpf-build\` to update it"
    return 1
  fi
  log "BPF objects match the committed ones"
}

main() {
  local version="${1:-}"
  [[ -n "$version" ]] || version="$(cargo_version)"
  [[ -n "$version" ]] || die "no version given and none found in Cargo.toml"
  version="${version#v}"

  rm -rf "$OUT"
  mkdir -p "$OUT"
  build_binary "$version"
  just ci::windows-command-build "$OUT/vmlab-windows-$version-x86_64.exe"
  build_bundle "$version"
  build_system "$version"
  # The bundle takes its virglrenderer from a build of this run, never from
  # .ci-cache/ in the checkout: nothing proves what an earlier build left there.
  VMLAB_HV_VIRGL=fresh just ci::hv-package "$version"
  local bpf_ok=0
  build_bpf || bpf_ok=1

  log "artefacts in $OUT:"
  (cd "$OUT" && find . -type f -printf '%P\t%s bytes\n' | sort) >&2
  [[ "$bpf_ok" == 0 ]] || die "BPF objects differ from the committed ones (see above)"
}

main "$@"
