#!/bin/sh
# install.sh — install the vmlab CLI, guest assets and config-weave for playbooks.
#
#   curl -fsSL https://vmlab.io/install.sh | sh                       # latest stable
#   curl -fsSL https://vmlab.io/install.sh | sh -s -- --pre           # latest pre-release
#   curl -fsSL https://vmlab.io/install.sh | sh -s -- --version 0.2.0-alpha
#
# vmlab is pre-release only for now, so use --pre (or --version) — a plain run
# targets stable, which does not exist yet.
#
# Options / environment:
#   --version <X>     install version X (e.g. 0.2.0-alpha); or set VMLAB_VERSION
#   --pre             install the newest pre-release
#   --bin-dir <dir>   install into <dir> (default: $VMLAB_INSTALL_DIR or ~/.local/bin)
#   --guest-dir <dir> install the guest assets into <dir> (default: $VMLAB_GUEST_DIR,
#                     else ~/.local/share/vmlab/guest — where vmlab looks for them)
#   --no-guest        install the binary only, not the guest assets
#   --fastpath        grant the eBPF network fast path's helper (vmlab-fastpath)
#                     CAP_BPF and CAP_NET_ADMIN through sudo, without asking
#   --no-fastpath     do not offer them; or set VMLAB_FASTPATH_CAPS=yes|no
#   --skip-checks     do not report missing runtime tools after installing
#   --insecure-skip-signature  skip cosign authentication (unsafe), but still
#                     verify SHA256SUMS; or VMLAB_INSECURE_SKIP_SIGNATURE=1
#                     Without cosign the default is to refuse installation.
#                     Skipping permits an attacker to replace both assets and
#                     checksums. Use only with an independently trusted source.
#   --release-key <file>  verify a key-signed release with this cosign public
#                     key, not the one in this script; or VMLAB_RELEASE_KEY.
#                     For testing a local build: whoever picks the key picks
#                     whom the installer trusts.
#   --fetch <asset>   install nothing: download the named asset of the release
#                     into the current directory, after the same signature
#                     check and against the signed SHA256SUMS. For the
#                     vmlab-hv bundle, which this script does not install.
#   --help            show this help
#
#   VMLAB_RELEASE_BASE_URL  where releases are downloaded from, as
#                     <base>/v<version>/<asset> (default:
#                     https://github.com/VMLabDev/vmlab/releases/download);
#                     point it at a local server to test the installer
#
# The guest assets — the container micro-VM kernel/initramfs, every in-guest
# agent build and the UEFI firmware vmlab boots its VMs with (OVMF/AAVMF,
# secure boot included) — come from the same release as the binary
# (vmlab-guest-<version>.tar.gz, checked against signed SHA256SUMS) and replace
# whatever an older install left in the guest directory. A failed download
# stops an upgrade when the destination already holds guest assets.
#
# The network fabric needs no privilege. Its optional eBPF fast path needs
# CAP_BPF and CAP_NET_ADMIN, held by one small helper, vmlab-fastpath,
# installed beside vmlab. The daemons start it and ask it, over a closed
# request protocol, to create taps and to load, attach and update vmlab's own
# BPF programs; it refuses anything else. An install as an ordinary user can
# give the helper those capabilities as file capabilities (`sudo setcap`). The
# grant goes to a copy root holds and has checked against the signed checksum,
# never to whatever is at the helper's path at that moment. Run
# from a terminal, the installer asks with a default of no; non-interactive
# installs grant nothing unless --fastpath is explicit. The vmlab binary itself
# never gets a capability. Replacing the helper drops them, so every install
# requires consent again. File capabilities go to whoever executes the file,
# so the helper is installed mode 0700, and it refuses a caller that is not
# the owner of its file.
#
# The prebuilt binary runs on Linux x86_64, including Windows via WSL 2.
# x86 guests and lab containers require vmlab-hv and /dev/kvm. vmlab-hv
# emulates aarch64 and riscv64 guests; QEMU runs them only when a setting
# names it. The installer reports missing runtime tools.

set -eu

REPO="VMLabDev/vmlab"
SOURCE_BUILD="cargo install --git https://github.com/VMLabDev/vmlab --locked"

# ── Release signatures ──────────────────────────────────────────────────────
# Authenticate SHA256SUMS.key.bundle with the release key only.
# RELEASE_KEY holds the same public key as build/release-signing.pub. A
# release signed by another key is refused. Empty, it would trust no key and
# refuse every key-signed release. `just release::trust <cosign.pub>` writes
# it and the file together (docs/agents/release-gate.md).
RELEASE_KEY='-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEdJtVT5BAlVyiYuqEcgPFxsP5/90K
i7p71qR5nuN4Kci629Qf9sz2FIm3LIaHNbIQm2JHDJBkMLgM+K2O/M0l7Q==
-----END PUBLIC KEY-----'

VERSION="${VMLAB_VERSION:-}"
BIN_DIR="${VMLAB_INSTALL_DIR:-$HOME/.local/bin}"
GUEST_DIR="${VMLAB_GUEST_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/vmlab/guest}"
BASE_URL="${VMLAB_RELEASE_BASE_URL:-https://github.com/$REPO/releases/download}"
PRE=0
SKIP_CHECKS=0
INSECURE_SKIP_SIGNATURE="${VMLAB_INSECURE_SKIP_SIGNATURE:-0}"
RELEASE_KEY_FILE="${VMLAB_RELEASE_KEY:-}"
NO_GUEST=0
FETCH=""
FASTPATH="${VMLAB_FASTPATH_CAPS:-ask}"

err() { printf 'error: %s\n' "$1" >&2; exit 1; }
warn() { printf '\nwarning: %s\n' "$1" >&2; }

usage() {
  printf '%s\n' \
    'Usage: install.sh [--version X | --pre] [options]' \
    '  --bin-dir DIR       binary destination (default ~/.local/bin)' \
    '  --guest-dir DIR     guest assets destination' \
    '  --no-guest          binary only' \
    '  --fastpath          request eBPF capabilities (privileged)' \
    '  --no-fastpath       do not request capabilities' \
    '  --skip-checks       skip runtime tool checks' \
    '  --insecure-skip-signature  unsafe: skip cosign, still check SHA256SUMS' \
    '  --release-key FILE  cosign public key for a key-signed release (testing)' \
    '  --fetch ASSET       download verified ASSET here, refusing existing names' \
    '  --help              show this help'
  exit "${1:-0}"
}

# ── Parse args ──────────────────────────────────────────────────────────────
while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || err "--version needs an argument"; VERSION="$2"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; shift ;;
    --pre) PRE=1; shift ;;
    --bin-dir) [ $# -ge 2 ] || err "--bin-dir needs an argument"; BIN_DIR="$2"; shift 2 ;;
    --bin-dir=*) BIN_DIR="${1#--bin-dir=}"; shift ;;
    --guest-dir) [ $# -ge 2 ] || err "--guest-dir needs an argument"; GUEST_DIR="$2"; shift 2 ;;
    --guest-dir=*) GUEST_DIR="${1#--guest-dir=}"; shift ;;
    --no-guest) NO_GUEST=1; shift ;;
    --fastpath) FASTPATH=yes; shift ;;
    --no-fastpath) FASTPATH=no; shift ;;
    --skip-checks) SKIP_CHECKS=1; shift ;;
    --insecure-skip-signature) INSECURE_SKIP_SIGNATURE=1; shift ;;
    --release-key) [ $# -ge 2 ] || err "--release-key needs an argument"; RELEASE_KEY_FILE="$2"; shift 2 ;;
    --release-key=*) RELEASE_KEY_FILE="${1#--release-key=}"; shift ;;
    --fetch) [ $# -ge 2 ] && [ -n "$2" ] || err "--fetch needs an argument"; FETCH="$2"; shift 2 ;;
    --fetch=*) FETCH="${1#--fetch=}"; [ -n "$FETCH" ] || err "--fetch needs an argument"; shift ;;
    -h|--help) usage 0 ;;
    -*) err "unknown option: $1 (try --help)" ;;
    *) [ -z "$VERSION" ] || err "unexpected argument: $1"; VERSION="$1"; shift ;;
  esac
done

# A fetched asset is written under its own name into the current directory:
# one plain file name, never a path.
case "$FETCH" in
  [!A-Za-z0-9]*|*[!A-Za-z0-9._-]*) err "--fetch takes the file name of one release asset, not '$FETCH'" ;;
esac

case "$FASTPATH" in
  ask|yes|no) ;;
  *) err "VMLAB_FASTPATH_CAPS must be yes, no or ask, not '$FASTPATH'" ;;
esac

have() { command -v "$1" >/dev/null 2>&1; }

case "$INSECURE_SKIP_SIGNATURE" in
  0|1) ;;
  *) err "VMLAB_INSECURE_SKIP_SIGNATURE must be 0 or 1" ;;
esac

# ── HTTP helper (curl or wget) ──────────────────────────────────────────────
# download_file returns 44 for HTTP 404, and 1 for other failures.
if command -v curl >/dev/null 2>&1; then
  http_get()      { curl -fsSL "$1"; }
  download_file() (
    if status="$(curl -fsSL -o "$2" "$1" -w '%{http_code}')"; then
      exit 0
    elif [ "$?" -eq 22 ] && [ "$status" = 404 ]; then
      exit 44
    fi
    exit 1
  )
  latest_url() { curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest"; }
elif command -v wget >/dev/null 2>&1; then
  http_get()      { wget -qO- "$1"; }
  download_file() (
    if response="$(LC_ALL=C wget --no-verbose --server-response -O "$2" "$1" 2>&1)"; then
      exit 0
    elif [ "$?" -eq 8 ]; then
      status="$(printf '%s\n' "$response" | awk '$1 ~ /^HTTP\// {status=$2} END {print status}')"
      if [ "$status" = 404 ]; then exit 44; fi
    fi
    exit 1
  )
  latest_url() {
    wget --server-response -O /dev/null "https://github.com/$REPO/releases/latest" 2>&1 |
      sed -n 's/^[[:space:]]*[Ll]ocation: \([^[:space:]]*\).*/\1/p' | tail -n1
  }
else
  err "need curl or wget on PATH"
fi

# Pull the first "tag_name": "..." out of a GitHub API JSON response.
first_tag() { sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1; }

# Pin both upstream artifacts for SECRET_VAR_FILE_SINCE in src/labd/playbook_vars.rs.
WEAVE_VERSION=0.12.2-alpha
WEAVE_LINUX_SHA=1c20d5aec91e64c73b6488ad87727e7f5ed3d83d97ed7c3e26ca4f3c670250ff
WEAVE_WINDOWS_SHA=0bfa269b78b22b991ee68f6d61c7170d9da7aedd44a33c160799f49c72a846a1
weave_manual="To build config-weave manually on Linux or WSL 2:
  git clone --branch v$WEAVE_VERSION https://github.com/Configweave/config-weave.git && cd config-weave && just install"

# ── Detect platform ─────────────────────────────────────────────────────────
os="$(uname -s)"
arch="$(uname -m)"
case "$arch" in
  x86_64|amd64) arch="x86_64" ;;
esac
case "$os" in
  Linux)
    [ "$arch" = "x86_64" ] || err "no prebuilt binary for Linux/$arch — build from source:
  $SOURCE_BUILD
$weave_manual"
    suffix="linux-x86_64" ;;
  Darwin)
    err "no macOS build — vmlab runs on Linux (or Windows via WSL 2).
$weave_manual" ;;
  *)
    err "unsupported platform: $os/$arch — vmlab runs on Linux (or Windows via WSL 2).
$weave_manual" ;;
esac

# ── Resolve version ─────────────────────────────────────────────────────────
if [ -n "$VERSION" ]; then
  tag="v${VERSION#v}"
elif [ "$PRE" -eq 1 ]; then
  releases="$(http_get "https://api.github.com/repos/$REPO/releases")" ||
    err "could not fetch releases from the GitHub API for $REPO"
  tag="$(printf '%s\n' "$releases" | first_tag)"
  [ -n "$tag" ] || err "could not find any release for $REPO"
else
  tag="$(http_get "https://api.github.com/repos/$REPO/releases/latest" 2>/dev/null | first_tag || true)"
  if [ -z "$tag" ]; then
    resolved="$(latest_url 2>/dev/null || true)"
    case "$resolved" in
      https://github.com/"$REPO"/releases/tag/v*) tag="${resolved##*/}" ;;
    esac
  fi
  [ -n "$tag" ] || err "no stable release published yet.
vmlab is pre-release only for now — re-run with --pre to get the newest pre-release:
  curl -fsSL https://vmlab.io/install.sh | sh -s -- --pre
See $( printf 'https://github.com/%s/releases' "$REPO" )"
fi

ver="${tag#v}"
case "$ver" in
  ''|*[!0-9A-Za-z.-]*) err "invalid release version" ;;
esac
if [ "$INSECURE_SKIP_SIGNATURE" -eq 1 ]; then
  warn "INSECURE: skipping release signature verification. An attacker can replace both the assets and SHA256SUMS to execute malicious code. Checksums alone do not authenticate the release."
else
  # Match the verifier pinned by scripts/install-cosign.sh and build/Dockerfile.
  required_cosign=v2.6.1
  have cosign || err "need cosign $required_cosign on PATH to verify release signatures"
  version_output="$(cosign version 2>&1)" || err "cannot read cosign version, need cosign $required_cosign"
  version="$(printf '%s\n' "$version_output" | awk '$1 == "GitVersion:" && NF == 2 {print $2}')"
  [ "$version" = "$required_cosign" ] || err "need cosign $required_cosign on PATH to verify release signatures"
fi
have sha256sum || err "need sha256sum on PATH to verify release assets"
asset="vmlab-${ver}-${suffix}"
BASE_URL="${BASE_URL%/}"
url="$BASE_URL/$tag/$asset"

# ── Download + install ──────────────────────────────────────────────────────
[ -n "$FETCH" ] || printf 'Installing vmlab %s to %s\n' "$ver" "$BIN_DIR"

verify_dir="$(mktemp -d)"
[ -n "$verify_dir" ] && [ "$verify_dir" != / ] || err "unsafe verification directory"
cleanup_release() {
  [ -n "$verify_dir" ] && [ "$verify_dir" != / ] || return 1
  rm -rf "$verify_dir"
}
trap cleanup_release EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
download_file "$BASE_URL/$tag/SHA256SUMS" "$verify_dir/SHA256SUMS" || err "release has no checksum manifest"

# The public half of the release key as a file, or nothing when the switch is off.
release_key() {
  if [ -n "$RELEASE_KEY_FILE" ]; then
    [ -s "$RELEASE_KEY_FILE" ] || err "no release key at $RELEASE_KEY_FILE"
    warn "verifying with the release key $RELEASE_KEY_FILE, not the one of this installer."
    printf '%s\n' "$RELEASE_KEY_FILE"
  elif [ -n "$RELEASE_KEY" ]; then
    printf '%s\n' "$RELEASE_KEY" > "$verify_dir/release-key.pub"
    printf '%s\n' "$verify_dir/release-key.pub"
  fi
}

# verify_signature: authenticate SHA256SUMS, or end the install. A key-signed
# release is taken only when a release key is known. The signature of a key
# pair is in no transparency log, so that check is turned off for it alone.
verify_signature() {
  key="$(release_key)" || exit 1
  download_file "$BASE_URL/$tag/SHA256SUMS.key.bundle" "$verify_dir/SHA256SUMS.key.bundle" || {
    if [ "$?" -eq 44 ]; then
      [ -z "$RELEASE_KEY_FILE" ] || err "release has no key signature (SHA256SUMS.key.bundle) for --release-key"
      err "release has no key signature (SHA256SUMS.key.bundle). Installing it requires --insecure-skip-signature"
    fi
    err "download failed: $BASE_URL/$tag/SHA256SUMS.key.bundle"
  }
  [ -n "$key" ] || err "this release is signed with a release key, and this installer has none to verify it with. Get the current installer from https://vmlab.io/install.sh"
  cosign verify-blob --key "$key" --bundle "$verify_dir/SHA256SUMS.key.bundle" \
    --insecure-ignore-tlog=true "$verify_dir/SHA256SUMS" \
    || err "release signature verification failed"
}

[ "$INSECURE_SKIP_SIGNATURE" -eq 1 ] || verify_signature

verify_asset() {
  # Match one exact basename, never interpret paths supplied by a manifest.
  want="$(awk -v name="$1" '$2 == name && NF == 2 {print $1}' "$verify_dir/SHA256SUMS")"
  [ "${#want}" -eq 64 ] || err "missing or duplicate checksum for $1"
  case "$want" in *[!0-9a-f]*) err "invalid checksum for $1" ;; esac
  got="$(sha256sum "$2" | cut -d' ' -f1)" || err "cannot compute SHA256 for $1"
  [ "$want" = "$got" ] || err "checksum mismatch for $1"
}

# ── Fetch one asset ─────────────────────────────────────────────────────────
# --fetch: the asset reaches the current directory only after its bytes match
# the line of the authenticated SHA256SUMS. The .sha256 file a release has
# beside an asset is covered by no signature and is never read here.
if [ -n "$FETCH" ]; then
  fetch_tmp="$verify_dir/$FETCH"
  download_file "$BASE_URL/$tag/$FETCH" "$fetch_tmp" || err "download failed: $BASE_URL/$tag/$FETCH"
  verify_asset "$FETCH" "$fetch_tmp"
  [ -n "$fetch_tmp" ] && [ "$fetch_tmp" != / ] || err "fetch_tmp is empty or /"
  # Some versions of mv -n report success even when they skip the move.
  mv -nT -- "$fetch_tmp" "./$FETCH" && [ ! -e "$fetch_tmp" ] \
    || err "cannot save ./$FETCH without overwriting an existing path"
  printf 'Fetched: %s (verified against SHA256SUMS of vmlab %s)\n' "$FETCH" "$ver"
  exit 0
fi

tmp="$verify_dir/$asset"
download_file "$url" "$tmp" || err "download failed: $url
The release may not exist or may lack a $suffix asset. See https://github.com/$REPO/releases"
verify_asset "$asset" "$tmp"

# ── Fast-path helper ────────────────────────────────────────────────────────
# vmlab-fastpath, the only binary the fast path's capabilities go to. The
# daemons look for it beside vmlab. A release without it costs only the fast
# path: the userspace fabric carries every lab without it.
#
# It is downloaded and verified before vmlab is replaced: the daemons and the
# helper exchange no version, so a helper this script refuses must not end
# with the new vmlab beside the helper of the earlier install.
helper_asset="vmlab-fastpath-${ver}-${suffix}"
helper_tmp="$verify_dir/$helper_asset"
HELPER=""
HELPER_SHA=""
if awk -v name="$helper_asset" '$2 == name {found=1} END {exit !found}' "$verify_dir/SHA256SUMS"; then
  download_file "$BASE_URL/$tag/$helper_asset" "$helper_tmp" \
    || err "download failed: $BASE_URL/$tag/$helper_asset"
  verify_asset "$helper_asset" "$helper_tmp"
  HELPER_SHA="$want"
  HELPER="$BIN_DIR/vmlab-fastpath"
fi

# ── Port service of server mode ─────────────────────────────────────────────
# vmlab-port, unfinished. Nothing starts it: `vmlab server install` copies it
# to where root owns it. A release without it installs as before.
port_asset="vmlab-port-${ver}-${suffix}"
port_tmp=""
if awk -v name="$port_asset" '$2 == name {found=1} END {exit !found}' "$verify_dir/SHA256SUMS"; then
  port_tmp="$verify_dir/$port_asset"
  download_file "$BASE_URL/$tag/$port_asset" "$port_tmp" \
    || err "download failed: $BASE_URL/$tag/$port_asset"
  verify_asset "$port_asset" "$port_tmp"
fi

[ -n "$BIN_DIR" ] && [ "$BIN_DIR" != / ] || err "BIN_DIR is empty or /"
mkdir -p -- "$BIN_DIR"

# Check exact release bytes without executing a previous install or needing
# a Windows runtime. Verify both downloads before replacing either binary.
weave_dir="${XDG_DATA_HOME:-$HOME/.local/share}/config-weave/bin"
weave_linux=config-weave-linux-x86_64
weave_windows=config-weave-windows-x86_64.exe
prepare_weave() {
  if [ -f "$weave_dir/$1" ] && [ "$(sha256sum < "$weave_dir/$1" | cut -d' ' -f1)" = "$2" ]; then
    return 0
  fi
  weave_url="https://github.com/Configweave/config-weave/releases/download/v$WEAVE_VERSION/$1"
  download_file "$weave_url" "$verify_dir/$1" || err "download failed: $weave_url
$weave_manual"
  [ "$(sha256sum < "$verify_dir/$1" | cut -d' ' -f1)" = "$2" ] || err "checksum mismatch for $1
$weave_manual"
}

if [ "$NO_GUEST" -eq 0 ]; then
  prepare_weave "$weave_linux" "$WEAVE_LINUX_SHA"
  prepare_weave "$weave_windows" "$WEAVE_WINDOWS_SHA"
fi

# ── Guest assets ────────────────────────────────────────────────────────────
# An upgrade must not run the new CLI with an earlier guest bundle.
# A first install can still proceed without optional guest assets.
guest_fallback() {
  if [ -e "$GUEST_DIR" ] || [ -L "$GUEST_DIR" ]; then
    err "$1
Leaving the existing installation unchanged. Retry to upgrade the guest assets too."
  fi
  warn "$1
Continuing without guest assets. A VM cloned from a
published template needs none (a UEFI one falls back to the host's OVMF), but
a lab container and a template build both do. Build them from source instead:
  git clone https://github.com/$REPO && cd vmlab && just guest-install"
}

guest_ready=0
prepare_guest() {
  [ -n "$GUEST_DIR" ] && [ "$GUEST_DIR" != / ] || err "unsafe guest directory"
  # Never delete an arbitrary directory supplied through --guest-dir. Adopt
  # only owned directories with the bundle layout, regardless of old markers.
  previous_guest=""
  if [ -e "$GUEST_DIR" ] || [ -L "$GUEST_DIR" ]; then
    previous_guest="$(stat -c %d:%i -- "$GUEST_DIR")"
    if [ -L "$GUEST_DIR" ] || [ ! -d "$GUEST_DIR" ] \
      || [ "$(stat -c %u -- "$GUEST_DIR" 2>/dev/null || true)" != "$(id -u)" ]; then
      err "refusing to replace symlink or non-owned guest directory $GUEST_DIR."
    fi
    if [ ! -d "$GUEST_DIR/agent" ] || [ ! -d "$GUEST_DIR/firmware" ] \
      || [ ! -f "$GUEST_DIR/agent/linux-x86_64/vmlab-agent" ] \
      || [ ! -f "$GUEST_DIR/x86_64/vmlinuz" ] \
      || [ ! -f "$GUEST_DIR/x86_64/initramfs.img" ]; then
      err "refusing to replace unrelated guest directory $GUEST_DIR: expected the vmlab guest bundle layout."
    fi
  fi
  gname="vmlab-guest-${ver}.tar.gz"
  gurl="$BASE_URL/$tag/$gname"
  printf '\nInstalling guest assets to %s\n' "$GUEST_DIR"

  # Staged beside the target, so the swap below is a rename on one filesystem.
  gparent="$(dirname "$GUEST_DIR")"
  mkdir -p "$gparent" || { guest_fallback "cannot create $gparent"; return 0; }
  gtmp="$(mktemp -d "$gparent/.vmlab-guest.XXXXXX")" \
    || { guest_fallback "cannot create a staging directory in $gparent"; return 0; }
  [ -n "$gtmp" ] && [ -d "$gtmp" ] && [ "$gtmp" != / ] \
    || { guest_fallback "the staging directory in $gparent is missing"; return 0; }
  # The old guest directory while it is moved aside, else empty. It may be a
  # long source build (`just guest-install`), so no exit deletes it: it goes
  # back to $GUEST_DIR, or it stays in the staging directory under a name the
  # warning gives.
  gold=""
  previous_cli=""
  restore_guest() {
    [ -n "$gold" ] || return 0
    [ -d "$gold" ] || return 0
    # The worker can die just after renaming vmlab. Check the inode, not
    # its exit status, before putting an earlier bundle beside the CLI.
    if [ -e "$BIN_DIR/vmlab" ] && { [ -z "$previous_cli" ] ||
      [ "$(stat -c %d:%i -- "$BIN_DIR/vmlab")" != "$previous_cli" ]; }; then
      warn "vmlab was replaced. The previous guest directory is saved at $gold"
      return 1
    fi
    # -T: a $GUEST_DIR that something made again is not moved into.
    if ! mv -T -- "$gold" "$GUEST_DIR"; then
      warn "cannot put the previous guest directory back at $GUEST_DIR. It is saved at $gold"
      return 1
    fi
    gold=""
  }
  cleanup_guest() {
    [ -n "$gtmp" ] && [ "$gtmp" != / ] || return 1
    if restore_guest; then
      rm -rf -- "$gtmp"
    else
      rm -rf -- "$gtmp/new" "$gtmp/$gname"
    fi
    cleanup_release
  }
  trap cleanup_guest EXIT

  if ! download_file "$gurl" "$gtmp/$gname"; then
    guest_fallback "could not download $gurl."
    return 0
  fi

  verify_asset "$gname" "$gtmp/$gname"

  mkdir "$gtmp/new"
  if ! tar -xzf "$gtmp/$gname" -C "$gtmp/new" || [ ! -d "$gtmp/new/agent" ]; then
    guest_fallback "$gname did not unpack into a guest directory."
    return 0
  fi

  # Take the old bundle out of the search path before publishing vmlab.
  if [ -e "$GUEST_DIR" ] || [ -L "$GUEST_DIR" ]; then
    [ "$(stat -c %d:%i -- "$GUEST_DIR")" = "$previous_guest" ] \
      || err "guest directory changed while downloading: $GUEST_DIR"
    if [ -e "$BIN_DIR/vmlab" ]; then
      previous_cli="$(stat -c %d:%i -- "$BIN_DIR/vmlab")"
    fi
    gold="$gtmp/old"
    mv -T -- "$GUEST_DIR" "$gold" || err "cannot move the old $GUEST_DIR aside."
  fi
  guest_ready=1
}

if [ "$NO_GUEST" -eq 0 ]; then
  prepare_guest
fi

# Finish both copies before touching the installed binaries. The final
# renames stay on the destination filesystem even when TMPDIR is elsewhere.
bin_stage="$(mktemp -d -- "$BIN_DIR/.vmlab-install.XXXXXX")"
[ -n "$bin_stage" ] && [ "$bin_stage" != / ] || err "unsafe binary staging directory"
# The reader owns cleanup even if SIGKILL prevents the worker from
# reporting success. Reserve fd 3 for the result, apart from tool output.
(
  [ -n "$tmp" ] && [ "$tmp" != / ] || err "tmp is empty or /"
  cp -- "$tmp" "$bin_stage/vmlab"
  chmod 0755 "$bin_stage/vmlab"
  if [ -n "$HELPER" ]; then
    [ -n "$helper_tmp" ] && [ "$helper_tmp" != / ] || err "helper_tmp is empty or /"
    cp -- "$helper_tmp" "$bin_stage/vmlab-fastpath"
    # Only the owner may execute a helper that holds file capabilities.
    chmod 0700 "$bin_stage/vmlab-fastpath"
  fi
  if [ -n "$port_tmp" ]; then
    [ "$port_tmp" != / ] || err "port_tmp is /"
    cp -- "$port_tmp" "$bin_stage/vmlab-port"
    chmod 0755 "$bin_stage/vmlab-port"
  fi

  # An interruption between renames may leave no helper (userspace
  # networking still works), but never the previous capable helper.
  old_helper="$BIN_DIR/vmlab-fastpath"
  if [ -e "$old_helper" ] || [ -L "$old_helper" ]; then
    rm -f -- "$old_helper" || err "cannot remove the previous helper at $old_helper."
    if [ -z "$HELPER" ]; then
      warn "this release gave no $helper_asset. Removed the vmlab-fastpath of the earlier install ($old_helper). The eBPF fast path stays off."
    fi
  elif [ -z "$HELPER" ]; then
    warn "this release has no $helper_asset, so the eBPF fast path stays off; the userspace network fabric needs no privilege."
  fi

  mv -fT -- "$bin_stage/vmlab" "$BIN_DIR/vmlab"
  if [ -n "$HELPER" ]; then
    mv -fT -- "$bin_stage/vmlab-fastpath" "$HELPER"
  fi
  if [ -n "$port_tmp" ]; then
    mv -fT -- "$bin_stage/vmlab-port" "$BIN_DIR/vmlab-port"
  fi
  printf "done\n" >&3
) 3>&1 >&2 | (
  trap "" HUP INT TERM
  read -r result || result=interrupted
  [ -n "$bin_stage" ] && [ "$bin_stage" != / ] || exit 1
  rm -rf -- "$bin_stage"
  [ "$result" = done ]
)

if [ "$guest_ready" -eq 1 ]; then
  if ! mv -T -- "$gtmp/new" "$GUEST_DIR"; then
    err "cannot move the new guest assets into $GUEST_DIR. Run the installer again."
  fi
  gold=""
  rm -rf -- "$gtmp"
  trap cleanup_release EXIT

  printf 'Installed guest assets: %s\n' "$(ls "$GUEST_DIR" | tr '\n' ' ')"

  # vmlab searches $VMLAB_GUEST_ASSET_DIR, then /usr/share/vmlab/guest, then
  # the per-user directory — say so when this install is not the one it finds.
  default_dir="${XDG_DATA_HOME:-$HOME/.local/share}/vmlab/guest"
  if [ -n "${VMLAB_GUEST_ASSET_DIR:-}" ] && [ "$VMLAB_GUEST_ASSET_DIR" != "$GUEST_DIR" ]; then
    printf 'Note: VMLAB_GUEST_ASSET_DIR=%s is set and takes precedence over %s.\n' "$VMLAB_GUEST_ASSET_DIR" "$GUEST_DIR"
  elif [ "$GUEST_DIR" != "$default_dir" ] && [ "$GUEST_DIR" != /usr/share/vmlab/guest ]; then
    printf 'Note: vmlab does not look in %s by itself; set VMLAB_GUEST_ASSET_DIR=%s\n' "$GUEST_DIR" "$GUEST_DIR"
  elif [ "$GUEST_DIR" = "$default_dir" ] && [ -d /usr/share/vmlab/guest ]; then
    printf 'Note: /usr/share/vmlab/guest exists and takes precedence over %s.\n' "$GUEST_DIR"
  fi
fi

if [ "$NO_GUEST" -eq 0 ]; then
  mkdir -p -- "$weave_dir"
  [ -n "$weave_dir" ] && [ "$weave_dir" != / ] || err "unsafe config-weave directory"
  for name in "$weave_linux" "$weave_windows"; do
    if [ -f "$verify_dir/$name" ]; then
      chmod 0755 "$verify_dir/$name"
      mv -fT -- "$verify_dir/$name" "$weave_dir/$name"
    fi
  done
  [ -x "$weave_dir/$weave_linux" ] || chmod 0755 "$weave_dir/$weave_linux"
  if [ ! "$BIN_DIR/config-weave" -ef "$weave_dir/$weave_linux" ]; then
    ln -sfT -- "$(realpath -- "$weave_dir/$weave_linux")" "$BIN_DIR/config-weave"
  fi
  printf 'Installed config-weave %s in %s\n' "$WEAVE_VERSION" "$weave_dir"
fi

printf 'Installed: %s\n' "$("$BIN_DIR/vmlab" --version 2>/dev/null || echo "$BIN_DIR/vmlab")"

# ── PATH hint ───────────────────────────────────────────────────────────────
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) printf '\n%s is not on your PATH. Add it, e.g.:\n  export PATH="%s:$PATH"\n' "$BIN_DIR" "$BIN_DIR" ;;
esac

# ── eBPF fast path ──────────────────────────────────────────────────────────
# The kernel fast-path tiers need CAP_BPF and CAP_NET_ADMIN (vmlab fastpath),
# granted to the helper only. Every daemon proves a tier works before using
# it and falls back to the userspace fabric otherwise, so this is an
# optimisation, never a requirement. Nothing here can fail the install: the
# binaries are already in place.
CAPS="cap_bpf,cap_net_admin+ep"

fastpath_hint() {
  printf '\nThe eBPF network fast path needs CAP_BPF and CAP_NET_ADMIN on its helper. To grant them:\n'
  printf '  sudo setcap %s %s\n' "$CAPS" "$HELPER"
  printf 'Without them vmlab uses its userspace network fabric, which needs no privilege.\n'
}

fastpath_warning() {
  printf '%s\n' 'NOTE: only the vmlab-fastpath helper gets CAP_BPF and CAP_NET_ADMIN, not vmlab. Any program running as you can start it and ask it to create tap devices and load and update vmlab'"'"'s own XDP and sockmap programs on them; it refuses every other request. It is installed for you alone (mode 0700) and serves no other user.'
}

# Ask on the terminal: under `curl | sh` the script itself is stdin.
fastpath_ask() {
  fastpath_warning >/dev/tty
  printf '\nGrant the vmlab-fastpath helper CAP_BPF and CAP_NET_ADMIN for the eBPF network fast path?\n' >/dev/tty
  printf 'This runs, under sudo: setcap %s on a copy of %s that root checked against the release checksum.\n' "$CAPS" "$HELPER" >/dev/tty
  printf '[y/N] ' >/dev/tty
  read -r answer </dev/tty || answer=""
  case "$answer" in
    [Yy]|[Yy][Ee][Ss]) return 0 ;;
    *) return 1 ;;
  esac
}

# What root runs for the grant: $1 the capabilities, $2 the bin directory, $3
# the SHA-256 the signed SHA256SUMS names for the helper, $4 the uid:gid of
# the account that runs the installer, stdin the helper.
# The bin directory is the user's, so any program running as the user can
# rename another file onto the helper's path while the installer waits at its
# prompt or sudo at its password. Root therefore never grants a path there. It
# copies stdin into a directory only root can enter, checks the digest of that
# copy, grants the copy, and renames it onto the helper's path: the rename
# keeps the capabilities, and the staging directory is in the bin directory so
# that it is one filesystem. The helper goes to the account that consented,
# which is not always the owner of the bin directory (a group-writable
# /usr/local/bin, a shared tools directory): the helper serves the owner of
# its file. Exit 3: the bytes are not the helper. Exit 4: the staging
# directory is not the one made here. Exit 5: $4 is not two numbers.
FASTPATH_GRANT='
set -eu
umask 077
caps=$1 want=$3 owner=$4
case "$owner" in
  *[!0-9:]*|*:*:*|:*|*:|"") exit 5 ;;
  *:*) ;;
  *) exit 5 ;;
esac
cd -- "$2"
bin=$(pwd -P)
stage=$(mktemp -d "$bin/.vmlab-fastpath.XXXXXX")
cd -- "$stage"
# The name was looked up in the user'"'"'s directory a second time: prove that
# this is a fresh directory of ours, directly in the bin directory. A user
# cannot move a directory they may not write to another parent, so ".." is
# the bin directory from here on.
here=$(pwd -P)
case "$here" in
  "$bin"/.vmlab-fastpath.??????) ;;
  *) exit 4 ;;
esac
[ -O . ] && [ "$(stat -c %a .)" = 700 ] && [ -z "$(ls -A .)" ] || exit 4
name=${here##*/}
[ -n "$name" ] || exit 4
# Both processes inherit the checked directory. The reader never needs to
# reopen a staging path in the user-controlled bin directory.
(
  trap '"'"'printf "%s\n" "$?" >&3'"'"' EXIT
  cat > ./vmlab-fastpath
  got=$(sha256sum ./vmlab-fastpath | cut -d" " -f1)
  [ "$got" = "$want" ] || exit 3
  # chown drops file capabilities, so it comes before setcap.
  [ -n "$owner" ] || exit 5
  chown "$owner" ./vmlab-fastpath
  # Owner only: file capabilities go to whoever executes the file (F2).
  chmod 700 ./vmlab-fastpath
  setcap "$caps" ./vmlab-fastpath
  mv -fT ./vmlab-fastpath ../vmlab-fastpath
) 3>&1 >&2 | (
  trap "" HUP INT TERM
  read -r status || status=1
  rm -f ./vmlab-fastpath
  cd ..
  rmdir "./$name"
  exit "$status"
)
'

fastpath_caps() {
  # root's daemons hold every capability already.
  [ "$(id -u)" -eq 0 ] && return 0
  [ "$FASTPATH" = no ] && return 0
  [ -n "$HELPER" ] || return 0
  [ "$FASTPATH" != yes ] || fastpath_warning >&2
  if grep -qi microsoft /proc/sys/kernel/osrelease 2>/dev/null; then
    [ "$FASTPATH" = yes ] && printf '\nWSL 2 cannot run the eBPF fast path, so no capabilities were granted.\n'
    return 0
  fi
  if ! have setcap; then
    printf '\nsetcap is not installed (libcap2-bin on Debian/Ubuntu, libcap elsewhere).\n'
    fastpath_hint
    return 0
  fi
  # The kernel ignores file capabilities on a nosuid mount.
  if have findmnt; then
    case ",$(findmnt -no OPTIONS -T "$BIN_DIR" 2>/dev/null)," in
      *,nosuid,*)
        printf '\n%s is on a nosuid mount, where file capabilities do nothing; the eBPF\n' "$BIN_DIR"
        printf 'fast path needs vmlab and its helper installed elsewhere (--bin-dir).\n'
        return 0 ;;
    esac
  fi
  if [ "$FASTPATH" = ask ]; then
    # In a subshell: a failed redirect on `:`, a special builtin, would end
    # this shell.
    if ! ( : </dev/tty ) 2>/dev/null; then
      printf '\nNo terminal: no capabilities granted. Use --fastpath to grant them to the vmlab-fastpath helper.\n'
      return 0
    fi
    fastpath_ask || { printf 'Not granted. '; fastpath_hint; return 0; }
  fi
  if ! have sudo; then
    printf '\nsudo is not installed.\n'
    fastpath_hint
    return 0
  fi
  # sudo asks for its password on the terminal, not on stdin.
  # The helper is opened here, as the user, and root reads only that stream.
  grant=0
  # The account is read here, before sudo: under sudo `id` answers root.
  owner="$(id -u):$(id -g)" || owner=""
  sudo sh -c "$FASTPATH_GRANT" sh "$CAPS" "$BIN_DIR" "$HELPER_SHA" "$owner" < "$HELPER" || grant=$?
  case "$grant" in
    0)
      printf 'Granted: %s\n' "$(getcap "$HELPER" 2>/dev/null || echo "$CAPS")"
      printf 'Daemons already running keep their old privileges: run `vmlab daemon stop`,\n'
      printf 'then `vmlab fastpath` shows the tier the next daemon selects.\n' ;;
    3)
      warn "no capabilities granted: the file at $HELPER is not the helper of this release (its SHA-256 differs from the signed checksum). Something replaced it after it was installed. Find out what before you install again." ;;
    4)
      warn "no capabilities granted: something changed $BIN_DIR while the grant ran. Find out what before you install again." ;;
    5)
      warn "no capabilities granted: could not read the uid and gid of the account that runs the installer (got '$owner')." ;;
    *)
      warn "setcap failed; the helper is installed without the fast path's capabilities."
      fastpath_hint ;;
  esac
}

fastpath_caps

# ── Runtime tools ───────────────────────────────────────────────────────────
# vmlab bundles none of these: it looks each one up on PATH the first time it
# needs it, so a host missing one fails at the first `up`, container start or
# template build instead of here. Report what is absent now, while the person
# who can install it is still watching. Missing tools are a warning, never an
# error — most of them matter only to the features that use them.
[ "$SKIP_CHECKS" -eq 1 ] && exit 0

if ! have vmlab-hv; then
  printf '\nx86 guests and lab containers require /dev/kvm and vmlab-hv on PATH.\n'
  printf 'Download the matching vmlab-hv bundle with this installer, then unpack it and add its bin directory to PATH:\n'
  printf '  curl -fsSL https://vmlab.io/install.sh | sh -s -- --version %s --fetch vmlab-hv-%s-%s.tar.gz\n' "$ver" "$ver" "$suffix"
fi

# Package name per manager, for the one-line install hint below.
pkg_for() {
  case "$1" in
    qemu-img)           apt=qemu-utils;      dnf=qemu-img;          pac=qemu-img ;;
    xorriso)            apt=xorriso;         dnf=xorriso;           pac=libisoburn ;;
    mcopy)              apt=mtools;          dnf=mtools;            pac=mtools ;;
    mkfs.vfat)          apt=dosfstools;      dnf=dosfstools;        pac=dosfstools ;;
    swtpm)              apt=swtpm;           dnf=swtpm;             pac=swtpm ;;
    smbd)               apt=samba;           dnf=samba;             pac=samba ;;
    tesseract)          apt=tesseract-ocr;   dnf=tesseract;         pac=tesseract ;;
    sqfstar)            apt=squashfs-tools;  dnf=squashfs-tools;    pac=squashfs-tools ;;
    virtiofsd)          apt=virtiofsd;       dnf=virtiofsd;         pac=virtiofsd ;;
    remote-viewer)      apt=virt-viewer;     dnf=virt-viewer;       pac=virt-viewer ;;
    *)                  apt="$1";            dnf="$1";              pac="$1" ;;
  esac
}

missing=''   # newline-separated "<cmd>\t<what it is for>"
want() {     # want <cmd> <purpose> [alternative-cmd...]
  cmd=$1; purpose=$2; shift 2
  have "$cmd" && return 0
  for alt in "$@"; do have "$alt" && return 0; done
  missing="${missing}${cmd}	${purpose}
"
}

# Per feature. Each is only needed by the labs that use it.
want qemu-img           "optional disk tool fallback (VMLAB_IMAGE_TOOL=qemu-img)"
want xorriso            "build ISO media and the bootstrap ISO every template build attaches" genisoimage mkisofs
want mcopy              "build floppy media (mtools)" mformat
want mkfs.vfat          "format floppy images"
want swtpm              "guests with tpm = true — Windows 11 and Server 2025 require one"
want smbd               "shared folders on guests without virtiofs"
want tesseract          "vmlab vm ocr and wait_for_text in scripts"
want sqfstar            "lab containers: flattening a pulled OCI image"
want remote-viewer      "vmlab console and gui = true" gvncviewer vncviewer

# virtiofsd ships as an internal helper off PATH on most distros, so look
# where vmlab looks: $VMLAB_VIRTIOFSD, PATH, then the distro locations.
virtiofsd_bin=''
for c in "${VMLAB_VIRTIOFSD:-}" "$(command -v virtiofsd 2>/dev/null || true)" \
         /usr/lib/virtiofsd /usr/libexec/virtiofsd /usr/lib/qemu/virtiofsd; do
  if [ -n "$c" ] && [ -f "$c" ] && [ -x "$c" ]; then virtiofsd_bin=$c; break; fi
done
virtiofsd_old=''
if [ -z "$virtiofsd_bin" ]; then
  missing="${missing}virtiofsd	shared folders over virtiofs (smbd is the fallback)
"
else
  # Older releases still serve shares, without the flags two features need.
  virtiofsd_help=$("$virtiofsd_bin" --help 2>&1 || true)
  case "$virtiofsd_help" in
    *--shared-dir*) ;;
    *) virtiofsd_old="cannot serve shares at all (it has no --shared-dir)" ;;
  esac
  if [ -z "$virtiofsd_old" ]; then
    case "$virtiofsd_help" in
      *--migration-mode*) ;;
      *) virtiofsd_old="no --migration-mode: VMs with virtiofs shares cannot be snapshotted online (needs 1.11.0)" ;;
    esac
    case "$virtiofsd_help" in
      *--readonly*) ;;
      *) virtiofsd_old="${virtiofsd_old:+$virtiofsd_old
  }no --readonly: read-only shares cannot use virtiofs (needs 1.13.0)" ;;
    esac
  fi
fi

if [ -n "$missing" ]; then
  printf '\nMissing runtime tools — vmlab will fail at the first thing that needs one:\n\n'
  printf '%s' "$missing" | while IFS='	' read -r cmd purpose; do
    printf '  %-18s %s\n' "$cmd" "$purpose"
  done

  # One command that installs the lot, for the manager this host has.
  pkgs=''
  for cmd in $(printf '%s' "$missing" | cut -f1); do
    pkg_for "$cmd"
    if   have apt-get; then pkgs="$pkgs $apt"
    elif have dnf;     then pkgs="$pkgs $dnf"
    elif have pacman;  then pkgs="$pkgs $pac"
    fi
  done
  if have apt-get;   then printf '\n  sudo apt-get install -y%s\n' "$pkgs"
  elif have dnf;     then printf '\n  sudo dnf install -y%s\n' "$pkgs"
  elif have pacman;  then printf '\n  sudo pacman -S --needed%s\n' "$pkgs"
  else printf '\nInstall them with your package manager. See https://vmlab.io for the full list.\n'
  fi
fi

if [ -n "$virtiofsd_old" ]; then
  virtiofsd_version=$("$virtiofsd_bin" --version 2>/dev/null | head -n 1)
  printf '\n%s (%s) is too old for every vmlab feature:\n  %s\n' \
    "${virtiofsd_version:-virtiofsd}" "$virtiofsd_bin" "$virtiofsd_old"
  printf 'Install virtiofsd 1.13.0 or later (https://gitlab.com/virtio-fs/virtiofsd/-/releases)\n'
  printf 'and point VMLAB_VIRTIOFSD at it if it is not the one above.\n'
fi

if [ ! -e /dev/kvm ]; then
  printf '\n/dev/kvm is missing. KVM is required for x86 guests and lab containers.\n'
  printf 'Enable virtualisation in the BIOS, or load kvm_intel / kvm_amd.\n'
elif [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then
  printf '\n/dev/kvm exists but this user cannot use it. Add yourself to the kvm group:\n'
  printf '  sudo usermod -aG kvm "$USER"    # then log out and back in\n'
fi
