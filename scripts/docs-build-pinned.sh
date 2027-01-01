#!/usr/bin/env bash
set -eu

# CI and publishing use the same revision as the lab file parser.
rev=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["dependencies"]["wcl_lang"]["rev"])')
tools="${VMLAB_TARGET_ROOT:-$PWD/target}/docs-tools"
WCL_EDITOR_UI_SKIP=1 cargo install --root "$tools" --git https://github.com/wiltaylor/wcl.git \
    --rev "$rev" --locked wcl
export PATH="$tools/bin:$PATH"
wcl --version
just docs-clean
just docs-build
