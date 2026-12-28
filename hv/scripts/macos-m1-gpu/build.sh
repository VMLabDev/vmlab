#!/usr/bin/env bash
# build.sh OUT: our two programs for macOS 13.0 on arm64, with zig (uvx gets it: nothing is installed)
set -eu
out=${1:?a folder for the programs}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")"
python3 -c 'import json, sys; print("\n".join(json.dumps(line) for line in sys.stdin))' < shaders.metal > "$out/shaders.inc"
for p in features pictures; do
  uvx --from ziglang==0.17.1 python-zig cc -target aarch64-macos.13.0 -O2 -s -Wall -Wextra -I "$out" -o "$out/$p" "$p.c"
done
sha256sum "$out"/features "$out"/pictures
