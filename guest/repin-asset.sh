#!/usr/bin/env bash
# Deliberately replace one Alpine pin after both architectures are available.
set -euo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/build-asset.sh"

package="${1:-linux-virt}"
for entry in "${PACKAGES[@]}"; do
  IFS='|' read -r repo name old_version old_x86 old_arm <<<"$entry"
  [[ "$name" != "$package" ]] || break
done
[[ "$name" == "$package" ]] || die "no pin for $package"

declare -A versions=()
for arch in x86_64 aarch64; do
  index="$(curl -fsSL "$(package_dir "$repo" "$arch")/")"
  latest="$(latest_version "$name" <<<"$index")"
  [[ -n "$latest" ]] || die "no upstream APK for $name ($arch)"
  versions[$arch]="$latest"
done
pins="${versions[x86_64]}"
if [[ "$pins" != "${versions[aarch64]}" ]]; then
  pins+=",${versions[aarch64]}"
fi
if [[ "$pins" == "$old_version" ]]; then
  log "$name is already pinned at $pins"
  exit 0
fi

mkdir -p -- "$CACHE_DIR"
work="$(mktemp -d "$CACHE_DIR/.repin.XXXXXX")"
[ -n "$work" ] && [ "$work" != / ] || exit 1
pin_tmp=''
cleanup() {
  rm -rf -- "$work"
  if [ -n "$pin_tmp" ] && [ "$pin_tmp" != / ]; then rm -f -- "$pin_tmp"; fi
}
trap cleanup EXIT

declare -A hashes=()
for arch in x86_64 aarch64; do
  file="$work/$arch.apk"
  curl -fsSL -o "$file" "$(package_dir "$repo" "$arch")/$name-${versions[$arch]}.apk"
  hash="$(sha256sum "$file")"
  hashes[$arch]="${hash%% *}"
done
for arch in x86_64 aarch64; do
  file="$CACHE_DIR/${arch}--$name-${versions[$arch]}.apk"
  if [[ -e "$file" ]]; then
    verify_pkg "${hashes[$arch]}" "$file" || die "sha256 mismatch for $file"
  else
    [ -n "$file" ] && [ "$file" != / ] || exit 1
    chmod 0644 "$work/$arch.apk"
    mv -fT -- "$work/$arch.apk" "$file"
  fi
done

pin_file="$SCRIPT_DIR/build-asset.sh"
pin_tmp="$(mktemp "$SCRIPT_DIR/.build-asset.XXXXXX")"
[ -n "$pin_tmp" ] && [ "$pin_tmp" != / ] || exit 1
new_entry="$repo|$name|$pins|${hashes[x86_64]}|${hashes[aarch64]}"
awk -v old="  \"$entry\"" -v new="  \"$new_entry\"" '
  $0 == old { print new; changed++; next }
  { print }
  END { if (changed != 1) exit 1 }
' "$pin_file" >"$pin_tmp"
chmod --reference="$pin_file" "$pin_tmp"
[ -n "$pin_file" ] && [ "$pin_file" != / ] || exit 1
mv -fT -- "$pin_tmp" "$pin_file"
log "pinned $name at ${versions[x86_64]} (x86_64) and ${versions[aarch64]} (aarch64)"
