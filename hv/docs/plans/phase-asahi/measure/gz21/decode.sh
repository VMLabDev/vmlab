#!/usr/bin/env bash
# GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU15): the corpora of
# shim.sh through the instruction table of vmlab-hv-agx (decode.rs).
#
#   decode.sh <work-dir> <source-dir> <checkout>
#
# <work-dir> is that of shim.sh, <checkout> a checkout of this repo. The
# crate is copied into <work-dir>/decode with a manifest of its own, so
# nothing is built in the checkout and the workspace is not changed.
set -eu

work=${1:?give the work directory of shim.sh}
src=${2:?give the directory of decode.rs}
repo=${3:?give a checkout of the repo}
[ "$work" != / ] && [ -n "$work" ] || exit 1
work=$(realpath "$work")
src=$(realpath "$src")
repo=$(realpath "$repo")
[ -n "$work" ] && [ -d "$work" ] || exit 1
[ -n "$src" ] && [ -d "$src" ] || exit 1
[ -n "$repo" ] && [ -d "$repo" ] || exit 1
[ -d "$work/shim" ] && [ -d "$repo/hv/crates/vmlab-hv-agx/src" ] || exit 1

d=$work/decode
mkdir -p "$d/examples"
rm -rf "$d/src"
cp -r "$repo/hv/crates/vmlab-hv-agx/src" "$d/src"
cp "$src/decode.rs" "$d/examples/gz21decode.rs"
cat > "$d/Cargo.toml" <<'TOML'
[package]
name = "vmlab-hv-agx"
version = "0.0.0"
edition = "2024"

[dependencies]
thiserror = "2"

[dev-dependencies]
serde_json = "1"

[workspace]
TOML
git -C "$repo" rev-parse HEAD > "$d/commit.txt" 2> /dev/null || echo "not a checkout" > "$d/commit.txt"
cd "$d"
cargo run --quiet --release --example gz21decode -- "$work"/shim/*.jsonl > "$work/shim/decode.txt"
cat "$work/shim/decode.txt"
