# Bounded parser fuzzing

Install cargo-fuzz and the pinned nightly from `ebpf/rust-toolchain.toml`. From the repository root,
run `just fuzz 60` to run every target for 60 seconds each: qcow2, hv-proto,
agent-proto, vnet-offload, net-frame, oci-document and raspi-stage.
On shared targets invoke this recipe through the heavy-run wrapper.
`docs/reviews/fuzz-coverage.md` lists every parser of hostile input and the
target that reaches it, or that none does.

Protocol and registry text seeds are checked in. `scripts/fuzz-seeds.py` generates the
binary ones: qcow2 (empty and snapshot), agent (control and data frame), guest
frames (a DHCP lease, DNS queries, ARP, ICMP and TCP) and vnet records (TSO,
USO and a partial checksum).
Generated corpus entries and crash
artifacts stay in the build directory, not the checkout.

The qcow2 target uses only a temporary image and refuses backing paths.
It exercises image opening, reading and snapshot-table parsing.
The protocol targets exercise decoding and successful-message round trips.

`vnet_offload` is a vnet stream record as the switch reads it from a vmlab-hv
port: the guest's virtio-net header, then checksum completion and GSO
segmentation for a raw port. `net_frame` is a sequence of ethernet frames a
guest NIC sends, through the header views, the DHCP and DNS servers and the L3
rules of the userspace fabric; it leaves the NAT engine out, which would open
host sockets. `oci_document` is one document a registry serves: a manifest or
index, a config blob, a `Www-Authenticate` challenge, a reference.

`raspi_stage` is what the firmware stage of a Raspberry Pi reads from the SD
card at each reset, which the guest can rewrite first: the first byte of an
input chooses a tree, a `config.txt`, an overlay, a kernel, a whole image or
the files of a boot partition, and the board (`raspi/fuzzing.rs` names the
format). The target compiles `hv/crates/vmlab-hv-firmware/src/raspi/` by its
path, which needs only `vmlab-disk`, `flate2` and `thiserror`, not the device
models of the rest of the crate. Its corpus has a seed of each kind and, as
`regress-f<n>-*`, the minimised input of each crash and hang of card #1525;
the test of the same finding in `raspi/fuzzing/tests.rs` checks the refusal,
and `the_corpus_runs_clean` runs every file. Those tests also run the body
for a fixed number of iterations over a seeded mutator, in the merge bar.

The `net_frame` and `oci_document` targets reach private modules of the main
crate, so their bodies are in
`src/fuzzing.rs`, compiled under `--cfg fuzzing` (cargo-fuzz sets it) and in
no other build. `fuzz/` is its own workspace: `Cargo.lock` here started as a
copy of the main one, so that the fuzzed dependencies are the shipped ones,
and the `[patch]` of the main manifest is repeated in `Cargo.toml`. Keep both
in step with the main manifest.

`FUZZ_TARGETS='net_frame' just fuzz 1800` runs some targets only, and
`FUZZ_ARGS` adds libFuzzer arguments: `-fork=1 -ignore_crashes=1` keeps a long
run going past its first crash.

A nonzero exit fails the recipe. Preserve any artifact and turn it into a
regression test before accepting the run.
