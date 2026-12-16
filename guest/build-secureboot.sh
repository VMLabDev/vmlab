#!/usr/bin/env bash
# Build the default Microsoft VARS without changing the pristine Debian copy.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
arch="${1:-x86_64}"
case "$arch" in
  x86_64) base=OVMF_VARS_4M.ms ;;
  aarch64) base=AAVMF_VARS.ms ;;
  *) echo "build-secureboot: unsupported arch $arch" >&2; exit 1 ;;
esac
OUT="$SCRIPT_DIR/dist/firmware/$arch"
command -v uv >/dev/null || { echo "build-secureboot: missing uv; run scripts/guest-toolchains.sh uv" >&2; exit 1; }
work="$(mktemp -d "$OUT/secureboot.XXXXXX")"
# shellcheck disable=SC2064
trap "rm -rf '$work'" EXIT
uv run --frozen --script "$SCRIPT_DIR/enroll-secureboot.py" \
  --template "$OUT/$base.debian.fd" \
  --microsoft-manifest "$SCRIPT_DIR/secureboot/microsoft-2023.json" \
  --output "$work/vars.fd" >"$work/BUILDINFO.json"
[ -n "$work" ] && [ "$work" != / ] || { echo "VML-88: work is empty or /" >&2; exit 1; }
[ -n "$OUT" ] && [ "$OUT" != / ] || { echo "VML-88: OUT is empty or /" >&2; exit 1; }
cp --sparse=always "$work/vars.fd" "$OUT/$base.fd"
chmod 0644 "$OUT/$base.fd"
install -m 0644 "$work/BUILDINFO.json" "$OUT/SECUREBOOT-BUILDINFO.json"
