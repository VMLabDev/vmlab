#!/bin/sh
# install.sh — install vmlab, and remove it.
#
#   curl -fsSL https://vmlab.io/install.sh | sh                       # latest stable
#   curl -fsSL https://vmlab.io/install.sh | sh -s -- --pre           # latest pre-release
#   curl -fsSL https://vmlab.io/install.sh | sh -s -- --version 0.2.0-alpha
#
# vmlab is pre-release only for now, so use --pre (or --version) — a plain run
# targets stable, which does not exist yet.
#
# A release that lists vmlab-system-<version>.tar.gz in its signed SHA256SUMS
# is installed for the whole machine, by root, for the members of the group
# vmlab (docs/plans/machine-install/DESIGN.md). Each older release is installed
# into the home of the account, as it always was.
#
# Machine installs and updates verify the same release signature and checksums
# for vmlab, vmlab-hv (including the viewer) and guest files. /usr/local/bin
# links through /usr/local/lib/vmlab/current. Members share /var/lib/vmlab/templates
# and run a systemd user service each, or start on demand without systemd.
# Each install and update sets CAP_BPF and CAP_NET_ADMIN on vmlab-fastpath
# without asking unless --no-fastpath is given. An unsupported host gets a
# warning and userspace networking. --uninstall removes both vmlab and vmlab-hv.
#
# Options / environment:
#   --version <X>     install version X (e.g. 0.2.0-alpha); or set VMLAB_VERSION
#   --pre             install the newest pre-release
#   --no-fastpath     leave the eBPF network fast path's helper (vmlab-fastpath)
#                     without CAP_BPF and CAP_NET_ADMIN; or VMLAB_FASTPATH_CAPS=no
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
#                     check and against the signed SHA256SUMS.
#   --help            show this help
#
#   Only for an install for the whole machine:
#   --user <name>     add this account to the group, not the one that calls
#                     sudo. Without a version, on a machine that has vmlab, it
#                     adds the account and installs nothing
#   --old-bin-dir <dir>, --old-guest-dir <dir>
#                     where the older vmlab of the account is, when --bin-dir or
#                     --guest-dir put it there and the upgrade does not find it
#   --uninstall       remove vmlab from the machine. Templates and the group
#                     go only after a yes to each
#
#   Only for an older release, in the home of the account:
#   --bin-dir <dir>   install into <dir> (default: $VMLAB_INSTALL_DIR or ~/.local/bin)
#   --guest-dir <dir> install the guest assets into <dir> (default: $VMLAB_GUEST_DIR,
#                     else ~/.local/share/vmlab/guest — where vmlab looks for them)
#   --no-guest        install the binary only, not the guest assets
#   --fastpath        grant the helper its capabilities without asking; or set
#                     VMLAB_FASTPATH_CAPS=yes
#
#   VMLAB_RELEASE_BASE_URL  where releases are downloaded from, as
#                     <base>/v<version>/<asset> (default:
#                     https://github.com/VMLabDev/vmlab/releases/download);
#                     point it at a local server to test the installer
#
# The older vmlab of an account goes on working until the account says yes to the
# questions of `vmlab account upgrade`, which the installer starts at its end,
# as the account. Each other account runs it itself.
#
# An install for the whole machine takes no variable of an account. Give them
# to root instead: sudo VMLAB_RELEASE_BASE_URL=... sh install.sh ...
#
# The rest of this comment is about an older release.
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
# emulates aarch64 and riscv64 guests. The installer reports missing runtime tools.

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
# A service or cloud-init has no HOME.
[ -n "${HOME:-}" ] || HOME="$(getent passwd "$(id -u)" | cut -d: -f6)"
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
# For the whole machine.
MACHINE=/usr/local/lib/vmlab
ACCOUNT=""
UNINSTALL=0
OLD_BIN_DIR=""
OLD_GUEST_DIR=""
# What was given that only an install in a home takes.
HOME_ONLY="${VMLAB_INSTALL_DIR:+VMLAB_INSTALL_DIR }${VMLAB_GUEST_DIR:+VMLAB_GUEST_DIR }"

# ── What an install in a home and the work of root share ────────────────────
# Text, because root runs its own copy of it (root_text below).
shared_text() {
  cat <<'SHARED'
err() { printf 'error: %s\n' "$1" >&2; exit 1; }
warn() { printf '\nwarning: %s\n' "$1" >&2; }
have() { command -v "$1" >/dev/null 2>&1; }

# download_file returns 44 for HTTP 404, and 1 for other failures.
if have curl; then
  download_file() (
    if status="$(curl -fsSL -o "$2" "$1" -w '%{http_code}')"; then
      exit 0
    elif [ "$?" -eq 22 ] && [ "$status" = 404 ]; then
      exit 44
    fi
    exit 1
  )
elif have wget; then
  download_file() (
    if response="$(LC_ALL=C wget --no-verbose --server-response -O "$2" "$1" 2>&1)"; then
      exit 0
    elif [ "$?" -eq 8 ]; then
      status="$(printf '%s\n' "$response" | awk '$1 ~ /^HTTP\// {status=$2} END {print status}')"
      if [ "$status" = 404 ]; then exit 44; fi
    fi
    exit 1
  )
else
  err "need curl or wget on PATH"
fi

# Pin both upstream artifacts for SECRET_VAR_FILE_SINCE in src/labd/playbook_vars.rs.
WEAVE_VERSION=0.12.2-alpha
WEAVE_LINUX_SHA=1c20d5aec91e64c73b6488ad87727e7f5ed3d83d97ed7c3e26ca4f3c670250ff
WEAVE_WINDOWS_SHA=0bfa269b78b22b991ee68f6d61c7170d9da7aedd44a33c160799f49c72a846a1
weave_manual="To build config-weave manually on Linux or WSL 2:
  git clone --branch v$WEAVE_VERSION https://github.com/Configweave/config-weave.git && cd config-weave && just install"

# The capabilities of vmlab-fastpath.
CAPS="cap_bpf,cap_net_admin+ep"
is_wsl() { grep -qi microsoft /proc/sys/kernel/osrelease 2>/dev/null; }

# ── cosign ──────────────────────────────────────────────────────────────────
run_cosign() { cosign "$@"; }

# need_cosign: the cosign that checks a release, or the end of the install with
# what to do. The version and the checksum are those of scripts/install-cosign.sh
# and build/Dockerfile. COSIGN is its path, for the text.
need_cosign() {
  required_cosign=v2.6.1
  cosign_sha256=064954c5d8c7e3b28188eee5b1727b31c411550bc5fefd41aa672d3c761d103a
  found=""
  if [ -z "$COSIGN" ]; then
    problem="need cosign $required_cosign to verify the release signature, and there is none on PATH."
  elif ! version_output="$(run_cosign version 2>&1)"; then
    problem="need cosign $required_cosign to verify the release signature, and $COSIGN does not say its version."
  else
    found="$(printf '%s\n' "$version_output" | awk '$1 == "GitVersion:" && NF == 2 {print $2}')"
    [ "$found" != "$required_cosign" ] || return 0
    problem="need cosign $required_cosign to verify the release signature, and $COSIGN is ${found:-of an unknown version}."
  fi
  [ -z "$COSIGN" ] || [ "$COSIGN" = /usr/local/bin/cosign ] || problem="$problem
The right one must come before it in PATH."
  err "$problem
Nothing was changed. To get it for x86_64:
  curl -fsSLo cosign https://github.com/sigstore/cosign/releases/download/$required_cosign/cosign-linux-amd64
  echo '$cosign_sha256  cosign' | sha256sum --check &&
    sudo install -m 0755 cosign /usr/local/bin/cosign
The last line runs only when the file has the checksum that the cosign project
published for it in cosign_checksums.txt of that release. Then run this again."
}

warn_insecure() {
  warn "INSECURE: skipping release signature verification. An attacker can replace both the assets and SHA256SUMS to execute malicious code. Checksums alone do not authenticate the release."
}

# The public half of the release key as a file, or nothing when the switch is off.
release_key() {
  if [ -n "$RELEASE_KEY_FILE" ]; then
    [ -s "$RELEASE_KEY_FILE" ] || err "no release key at $RELEASE_KEY_FILE"
    warn "verifying with the release key $RELEASE_KEY_FILE, not the one of this installer."
    # A copy, because cosign can run as an account that may not look into the
    # folder of root.
    cat -- "$RELEASE_KEY_FILE" > "$verify_dir/release-key.pub" || err "cannot read $RELEASE_KEY_FILE"
    printf '%s\n' "$verify_dir/release-key.pub"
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
  run_cosign verify-blob --key "$key" --bundle "$verify_dir/SHA256SUMS.key.bundle" \
    --insecure-ignore-tlog=true "$verify_dir/SHA256SUMS" \
    || err "release signature verification failed"
}

verify_asset() {
  # Match one exact basename, never interpret paths supplied by a manifest.
  want="$(awk -v name="$1" '$2 == name && NF == 2 {print $1}' "$verify_dir/SHA256SUMS")"
  [ "${#want}" -eq 64 ] || err "missing or duplicate checksum for $1"
  case "$want" in *[!0-9a-f]*) err "invalid checksum for $1" ;; esac
  got="$(sha256sum "$2" | cut -d' ' -f1)" || err "cannot compute SHA256 for $1"
  [ "$want" = "$got" ] || err "checksum mismatch for $1"
}

# lists <asset>: whether SHA256SUMS has it.
lists() {
  awk -v name="$1" '$2 == name {found=1} END {exit !found}' "$verify_dir/SHA256SUMS"
}
SHARED
}
eval "$(shared_text)"

usage() {
  printf '%s\n' \
    'Usage: install.sh [--version X | --pre] [options]' \
    '  --no-fastpath       leave the network fast path without its capabilities' \
    '  --skip-checks       skip runtime tool checks' \
    '  --insecure-skip-signature  unsafe: skip cosign, still check SHA256SUMS' \
    '  --release-key FILE  cosign public key for a key-signed release (testing)' \
    '  --fetch ASSET       download verified ASSET here, refusing existing names' \
    '  --help              show this help' \
    'For the whole machine:' \
    '  --user NAME         add this account to the group vmlab' \
    '  --old-bin-dir DIR   where the older vmlab of the account is' \
    '  --old-guest-dir DIR where its guest files are' \
    '  --uninstall         remove vmlab from the machine' \
    'Only for a release that installs into a home:' \
    '  --bin-dir DIR       binary destination (default ~/.local/bin)' \
    '  --guest-dir DIR     guest assets destination' \
    '  --no-guest          binary only' \
    '  --fastpath          request eBPF capabilities (privileged)'
  exit "${1:-0}"
}

# Root has another folder of now.
full_path() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s\n' "${PWD%/}/$1" ;; esac; }

# ── Parse args ──────────────────────────────────────────────────────────────
while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || err "--version needs an argument"; VERSION="$2"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; shift ;;
    --pre) PRE=1; shift ;;
    --bin-dir) [ $# -ge 2 ] || err "--bin-dir needs an argument"; BIN_DIR="$2"; HOME_ONLY="$HOME_ONLY--bin-dir "; shift 2 ;;
    --bin-dir=*) BIN_DIR="${1#--bin-dir=}"; HOME_ONLY="$HOME_ONLY--bin-dir "; shift ;;
    --guest-dir) [ $# -ge 2 ] || err "--guest-dir needs an argument"; GUEST_DIR="$2"; HOME_ONLY="$HOME_ONLY--guest-dir "; shift 2 ;;
    --guest-dir=*) GUEST_DIR="${1#--guest-dir=}"; HOME_ONLY="$HOME_ONLY--guest-dir "; shift ;;
    --no-guest) NO_GUEST=1; HOME_ONLY="$HOME_ONLY--no-guest "; shift ;;
    --fastpath) FASTPATH=yes; shift ;;
    --no-fastpath) FASTPATH=no; shift ;;
    --user) [ $# -ge 2 ] && [ -n "$2" ] || err "--user needs the name of an account"; ACCOUNT="$2"; shift 2 ;;
    --user=*) ACCOUNT="${1#--user=}"; [ -n "$ACCOUNT" ] || err "--user needs the name of an account"; shift ;;
    --old-bin-dir) [ $# -ge 2 ] && [ -n "$2" ] || err "--old-bin-dir needs an argument"; OLD_BIN_DIR="$(full_path "$2")"; shift 2 ;;
    --old-bin-dir=*) [ -n "${1#*=}" ] || err "--old-bin-dir needs an argument"; OLD_BIN_DIR="$(full_path "${1#*=}")"; shift ;;
    --old-guest-dir) [ $# -ge 2 ] && [ -n "$2" ] || err "--old-guest-dir needs an argument"; OLD_GUEST_DIR="$(full_path "$2")"; shift 2 ;;
    --old-guest-dir=*) [ -n "${1#*=}" ] || err "--old-guest-dir needs an argument"; OLD_GUEST_DIR="$(full_path "${1#*=}")"; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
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

case "$INSECURE_SKIP_SIGNATURE" in
  0|1) ;;
  *) err "VMLAB_INSECURE_SKIP_SIGNATURE must be 0 or 1" ;;
esac

# ── HTTP helper (curl or wget) ──────────────────────────────────────────────
if have curl; then
  http_get()      { curl -fsSL "$1"; }
  latest_url() { curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest"; }
else
  http_get()      { wget -qO- "$1"; }
  latest_url() {
    wget --server-response -O /dev/null "https://github.com/$REPO/releases/latest" 2>&1 |
      sed -n 's/^[[:space:]]*[Ll]ocation: \([^[:space:]]*\).*/\1/p' | tail -n1
  }
fi

# Pull the first "tag_name": "..." out of a GitHub API JSON response.
first_tag() { sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1; }

# ── Runtime tools ───────────────────────────────────────────────────────────
# vmlab bundles none of these: it looks each one up on PATH the first time it
# needs it, so a host missing one fails at the first `up`, container start or
# template build instead of here. Report what is absent now, while the person
# who can install it is still watching. Missing tools are a warning, never an
# error — most of them matter only to the features that use them.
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
    seavgabios)         apt=seabios;         dnf=seavgabios-bin;    pac=seabios ;;
    remote-viewer)      apt=virt-viewer;     dnf=virt-viewer;       pac=virt-viewer ;;
    *)                  apt="$1";            dnf="$1";              pac="$1" ;;
  esac
}

want() {     # want <cmd> <purpose> [alternative-cmd...]
  cmd=$1; purpose=$2; shift 2
  have "$cmd" && return 0
  for alt in "$@"; do have "$alt" && return 0; done
  missing="${missing}${cmd}	${purpose}
"
}

# report_tools home|machine: an install for the machine has vmlab-hv and the groups.
report_tools() {
  [ "$SKIP_CHECKS" -eq 0 ] || return 0

  if [ "$1" = home ] && ! have vmlab-hv; then
    printf '\nx86 guests and lab containers require /dev/kvm and vmlab-hv on PATH.\n'
    printf 'Download the matching vmlab-hv bundle with this installer, then unpack it and add its bin directory to PATH:\n'
    printf '  curl -fsSL https://vmlab.io/install.sh | sh -s -- --version %s --fetch vmlab-hv-%s-%s.tar.gz\n' "$ver" "$ver" "$suffix"
  fi

  missing=''   # newline-separated "<cmd>\t<what it is for>"
  # The folders of rom_dirs in src/labd/hypervisor/vmlab_hv/mod.rs.
  if [ "$1" = machine ] && ! ls /usr/share/qemu/vgabios-virtio.bin /usr/share/seabios/vgabios-virtio.bin \
      /usr/share/seavgabios/vgabios-virtio.bin 2>/dev/null | grep -q .; then
    missing="seavgabios	the screen of x86 VMs, which most of them need to start
"
  fi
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
  elif [ "$1" = home ] && { [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; }; then
    printf '\n/dev/kvm exists but this user cannot use it. Add yourself to the kvm group:\n'
    printf '  sudo usermod -aG kvm "$USER"    # then log out and back in\n'
  fi
}

# ── The work of root ────────────────────────────────────────────────────────
# An install for the whole machine, its update and its removal
# (docs/plans/machine-install/DESIGN.md, section 9). Root runs this text and
# nothing else of this process: the values come from as_root by name, and no
# file, no program and no variable comes from the account. Root downloads into
# a folder that only root can write, and checks and installs from there.
root_text() {
  cat <<'ROOT_TEXT'
set -eu
umask 022
cd /

LIB=/usr/local/lib/vmlab
BIN=/usr/local/bin
SHARE=/usr/local/share
STATE=/var/lib/vmlab
STORE=/var/lib/vmlab/templates
UNIT=vmlab-daemon.service
UNITS=/usr/local/lib/systemd/user
GROUP=vmlab
INSTALLER="curl -fsSL https://vmlab.io/install.sh | sh -s --"

say() { printf '%s\n' "$1"; }
systemd_runs() { [ -d /run/systemd/system ]; }

# ── Questions ───────────────────────────────────────────────────────────────
# The script itself is stdin under `curl | sh`, so a question goes to the
# terminal. The opening is tried in a subshell, which a failure may end.
terminal() { ( : </dev/tty >/dev/tty ) 2>/dev/null; }

# ask <question>: yes only when somebody types it. Without a terminal, no.
ask() {
  terminal || return 1
  printf '\n%s [y/N] ' "$1" >/dev/tty
  answer=""
  read -r answer </dev/tty || return 1
  case "$answer" in [Yy]|[Yy][Ee][Ss]) return 0 ;; *) return 1 ;; esac
}

# ── Accounts ────────────────────────────────────────────────────────────────
# find_account <name>: sets account, account_uid, account_gid and account_home.
find_account() {
  case "$1" in ''|-*|*[:/]*|*[[:cntrl:]]*) err "this is no name of an account: $1" ;; esac
  entry="$(getent passwd "$1")" || err "there is no account $1"
  # getent takes a number for a uid.
  [ "${entry%%:*}" = "$1" ] || err "there is no account $1"
  account="$1"
  account_uid="$(printf '%s\n' "$entry" | cut -d: -f3)"
  account_gid="$(printf '%s\n' "$entry" | cut -d: -f4)"
  account_home="$(printf '%s\n' "$entry" | cut -d: -f6)"
}

# of_account <command...>: as the account that find_account found, with its
# groups of now and without a variable of this process.
of_account() {
  runtime=""
  [ ! -d "/run/user/$account_uid" ] || runtime="/run/user/$account_uid"
  setpriv --reuid "$account_uid" --regid "$account_gid" --init-groups \
    env -i HOME="$account_home" USER="$account" LOGNAME="$account" PATH=/usr/local/bin:/usr/bin:/bin \
    LC_ALL=C ${runtime:+"XDG_RUNTIME_DIR=$runtime"} "$@" 9>&-
}

# as_account <command...>: the same, without a terminal.
as_account() { of_account setsid -w "$@" </dev/null; }

in_group() { id -nG -- "$account" | tr ' ' '\n' | grep -qxF -- "$1"; }

# root_only <path>: the real path, when only root can change it and each folder
# on the way to it. Root uses this path and not the one that it asked about: a
# link on the way can be of somebody else, who turns it after the check.
root_only() {
  real="$(realpath -e -- "$1" 2>/dev/null)" || return 1
  at="$real"
  while :; do
    facts="$(stat -c '%u %g 0%a' -- "$at")" || return 1
    others=022
    case "$facts" in '0 0 '*) others=002 ;; '0 '*) ;; *) return 1 ;; esac
    [ $(( ${facts##* } & others )) -eq 0 ] || return 1
    [ "$at" != / ] || break
    at="$(dirname -- "$at")"
  done
  printf '%s\n' "$real"
}

# cosign runs as root only when nobody else can change it (root_cosign, set one
# time). Otherwise it runs as the account, which can only read what it checks.
run_cosign() {
  if [ -n "$root_cosign" ]; then
    "$root_cosign" "$@" </dev/null
  else
    as_account "$COSIGN" "$@"
  fi
}

# find_cosign: the one that the caller found, else the one of root, else one
# in a usual place of the account, which looks there itself.
find_cosign() {
  [ -z "$COSIGN" ] || return 0
  COSIGN="$(command -v cosign || true)"
  [ -z "$COSIGN" ] && [ -n "$account" ] || return 0
  COSIGN="$(as_account sh -c 'for dir in "$HOME/.local/bin" "$HOME/bin" "$HOME/go/bin"; do
    if [ -x "$dir/cosign" ]; then printf "%s\n" "$dir/cosign"; exit 0; fi
  done')"
}

# ── What runs ───────────────────────────────────────────────────────────────
# running: each process that runs from the folder of a version, as
# "<pid> <uid> <folder>". The agent of a VM of vmlab is a file in the same
# folder as the versions, and is no part of any.
running() {
  { find /proc -maxdepth 2 -name exe -lname "$LIB/*/*" -printf '%h %l\n' 2>/dev/null || true; } |
    while read -r process program; do
      owner="$(sed -n 's/^Uid:[[:space:]]*\([0-9]*\).*/\1/p' "$process/status" 2>/dev/null)" || continue
      [ -n "$owner" ] || continue
      program="${program#"$LIB"/}"
      printf '%s %s %s\n' "${process#/proc/}" "$owner" "${program%%/*}"
    done
}

# names: the accounts of the uids on stdin, each one time, in one line.
names() {
  sort -un | while read -r number; do
    name="$(getent passwd "$number" | cut -d: -f1)"
    printf '%s\n' "${name:-an account that no longer exists (uid $number)}"
  done | paste -sd, - | sed 's/,/, /g'
}

# ── Before anything changes ─────────────────────────────────────────────────
need_tools() {
  lacks=""
  for tool in "$@"; do have "$tool" || lacks="$lacks $tool"; done
  [ -z "$lacks" ] || err "these programs are missing:$lacks. Nothing was changed. Install them with the package manager and run this again. They are in the packages coreutils, findutils, util-linux, tar, gzip and passwd (shadow-utils on Fedora, shadow on Arch)."
}

# One at a time. The lock is gone with this process.
take_lock() {
  exec 9>/run/vmlab-install.lock
  flock -n 9 || err "another installer of vmlab runs. Wait for it, then run this again."
}

# owned_by_root <folder>: others may not swap what is in it.
owned_by_root() {
  [ -e "$1" ] || return 0
  [ -d "$1" ] && [ "$(stat -Lc %u -- "$1")" = 0 ] && [ $(( 0$(stat -Lc %a -- "$1") & 02 )) -eq 0 ] \
    || err "$1 must be a folder that belongs to root and that others cannot write. Nothing was changed."
}

# ours <path>: a link into the folder of the versions.
ours() {
  [ -L "$1" ] || return 1
  case "$(readlink -- "$1")" in "$LIB"/*) return 0 ;; *) return 1 ;; esac
}

# read_group: sets gid, empty without the group, and private_to, the accounts
# that have it as their own group.
read_group() {
  gid=""
  private_to=""
  if entry="$(getent group "$GROUP")"; then
    gid="$(printf '%s\n' "$entry" | cut -d: -f3)"
    private_to="$(getent passwd | awk -F: -v gid="$gid" '$4 == gid {print $1}' | paste -sd, -)"
  fi
}

check_group() {
  read_group
  if [ -n "$gid" ] && [ "$(sed -n "s/^$GROUP:[^:]*:\([0-9]*\):.*/\1/p" /etc/group)" != "$gid" ]; then
    err "the group $GROUP comes from the network (such as LDAP or SSSD) and not from /etc/group, so this installer cannot change it. Nothing was changed. Ask who runs that directory to rename the group, or to take it from this machine."
  fi
  # A group that is there already is not changed when nobody joins it.
  if [ -z "$gid" ] || { [ -n "$account" ] && ! in_group "$GROUP"; }; then
    [ -w /etc/group ] || err "/etc/group cannot be changed, so nobody can join the group $GROUP. Nothing was changed."
  fi
}

check_machine() {
  for path in /usr/local "$BIN" /usr/local/lib "$LIB" /var/lib "$STATE"; do owned_by_root "$path"; done
  check_group
  if { [ -e "$BIN/vmlab" ] || [ -L "$BIN/vmlab" ]; } && ! ours "$BIN/vmlab"; then
    ask "$BIN/vmlab is from another install. Replace it?" \
      || err "$BIN/vmlab is from another install, and this one needs that name. Nothing was changed. Move it away and run this again:
  sudo mv $BIN/vmlab $BIN/vmlab.old"
  fi
}

# ── The group and its members ───────────────────────────────────────────────
make_group() {
  if [ -z "$gid" ]; then
    groupadd --system "$GROUP" || err "cannot make the group $GROUP. Nothing else was changed."
    gid="$(getent group "$GROUP" | cut -d: -f3)"
  elif [ -n "$private_to" ]; then
    say "The group $GROUP was there already, as the own group of the account $private_to. Its members can now reach the files of $private_to that are open to that group."
  fi
}

# Whether the distribution lets everybody use the render nodes.
render_is_open() {
  cat /usr/lib/udev/rules.d/*.rules /etc/udev/rules.d/*.rules 2>/dev/null |
    grep 'KERNEL=="renderD\*"' | grep -q 'MODE="0666"'
}

# join_group: the group of vmlab is needed. Without it nothing works.
join_group() {
  joined=""
  [ -n "$account" ] && ! in_group "$GROUP" || return 0
  gpasswd -a "$account" "$GROUP" >/dev/null \
    || err "cannot add $account to the group $GROUP. No program was changed."
  joined="$GROUP"
}

# join_devices: the groups of the distribution for KVM and the GPU (G3).
join_devices() {
  [ -n "$account" ] || return 0
  device_groups=kvm
  render_is_open || device_groups="kvm render"
  for name in $device_groups; do
    getent group "$name" >/dev/null && ! in_group "$name" || continue
    if gpasswd -a "$account" "$name" >/dev/null; then
      joined="${joined:+$joined, }$name"
    else
      warn "cannot add $account to the group $name, which the devices of KVM or the GPU need."
    fi
  done
}

# The daemon of the account starts with the machine only with this (A3).
linger() {
  [ -n "$account" ] && systemd_runs || return 0
  loginctl enable-linger "$account" \
    || warn "the daemon of $account starts at its first login and not with the machine, because this failed: loginctl enable-linger $account"
  # enable-linger does not wait for it, and the upgrade of the account asks it.
  systemctl start "user@$account_uid.service" 2>/dev/null || true
}

# old_session: whether a program of the account does not have the group yet.
# In a new session too, the helper (sd-pam) of systemd has no groups at all, and
# the sudo of this installer has those of root.
old_session() {
  cat /proc/[0-9]*/status 2>/dev/null | awk -v uid="$account_uid" -v gid="$gid" '
    $1 == "Uid:" {mine = ($2 == uid && $3 == uid)}
    $1 == "Groups:" && mine && NF > 1 {has = 0; for (i = 2; i <= NF; i++) if ($i == gid) has = 1; if (!has) old = 1}
    END {exit !old}'
}

# The steps of A6, which vmlab prints too (src/template/place.rs).
say_account() {
  if [ -z "$account" ]; then
    say "
No account was added to the group $GROUP. Each account that uses vmlab has to be in it:
  $INSTALLER --user <name>"
    return 0
  fi
  say "
The account $account is in the group $GROUP${joined:+ (added now: $joined)}."
  [ "$account_gid" != "$gid" ] && old_session || return 0
  if systemd_runs; then
    say "Its programs of now are older than that. To use vmlab, restart the computer.
Without a restart:
  1. Run: vmlab daemon stop. It also stops your labs.
  2. Save your work and log out. The next step ends every program of your account.
  3. As another user or as root: sudo systemctl restart user@$account_uid.service
  4. Log in again."
  else
    say "Its programs of now are older than that. To use vmlab:
  1. Run: vmlab daemon stop. It also stops your labs.
  2. Log out and log in again."
  fi
}

# ── The older vmlab in the home of the account (section 10) ─────────────────
# Root does nothing in a home. The new vmlab does it, as the account.
# can_upgrade <vmlab>: ends the install when the older one is from before the
# upgrade, and prints the steps for that.
can_upgrade() {
  [ -n "$account" ] || return 0
  said="$(as_account "$1" account upgrade --check --from-installer ${OLD_BIN_DIR:+--old-bin-dir "$OLD_BIN_DIR"} 2>&1)" && return 0
  printf '%s\n' "$said" >&2
  exit 1
}

# upgrade_account: only the account itself is asked, when it sits at this
# terminal. Otherwise the upgrade waits for nobody and says what is left.
upgrade_account() {
  [ -n "$account" ] || return 0
  # The next installer does not wait for an answer.
  exec 9>&-
  set -- "$LIB/current/bin/vmlab" account upgrade --from-installer \
    ${OLD_BIN_DIR:+--old-bin-dir "$OLD_BIN_DIR"} ${OLD_GUEST_DIR:+--old-guest-dir "$OLD_GUEST_DIR"}
  if [ "$account" = "$CALLER" ] && terminal; then
    of_account "$@" </dev/tty && return 0
  else
    as_account "$@" && return 0
  fi
  warn "vmlab is installed, but the upgrade of the account $account did not come to its end.
It can run again at any time, as $account: vmlab account upgrade"
}

# ── The fast path ───────────────────────────────────────────────────────────
# can_have_caps: whether the helper gets its capabilities, tried on an empty
# file beside the versions. Else `no_caps` says why not.
can_have_caps() {
  no_caps=""
  if [ "$FASTPATH" = no ]; then
    no_caps="--no-fastpath was given"
    return 1
  fi
  if is_wsl; then
    no_caps="WSL 2 cannot run it"
  elif have findmnt && findmnt -no OPTIONS -T "$LIB" 2>/dev/null | grep -qw nosuid; then
    no_caps="$LIB is on a mount with the option nosuid, where the kernel ignores the capabilities of a file"
  elif ! have setcap || ! have getcap; then
    no_caps="setcap is not installed (libcap2-bin on Debian and Ubuntu, libcap elsewhere). Install it and run this again"
  else
    : > "$work/probe"
    failed="$(setcap "$CAPS" "$work/probe" 2>&1)" \
      || no_caps="this kernel or file system refuses the capabilities: $failed"
  fi
  [ -n "$no_caps" ] || return 0
  warn "the eBPF fast path of the network stays off: $no_caps.
vmlab uses its slower network, which needs no rights. Everything else works."
  return 1
}

has_caps() { have getcap && getcap "$1" 2>/dev/null | grep -q cap_bpf; }

# ── One version, one folder (L1, L2) ────────────────────────────────────────
# whole <folder>: each file is as it was installed, and the helper has the
# owner, the mode and the capabilities that it gets now.
whole() {
  [ -f "$1/SHA256SUMS.installed" ] && [ -f "$1/bin/vmlab-fastpath" ] || return 1
  (cd -- "$1" && sha256sum --check --quiet --strict SHA256SUMS.installed) >/dev/null 2>&1 || return 1
  [ "$(stat -c '%u:%g %a' -- "$1/bin/vmlab-fastpath")" = "0:$gid 750" ] || return 1
  if has_caps "$1/bin/vmlab-fastpath"; then [ "$caps" = yes ]; else [ "$caps" = no ]; fi
}

# pick_folder: sets `folder` to a whole one of this build and returns 0, or to
# a free name and returns 1. What is in place is never changed: a damaged one,
# or one with other rights for the helper, is left for remove_old.
pick_folder() {
  folder="$build"
  number=1
  while [ -e "$LIB/$folder" ] || [ -L "$LIB/$folder" ]; do
    if whole "$LIB/$folder"; then return 0; fi
    number=$((number + 1))
    folder="$build-$number"
  done
  return 1
}

# get <asset>: download it and check it against the signed list.
get() {
  say "Downloading $1"
  download_file "$BASE_URL/$tag/$1" "$verify_dir/$1" || err "download failed: $BASE_URL/$tag/$1
Nothing was changed. Behind a proxy, give its address to root: sudo https_proxy=... sh install.sh ..."
  verify_asset "$1" "$verify_dir/$1"
}

get_weave() {
  say "Downloading $1"
  weave_url="https://github.com/Configweave/config-weave/releases/download/v$WEAVE_VERSION/$1"
  download_file "$weave_url" "$verify_dir/$1" || err "download failed: $weave_url
Nothing was changed."
  [ "$(sha256sum < "$verify_dir/$1" | cut -d' ' -f1)" = "$2" ] || err "checksum mismatch for $1"
}

# put <file> <place> <mode>
put() {
  mv -T -- "${verify_dir:?}/$1" "${new:?}/$2"
  chmod "${3:?}" "${new:?}/$2"
}

# unpack <archive> <folder> [tar option]
unpack() {
  mkdir -p "$new/$2"
  tar -xzf "$verify_dir/$1" -C "$new/$2" --no-same-owner ${3:+"$3"} || err "$1 does not unpack. Nothing was changed."
  # The room on the disk is needed for the next one.
  : > "$verify_dir/$1"
}

# fill: the whole version in $new, from files that are checked.
fill() {
  suffix=linux-x86_64
  for asset in "vmlab-$VERSION-$suffix" "vmlab-fastpath-$VERSION-$suffix" "vmlab-port-$VERSION-$suffix" \
    "vmlab-guest-$VERSION.tar.gz" "vmlab-hv-$VERSION-$suffix.tar.gz" "$system"; do
    get "$asset"
  done
  get_weave config-weave-linux-x86_64 "$WEAVE_LINUX_SHA"
  get_weave config-weave-windows-x86_64.exe "$WEAVE_WINDOWS_SHA"

  mkdir -p "$new/bin" "$new/config-weave"
  put "vmlab-$VERSION-$suffix" bin/vmlab 0755
  put "vmlab-port-$VERSION-$suffix" bin/vmlab-port 0755
  put "vmlab-fastpath-$VERSION-$suffix" bin/vmlab-fastpath 0600
  put config-weave-linux-x86_64 config-weave/config-weave-linux-x86_64 0755
  put config-weave-windows-x86_64.exe config-weave/config-weave-windows-x86_64.exe 0755
  unpack "vmlab-guest-$VERSION.tar.gz" guest
  unpack "vmlab-hv-$VERSION-$suffix.tar.gz" hv --strip-components=1
  unpack "$system" system
  for part in hv/bin/vmlab-hv guest/agent "system/$UNIT"; do
    [ -e "$new/$part" ] || err "the release has no $part. Nothing was changed."
  done
  # The icons of the viewer are for the machine here, not for one home.
  if [ -d "$new/hv/share" ]; then mv -T -- "${new:?}/hv/share" "${new:?}/share"; fi
  chmod -R u=rwX,go=rX "${new:?}"
  chmod 0600 "${new:?}/bin/vmlab-fastpath"

  reported="$("$new/bin/vmlab" --version </dev/null 2>&1)" \
    || err "the new vmlab does not run on this machine: $reported
Nothing was changed."
  case "$reported" in
    *"$VERSION"*) ;;
    *) err "the new vmlab says that it is '$reported' and not $VERSION. Nothing was changed." ;;
  esac
}

# seal: what needs the group, then the list of the files, then the name.
seal() {
  helper="${new:?}/bin/vmlab-fastpath"
  # A change of the owner drops capabilities, so they come last.
  chown "0:$gid" "${helper:?}"
  chmod 0750 "${helper:?}"
  if [ "$caps" = yes ]; then setcap "$CAPS" "$helper" || err "setcap failed on the new helper. The version in use is as before."; fi
  (cd -- "$new" && find . -type f -exec sha256sum {} +) > "$work/installed"
  chmod 0644 "${work:?}/installed"
  mv -T -- "${work:?}/installed" "${new:?}/SHA256SUMS.installed"
  # A loss of power must not leave a link to files that never reached the disk.
  sync -f "$new" 2>/dev/null || sync
  mv -T -- "${new:?}" "$LIB/${folder:?}"
}

# ── Links, unit and store ───────────────────────────────────────────────────
# link <target> <path>: in one step, and only where nothing of others is.
link() {
  if [ -e "$2" ] || [ -L "$2" ]; then
    if [ -L "$2" ] && [ "$(readlink -- "$2")" = "$1" ]; then return 0; fi
    # check_machine has asked about vmlab itself.
    if ! ours "$2" && [ "$2" != "$LIB/current" ] && [ "$2" != "$BIN/vmlab" ]; then
      warn "$2 is from another install and stays. vmlab does not need it."
      return 0
    fi
  fi
  mkdir -p -- "$(dirname -- "$2")"
  ln -s -- "$1" "$work/link"
  mv -fT -- "${work:?}/link" "${2:?}"
}

icon_cache() {
  if [ -f "$SHARE/icons/hicolor/icon-theme.cache" ] && have gtk-update-icon-cache; then
    gtk-update-icon-cache --force --quiet --ignore-theme-index "$SHARE/icons/hicolor" || true
  fi
}

install_unit() {
  if [ "$(cat "$LIB/current/system/$UNIT")" != "$(cat "$UNITS/$UNIT" 2>/dev/null)" ]; then
    mkdir -p "$UNITS"
    cp -- "${LIB:?}/current/system/$UNIT" "${work:?}/unit"
    sync -- "${work:?}/unit" 2>/dev/null || sync
    mv -fT -- "${work:?}/unit" "${UNITS:?}/$UNIT"
  fi
  if have systemctl; then
    systemctl --global --quiet enable "$UNIT" \
      || warn "the daemon does not start with the machine, because this failed: systemctl --global enable $UNIT
The first command of vmlab starts it."
  fi
}

# install_store: a new one is made under another name, where no member looks.
# One that is open to the group is only looked at.
install_store() {
  mkdir -p "$STATE"
  if [ ! -e "$STORE" ] && [ ! -L "$STORE" ]; then
    fresh="$(mktemp -d "$STATE/.templates-XXXXXX")"
    : > "${fresh:?}/.lock"
    chown "0:$gid" "${fresh:?}/.lock" "${fresh:?}"
    chmod 0660 "${fresh:?}/.lock"
    chmod 2770 "${fresh:?}"
    mv -T -- "${fresh:?}" "$STORE"
    return 0
  fi
  facts="$(stat -Lc '%u %g %a' -- "$STORE")" || { warn "$STORE leads to nothing. Each member gets an error until it is mended."; return 0; }
  [ "${facts#* }" != "$gid 2770" ] || return 0
  # A new disk that is mounted there, which only root can write so far.
  if disk="$(root_only "$STORE")" && [ -z "$(ls -A -I lost+found -- "$disk/")" ]; then
    : > "${disk:?}/.lock"
    chown "0:$gid" "${disk:?}/.lock"
    chmod 0660 "${disk:?}/.lock"
    chown "0:$gid" "${disk:?}/"
    chmod 2770 "${disk:?}/"
    return 0
  fi
  warn "the template store $STORE has the wrong group or mode, and nobody can use it so. As root: chgrp $GROUP $STORE/ && chmod 2770 $STORE/"
}

# ── Old versions ────────────────────────────────────────────────────────────
# sweep: what an installer that was ended has left.
sweep() {
  for remnant in "$LIB"/.new-* "$LIB"/.gone-* "$STATE"/.templates-*; do
    if [ -d "$remnant" ] && [ ! -L "$remnant" ]; then rm -rf -- "${remnant:?}"; fi
  done
}

# remove_old: each other version that no process runs from (L5).
remove_old() {
  used=" $(running | cut -d' ' -f3 | sort -u | tr '\n' ' ')"
  for old in "$LIB"/*; do
    [ -d "$old" ] && [ ! -L "$old" ] || continue
    name="${old##*/}"
    [ "$name" != "$folder" ] || continue
    case "$used" in *" $name "*) continue ;; esac
    mv -T -- "${old:?}" "/usr/local/lib/vmlab/.gone-${name:?}"
    rm -rf -- "/usr/local/lib/vmlab/.gone-${name:?}"
  done
}

# The accounts whose daemons still run another version (I5).
say_old_daemons() {
  who="$(running | awk -v now="$folder" '$3 != now {print $2}' | names)"
  [ -z "$who" ] || say "
The labs that run go on with the older vmlab. It still runs for: $who
The new one cannot manage them. Each of these accounts changes to it, when it
suits, with: vmlab daemon stop
That stops all its labs, and the next command starts the new daemon. Until then
the older program manages them:
$(running | awk -v now="$folder" '$3 != now {print $3}' | sort -u | sed "s|.*|  $LIB/&/bin/vmlab|")"
}

# Libraries of the system that vmlab-hv needs and that no release has.
say_hypervisor() {
  if failed="$("$LIB/current/hv/bin/vmlab-hv" --version </dev/null 2>&1)"; then return 0; fi
  warn "vmlab-hv, which runs the machines, does not start: $(printf '%s\n' "$failed" | head -n 1)
It needs libraries of the system. To install them:"
  if have apt-get; then
    say "  sudo apt-get install -y libegl1 libopengl0 libgbm1 libepoxy0 libdrm2 libvulkan1 libpipewire-0.3-0 libpulse0 liblzma5" >&2
  elif have dnf; then
    say "  sudo dnf install -y libglvnd-egl mesa-libgbm libepoxy libdrm vulkan-loader pipewire-libs pulseaudio-libs xz-libs" >&2
  elif have pacman; then
    say "  sudo pacman -S --needed libglvnd mesa libepoxy libdrm vulkan-icd-loader libpipewire libpulse xz" >&2
  else
    say "  See the README in $LIB/current/hv." >&2
  fi
}

# ── install ─────────────────────────────────────────────────────────────────
install_machine() {
  need_tools awk cut dirname env find flock getent gpasswd grep groupadd gzip head id mktemp paste \
    readlink realpath sed setpriv setsid sha256sum sort stat tar tr
  take_lock
  case "$VERSION" in ''|*[!0-9A-Za-z.-]*) err "invalid release version" ;; esac
  check_machine
  if [ "$INSECURE_SKIP_SIGNATURE" -eq 1 ]; then
    warn_insecure
  else
    find_cosign
    root_cosign="$(root_only "$COSIGN")" || root_cosign=""
    [ -z "$COSIGN" ] || [ -n "$account" ] || [ -n "$root_cosign" ] \
      || err "another account than root can change $COSIGN, so root does not run it. Nothing was changed. Install it for root: sudo install -m 0755 $COSIGN /usr/local/bin/cosign"
    need_cosign
  fi
  if [ -n "$RELEASE_KEY_FILE" ]; then
    root_key="$(root_only "$RELEASE_KEY_FILE")" \
      || err "another account than root can change $RELEASE_KEY_FILE, or it is not there. Nothing was changed. Copy the key to a folder of root and name that: sudo install -m 0644 <key> /root/release.pub"
    RELEASE_KEY_FILE="$root_key"
  fi

  sweep
  mkdir -p "$LIB"
  work="$(mktemp -d "$LIB/.new-XXXXXX")"
  end_work() {
    rm -rf -- "${work:?}"
    # A first install that failed leaves no folder.
    rmdir --ignore-fail-on-non-empty /usr/local/lib/vmlab 2>/dev/null || true
  }
  trap end_work EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
  # The account may read it, for cosign.
  chmod 0755 "${work:?}"
  verify_dir="$work/download"
  new="$work/version"
  mkdir "$verify_dir" "$new"
  system="vmlab-system-$VERSION.tar.gz"
  tag="v$VERSION"

  download_file "$BASE_URL/$tag/SHA256SUMS" "$verify_dir/SHA256SUMS" || err "release has no checksum manifest"
  [ "$INSECURE_SKIP_SIGNATURE" -eq 1 ] || verify_signature
  lists "$system" || err "the signed list of vmlab $VERSION has no $system, so it is no release for a whole machine. Nothing was changed."
  build="$VERSION-$(sha256sum < "$verify_dir/SHA256SUMS" | cut -c1-8)"

  caps=no
  if can_have_caps; then caps=yes; fi
  if pick_folder; then
    say "The files of vmlab $VERSION are in place already."
    can_upgrade "$LIB/$folder/bin/vmlab"
    make_group
    join_group
  else
    fill
    can_upgrade "$new/bin/vmlab"
    make_group
    join_group
    seal
  fi

  # From here each step leaves a machine that works, with the version of
  # before or with the new one.
  install_store
  link "$folder" "$LIB/current"
  link "$LIB/current/bin/vmlab" "$BIN/vmlab"
  link "$LIB/current/hv/bin/vmlab-hv" "$BIN/vmlab-hv"
  link "$LIB/current/hv/bin/vmlab-hv-viewer" "$BIN/vmlab-hv-viewer"
  link "$LIB/current/config-weave/config-weave-linux-x86_64" "$BIN/config-weave"
  if [ -d "$LIB/current/share" ]; then
    (cd -- "$LIB/current/share" && find . -type f -printf '%P\n') | while read -r file; do
      link "$LIB/current/share/$file" "$SHARE/$file"
    done
  fi
  icon_cache
  install_unit
  join_devices
  linger
  remove_old

  say "
vmlab $VERSION is installed for the whole machine.
  Programs:   vmlab, vmlab-hv, vmlab-hv-viewer and config-weave in $BIN
  Files:      $LIB/$folder
  Templates:  $STORE, shared by the group $GROUP"
  if systemd_runs; then
    say "  Daemon:     one for each member, started by the unit $UNIT"
  else
    say "  Daemon:     one for each member, started by the first command of vmlab"
  fi
  if [ "$caps" = yes ]; then
    say "  Fast path:  the network helper has CAP_BPF and CAP_NET_ADMIN, for the group $GROUP"
  else
    say "  Fast path:  off ($no_caps)"
  fi
  say_hypervisor
  say_account
  say_old_daemons
  upgrade_account
}

# ── --user alone ────────────────────────────────────────────────────────────
add_member() {
  need_tools awk cut env flock getent gpasswd grep id paste sed setpriv setsid stat tr
  [ -n "$account" ] || err "--user needs the name of an account"
  take_lock
  [ -L "$LIB/current" ] || err "vmlab is not installed for the whole machine"
  check_group
  [ -n "$gid" ] || err "the group $GROUP is gone. Install vmlab again: $INSTALLER --pre --user $account"
  can_upgrade "$LIB/current/bin/vmlab"
  join_group
  join_devices
  linger
  say_account
  upgrade_account
}

# ── --uninstall ─────────────────────────────────────────────────────────────
# stop_daemons: nothing is removed while a program of vmlab runs.
stop_daemons() {
  uids="$(running | cut -d' ' -f2 | sort -un)"
  [ -n "$uids" ] || return 0
  say "vmlab still runs for: $(printf '%s\n' "$uids" | names)"
  for number in $uids; do
    name="$(printf '%s\n' "$number" | names)"
    ask "Stop vmlab for $name? This stops the labs of that account." \
      || err "nothing was removed, because vmlab still runs for: $(printf '%s\n' "$uids" | names)
Each of them runs: vmlab daemon stop. That also stops its labs.
Then run this again. At a terminal this can also stop them, after a yes for each."
  done
  for number in $uids; do
    name="$(getent passwd "$number" | cut -d: -f1)"
    [ -n "$name" ] || err "nothing was removed: programs of uid $number still run, and no account has that uid"
    find_account "$name"
    say "Stopping the labs and the daemon of $name"
    as_account "$BIN/vmlab" daemon stop || true
  done
  waited=0
  while [ -n "$(running)" ]; do
    if [ "$waited" -ge 30 ]; then
      err "nothing was removed, because these programs still run (process, uid, version):
$(running)
End them and run this again."
    fi
    waited=$((waited + 1))
    sleep 1
  done
}

# store_users: the accounts with marks on a template (U1). Nothing but the
# number of an account counts as one.
store_users() {
  { find "$STORE/.uses" -mindepth 4 -maxdepth 4 -type f -printf '%f\n' 2>/dev/null || true; } |
    { grep -xE '[0-9]{1,10}' || true; } | names
}

# empty_store: the members can put links there, so root deletes nothing in it.
# Each owner of something in it does, with the group that opens the folders.
empty_store() {
  (
    cd -- "$STORE/"
    for round in 1 2 3; do
      owners="$(find . -mindepth 1 -printf '%U\n' 2>/dev/null | sort -un)" || true
      for number in $owners; do
        # The lock is of root, and the group is enough to delete it.
        [ "$number" -ne 0 ] || number=65534
        setpriv --reuid "$number" --regid "$gid" --clear-groups --no-new-privs \
          find . -mindepth 1 -delete </dev/null 9>&- 2>/dev/null || true
      done
    done
  )
}

remove_store() {
  [ -e "$STORE" ] || [ -L "$STORE" ] || return 0
  users="$(store_users)"
  size="$(du -shx -- "$STORE/" 2>/dev/null | cut -f1)"
  if ! { [ -n "$gid" ] && ask "Delete the shared templates in $STORE (${size:-size not known})? ${users:+These accounts have labs that need some of them: $users. }This cannot be undone."; }; then
    left="$left
  $STORE: the shared templates (${size:-size not known})${users:+. Accounts with labs that need them: $users}"
    return 0
  fi
  empty_store
  if [ -L "$STORE" ] || ! rmdir -- "$STORE" 2>/dev/null; then
    rest="$(ls -A -I lost+found -- "$STORE/" 2>/dev/null)" || true
    if [ -n "$rest" ]; then
      left="$left
  $STORE: some of it could not be deleted"
    else
      left="$left
  $STORE: empty. It is a link or a mount, which vmlab did not make"
    fi
    return 0
  fi
  say "Deleted the shared templates."
  rmdir --ignore-fail-on-non-empty "$STATE" 2>/dev/null || true
}

remove_group() {
  [ -n "$gid" ] || return 0
  if [ -e "$STORE" ] || [ -L "$STORE" ]; then
    left="$left
  the group $GROUP, which the templates belong to"
  elif [ -n "$private_to" ]; then
    left="$left
  the group $GROUP, which is the own group of the account $private_to"
  elif ask "Remove the group $GROUP?" && groupdel "$GROUP"; then
    say "Removed the group $GROUP."
  else
    left="$left
  the group $GROUP. To remove it: sudo groupdel $GROUP"
  fi
}

# remove_programs: the links first, so that nobody starts what goes next.
remove_programs() {
  for name in vmlab vmlab-hv vmlab-hv-viewer config-weave; do
    if ours "/usr/local/bin/$name"; then rm -f -- "/usr/local/bin/${name:?}"; fi
  done
  for top in applications icons; do
    [ -d "$SHARE/$top" ] || continue
    find "$SHARE/$top" -type l -lname "$LIB/*" -printf '%P\n' | while read -r file; do
      rm -f -- "/usr/local/share/${top:?}/${file:?}"
      (cd -- "$SHARE" && rmdir -p --ignore-fail-on-non-empty -- "$(dirname -- "$top/$file")") 2>/dev/null || true
    done
  done
  icon_cache
  if [ -e "$UNITS/$UNIT" ]; then
    if have systemctl; then systemctl --global --quiet disable "$UNIT" || true; fi
    rm -f -- /usr/local/lib/systemd/user/vmlab-daemon.service
    rmdir --ignore-fail-on-non-empty "$UNITS" /usr/local/lib/systemd 2>/dev/null || true
  fi
  rm -f -- /usr/local/lib/vmlab/current
  for old in "$LIB"/*; do
    if [ -d "$old" ] && [ ! -L "$old" ]; then rm -rf -- "/usr/local/lib/vmlab/${old##*/}"; fi
  done
  sweep
  # In a VM of vmlab the agent stays there.
  rmdir --ignore-fail-on-non-empty /usr/local/lib/vmlab 2>/dev/null || true
  say "Removed the programs, the unit and the files of vmlab."
}

uninstall_machine() {
  need_tools awk cut dirname env find flock getent grep id paste readlink sed setpriv setsid sort stat tr
  take_lock
  if [ -z "$(find "$LIB" -mindepth 1 -maxdepth 1 -type d 2>/dev/null)" ] && [ ! -e "$UNITS/$UNIT" ] && [ ! -e "$STORE" ] && [ ! -L "$STORE" ] && ! ours "$BIN/vmlab"; then
    err "vmlab is not installed for the whole machine here. There is nothing to remove."
  fi
  [ ! -e /etc/systemd/system/vmlab-port.service ] \
    || err "the port service of server mode is installed, and only vmlab can remove it. Nothing was removed. Run this first: vmlab server uninstall"
  read_group
  members=""
  [ -z "$gid" ] || members="$(getent group "$GROUP" | cut -d: -f4)"
  stop_daemons
  remove_programs

  left=""
  remove_store
  remove_group
  lingering=""
  for name in $(printf '%s' "$members" | tr ',' ' '); do
    if [ -e "/var/lib/systemd/linger/$name" ]; then lingering="${lingering:+$lingering, }$name"; fi
  done
  say "
What stays:$left
  the labs of each account, and in its home ~/.config/vmlab, ~/.local/state/vmlab and
  ~/.local/share/vmlab, with its own templates"
  [ -z "$members" ] || say "  the groups kvm and render of: $(printf '%s' "$members" | sed 's/,/, /g')"
  [ -z "$lingering" ] || say "  programs that start without a login (loginctl disable-linger <name>) for: $lingering"
  terminal || say "
Nothing was asked, because there is no terminal. Run this at one to be asked about
the templates and the group."
}

account=""
joined=""
[ "$(id -u)" -eq 0 ] || err "this is the work of root"
if [ -n "$ACCOUNT" ]; then
  find_account "$ACCOUNT"
  [ "$account_uid" -ne 0 ] || err "root can use vmlab without the group $GROUP. Name another account"
fi
case "$DO" in
  install) install_machine ;;
  member) add_member ;;
  uninstall) uninstall_machine ;;
  *) err "unknown work: $DO" ;;
esac
ROOT_TEXT
}

# as_root install|member|uninstall: run root_text, through sudo when this is
# an account. These values are all that root gets.
as_root() {
  work="$1"
  who="$ACCOUNT"
  # Who sits at the terminal.
  caller="${SUDO_USER:-}"
  if [ "$(id -u)" -eq 0 ]; then
    [ -n "$who" ] || who="${SUDO_USER:-}"
    if [ "$who" = root ] && [ -z "$ACCOUNT" ]; then who=""; fi
  else
    for name in VMLAB_RELEASE_BASE_URL VMLAB_RELEASE_KEY VMLAB_INSECURE_SKIP_SIGNATURE; do
      eval "value=\${$name:-}"
      case "$value" in ''|0) ;; *) err "root takes no variable of an account, and $name is set. Unset it, or give it to root: sudo $name=... sh install.sh ..." ;; esac
    done
    caller="$(id -un)"
    [ -n "$who" ] || who="$caller"
    again="--user $who"
    case "$work" in
      install) again="$again --version $ver"; printf 'vmlab %s is installed for the whole machine, which needs root. sudo may ask for your password.\n' "$ver" ;;
      uninstall) again=--uninstall; printf 'The removal needs root. sudo may ask for your password.\n' ;;
      *) printf 'This needs root. sudo may ask for your password.\n' ;;
    esac
    have sudo || err "sudo is not installed. As root, run:
  curl -fsSL https://vmlab.io/install.sh | sh -s -- $again"
  fi
  capabilities=yes
  [ "$FASTPATH" != no ] || capabilities=no
  set -- PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C \
    DO="$work" VERSION="${ver:-}" ACCOUNT="$who" CALLER="$caller" \
    OLD_BIN_DIR="$OLD_BIN_DIR" OLD_GUEST_DIR="$OLD_GUEST_DIR" COSIGN="${COSIGN:-}" FASTPATH="$capabilities" \
    BASE_URL="${BASE_URL%/}" RELEASE_KEY="$RELEASE_KEY" RELEASE_KEY_FILE="$RELEASE_KEY_FILE" \
    INSECURE_SKIP_SIGNATURE="$INSECURE_SKIP_SIGNATURE" \
    sh -c "$(shared_text)
$(root_text)" vmlab-install
  if [ "$(id -u)" -eq 0 ]; then
    for name in http_proxy https_proxy HTTPS_PROXY all_proxy ALL_PROXY no_proxy NO_PROXY; do
      eval "value=\${$name:-}"
      [ -z "$value" ] || set -- "$name=$value" "$@"
    done
    env -i "$@"
  else
    sudo env -i "$@"
  fi
}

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

# ── Without a release ───────────────────────────────────────────────────────
if [ "$UNINSTALL" -eq 1 ]; then
  as_root uninstall
  exit 0
fi
if [ -n "$ACCOUNT" ] && [ -z "$VERSION" ] && [ "$PRE" -eq 0 ] && [ -L "$MACHINE/current" ]; then
  as_root member
  exit 0
fi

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
have sha256sum || err "need sha256sum on PATH to verify release assets"
asset="vmlab-${ver}-${suffix}"
BASE_URL="${BASE_URL%/}"
url="$BASE_URL/$tag/$asset"

# ── Download ────────────────────────────────────────────────────────────────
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

# ── For the whole machine, or into a home ───────────────────────────────────
# Nothing has authenticated the list yet. That is enough to choose: root checks
# the list again in a copy of its own, and an install in a home checks it below.
COSIGN="$(command -v cosign || true)"
if [ -z "$FETCH" ]; then
  if lists "vmlab-system-${ver}.tar.gz"; then
    [ -z "$HOME_ONLY" ] || err "vmlab $ver is installed for the whole machine, in fixed places that each user finds and with the guest files of the same version. So it does not take: $HOME_ONLY
Run this again without it. If an older vmlab is in such a folder, name the folder with
--old-bin-dir or --old-guest-dir."
    # Root asks for cosign itself. An account hears about it before sudo does.
    if [ "$(id -u)" -ne 0 ] && [ "$INSECURE_SKIP_SIGNATURE" -eq 0 ]; then need_cosign; fi
    as_root install
    report_tools machine
    exit 0
  fi
  [ -z "$ACCOUNT" ] || err "--user is for an install for the whole machine, and vmlab $ver installs into the home of one account"
  # The step in between that `vmlab account upgrade` asks for: an account whose
  # vmlab is older than the upgrade knows gets this version in its place.
  case "$ver $("$BIN_DIR/vmlab" --version 2>/dev/null </dev/null || true)" in
    "0.53.0-alpha vmlab 0."[0-9].*|"0.53.0-alpha vmlab 0."[1-4][0-9].*|"0.53.0-alpha vmlab 0.50."*) between=1 ;;
    *) between=0 ;;
  esac
  if [ -L "$MACHINE/current" ] && [ "$between" -eq 0 ]; then
    err "vmlab is installed for the whole machine here, and vmlab $ver installs into the home of one account. Take a newer version, or remove the install of the machine first:
  curl -fsSL https://vmlab.io/install.sh | sh -s -- --uninstall"
  fi
  if [ "$(id -u)" -eq 0 ] && [ "${SUDO_UID:-0}" != 0 ]; then
    err "vmlab $ver installs into the home of one account. Run it without sudo:
  curl -fsSL https://vmlab.io/install.sh | sh -s -- --version $ver"
  fi
fi

if [ "$INSECURE_SKIP_SIGNATURE" -eq 1 ]; then
  warn_insecure
else
  need_cosign
  verify_signature
fi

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

printf 'Installing vmlab %s to %s\n' "$ver" "$BIN_DIR"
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

report_tools home
