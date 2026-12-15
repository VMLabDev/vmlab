#!/bin/sh
set -eu
seconds=${1:-60}
case "$seconds" in ''|*[!0-9]*|0) printf '%s\n' 'seconds must be a positive integer' >&2; exit 2;; esac
root=$(pwd)
nightly=$(awk -F '"' '/^channel = / {print $2}' "$root/ebpf/rust-toolchain.toml")
case "$nightly" in nightly-*) ;; *) exit 2;; esac
out=${CARGO_TARGET_DIR:-$root/target}/fuzz-runs
case "$out" in ''|/) exit 2;; esac
mkdir -p "$out"
python3 "$root/scripts/fuzz-seeds.py" "$out"
# FUZZ_TARGETS narrows the run to some targets, for a long run of one, and
# FUZZ_ARGS adds libFuzzer arguments (`-fork=1 -ignore_crashes=1` keeps a long
# run going past its first crash).
for target in ${FUZZ_TARGETS:-qcow2 hv_proto agent_proto agent_records vnet_offload net_frame oci_document archive raspi_stage apple_boot_set apple_agx apple_agx_shaders apple_agx_vdm apple_agx_cdm apple_agx_texture apple_agx_probe_set apple_apfs apple_gpt apple_udif apple_decmpfs}; do
    case "$target" in qcow2|hv_proto|agent_proto|agent_records|vnet_offload|net_frame|oci_document|archive|raspi_stage|apple_boot_set|apple_agx|apple_agx_shaders|apple_agx_vdm|apple_agx_cdm|apple_agx_texture|apple_agx_probe_set|apple_apfs|apple_gpt|apple_udif|apple_decmpfs) ;; *) printf 'unknown fuzz target: %s\n' "$target" >&2; exit 2;; esac
    crate=$root/fuzz
    case "$target" in agent_proto|agent_records) crate=$root/guest/agent-proto/fuzz;; esac
    corpus=$out/$target/corpus
    artifacts=$out/$target/artifacts
    case "$corpus" in ''|/) exit 2;; esac
    mkdir -p "$corpus" "$artifacts"
    if [ -d "$crate/corpus/$target" ]; then
        cp -R "$crate/corpus/$target/." "$corpus/"
    fi
    cargo +"$nightly" fuzz run --fuzz-dir "$crate" --target-dir "$out/build" "$target" "$corpus" -- \
        -max_total_time="$seconds" -timeout=10 -rss_limit_mb=2048 \
        -max_len=1048576 -artifact_prefix="$artifacts/" ${FUZZ_ARGS:-}
done
