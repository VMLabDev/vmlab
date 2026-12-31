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
for target in ${FUZZ_TARGETS:-qcow2 hv_proto agent_proto agent_records vnet_offload net_frame oci_document archive raspi_stage apple_boot_set apple_agx apple_agx_shaders apple_agx_vdm apple_agx_cdm apple_agx_texture apple_agx_probe_set apple_apfs apple_gpt apple_udif apple_aea apple_decmpfs apple_sep apple_wkdm rfb_client record_core ahci ide virtio_blk snapshot_format device_state x11_setup nat_tcp legacy_agent xhci uhci e1000 virtio_gpu worktree_base link client_files remote_console}; do
    case "$target" in qcow2|hv_proto|agent_proto|agent_records|vnet_offload|net_frame|oci_document|archive|raspi_stage|apple_boot_set|apple_agx|apple_agx_shaders|apple_agx_vdm|apple_agx_cdm|apple_agx_texture|apple_agx_probe_set|apple_apfs|apple_gpt|apple_udif|apple_aea|apple_decmpfs|apple_sep|apple_wkdm|rfb_client|record_core|ahci|ide|virtio_blk|snapshot_format|device_state|x11_setup|nat_tcp|legacy_agent|xhci|uhci|e1000|virtio_gpu|worktree_base|link|client_files|remote_console|fuse) ;; *) printf 'unknown fuzz target: %s\n' "$target" >&2; exit 2;; esac
    crate=$root/fuzz
    case "$target" in
        agent_proto|agent_records) crate=$root/guest/agent-proto/fuzz;;
        legacy_agent) crate=$root/guest/agent-legacy/fuzz;;
    esac
    corpus=$out/$target/corpus
    artifacts=$out/$target/artifacts
    case "$corpus" in ''|/) exit 2;; esac
    mkdir -p "$corpus" "$artifacts"
    if [ -d "$crate/corpus/$target" ]; then
        cp -R "$crate/corpus/$target/." "$corpus/"
    fi
    set -- -max_total_time="$seconds" -timeout=10 -rss_limit_mb=2048 \
        -max_len=1048576 -artifact_prefix="$artifacts/" ${FUZZ_ARGS:-}
    # The legacy agent is C: its own loop and parsers with the harness's
    # stub platform, built by clang with libFuzzer and ASan, as cargo-fuzz
    # builds the Rust targets.
    if [ "$target" = legacy_agent ]; then
        src=$root/guest/agent-legacy/src
        mkdir -p "$out/build"
        clang -std=c99 -g -O1 -fsanitize=fuzzer,address \
            -DAGENT_VERSION='"agent-legacy=fuzz"' -I "$src" \
            "$src/json.c" "$src/wire.c" "$src/agent.c" "$crate/fuzz_agent.c" \
            -o "$out/build/legacy_agent"
        "$out/build/legacy_agent" "$corpus" "$@"
        continue
    fi
    if [ "$target" != fuse ]; then
        cargo +"$nightly" fuzz run --fuzz-dir "$crate" --target-dir "$out/build" "$target" "$corpus" -- "$@"
        continue
    fi
    # `fuse` serves a host directory to the input. It runs in a bwrap
    # sandbox: the file system read-only, its shares on a private tmpfs, no
    # network, and the run's own directory (corpus and artifacts) the one
    # host path it may write. It is not in the default list for that reason.
    command -v bwrap >/dev/null || { printf '%s\n' 'fuse needs bwrap' >&2; exit 2; }
    cargo +"$nightly" fuzz build --fuzz-dir "$crate" --target-dir "$out/build" "$target"
    triple=$(rustc +"$nightly" -vV | awk '/^host: / {print $2}')
    binary=$out/build/$triple/release/$target
    run=$out/$target
    bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp \
        --bind "$run" "$run" --unshare-all --die-with-parent --new-session \
        --setenv TMPDIR /tmp --chdir "$run" \
        "$binary" "$corpus" "$@"
done
