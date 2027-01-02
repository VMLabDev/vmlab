# Fuzz coverage of the parsers of hostile input

Card #382, 2026-11-21. Card #11 (T8) added cargo-fuzz targets for qcow2,
hv-proto and agent-proto. This review lists every parser of input that a
guest, a template or disk image, a registry or a network peer controls, in
vmlab, vmlab-hv and the guest agents, marks which have a fuzz target, adds
three targets, and records what their first bounded runs found.

The list was made by reading the code at `next` (8cbcb25c). "Target" is the
cargo-fuzz target that reaches the parser: **yes**, **part** (the target
reaches it but leaves named paths out) or **no**. No parser in the repository
has a proptest, quickcheck or other randomised test.

## 1. Targets

| Code | Target | Crate | Added by | Reaches |
|---|---|---|---|---|
| T1 | `qcow2` | `fuzz/` | #11 | `Qcow2Image::open` read-only, `read_at`, `snapshots` |
| T2 | `hv_proto` | `fuzz/` | #11 | `vmlab_hv_proto::codec` client and server messages, with a round trip |
| T3 | `agent_proto` | `guest/agent-proto/fuzz/` | #11 | `FrameDecoder`, `HostMsg` and `AgentMsg` JSON, frame round trip |
| T4 | `parse` | `hv/crates/vmlab-hv-sail-ir/fuzz/` | earlier | the Sail IR text parser (build-time input, not in `just fuzz`) |
| T5 | `vnet_offload` | `fuzz/` | #382 | `vmlab_hv_proto::net`: `Header::from_metadata`, `validate`, `segments`, `flow_hash` |
| T6 | `net_frame` | `fuzz/` | #382 | the userspace fabric: header views, ICMP builders, `DhcpServer::handle`, `DnsServer::handle`, `RuleSet::eval` and `eval_return` |
| T7 | `oci_document` | `fuzz/` | #382 | `parse_manifest_or_index` and what a pull reads from it, `TemplateConfig::from_json`/`vars`/`into_meta`, `ImageConfig`, `parse_bearer_challenge`, both reference grammars |
| T8 | `raspi_stage` | `fuzz/` | #1525 | the Raspberry Pi firmware stage (`vmlab-hv-firmware/src/raspi/`, compiled by its path): `config.txt` with `include`, the MBR, GPT and FAT readers, the kernel forms, `Tree::parse` and its writer, `dtparam` and `dtoverlay` |
| T9 | `apple_boot_set` | `fuzz/` | #1699, #1704 | the macOS boot set of the Apple M1 machine (`vmlab-hv-firmware/src/apple/`, compiled by its paths): `im4p::parse` and `unwrap`, `lzfse::decode`, `macho::parse` with its file set, `boot_set::kernel_collection_within`, `trust_cache` and `device_tree` with `adt::decode_foreign`, and `trust_cache::modules`, the kernel's reading of the trust cache region |
| T10 | `apple_agx` | `fuzz/` | GZ3 | the M1's GPU firmware model (`vmlab-hv-devices/src/apple/agx/`, reached through the crate) over jobs of the interfaces of 13.5 and 27.3.1: `initdata::read`, the UAT walkers of the kernel and the user contexts, the pipe channels, work queues, commands and microsequences of `queue::Engine`, the flush requests and the event channel, and GZ4's error conversation (the halt and `resume`, `RecoverChannel`, `DestroyContext`) |
| T11 | `apple_apfs` | `fuzz/` | #1714 | an APFS container (`vmlab-hv-firmware/src/apple/apfs/`, called through `vmlab-hv-firmware`): `Container::open` and its checkpoint, the object maps and B-tree walks, `volume::volumes`, path lookup and `read_file`, `check::check`, `seal::compare` |
| T12 | `apple_agx_shaders` | `fuzz/` | GZ6 | the guest's shader programs of the M1's GPU model (`vmlab-hv-devices/src/apple/agx/`, called through the crate, and `vmlab-hv-agx`): `target::usc_list` with its `Uniform`, `Uniform high`, `Shader`, `Preshader` and `Texture` words, `background::background` and `background::end_of_tile` (the code read through the UAT, the uniform buffer, the texture slots, the tile offsets), `program::decode_run` and `translate::translate` in every stage (a texture whose number is in a register among them, G2031, and a call through a register with the conversions of halves by the host, G2210 and G2271), the kernel of GZ14b among them |
| T13 | `apple_agx_vdm` | `fuzz/` | GZ7 | the command stream of the M1's GPU model (`vmlab-hv-devices/src/apple/agx/`, compiled by its paths): `cmdbuf` (the table of the 84 structures of GF11 and `Struct::unpack`), `vdm::walk` with its blocks, links, returns and draws, and `vdm::ppp_record` |
| T14 | `apple_agx_texture` | `fuzz/` | GZ10 | the texture readers of the M1's GPU model (`vmlab-hv-devices/src/apple/agx/`, called through `vmlab-hv-devices`, with `texture_fuzzing.rs` included by path): `texture::decode_texture`, `decode_sampler` and `decode_border`, `miptree::Miptree::new` with `to_host`, `to_guest` and the compression metadata, the ETC2 and EAC decoder of `etc.rs`, the ASTC LDR decoder of `astc.rs`, and the sparse page table of GZ27 (`sparse::Table::new`, `Pages::read`, `assemble` and `residency`) |
| T15 | `apple_agx_cdm` | `fuzz/` | GZ14 | the CDM stream of a compute job in the M1's GPU model (`vmlab-hv-devices/src/apple/agx/`, compiled by its paths): `cdm::walk` with its launches in the three modes, barriers, links and returns, and `cdm::grid` with the indirect words of a launch |
| T16 | `apple_agx_probe_set` | `fuzz/` | GZ24b | the probe's set of a texture at a computed offset in the M1's GPU model (`vmlab-hv-devices/src/apple/agx/`, compiled by its paths): `probe_set::read_set` and `table_keys`, the buffer a probe draw wrote read back as a draw's table |
| T17 | `apple_udif` | `fuzz/` | MC12-u | the UDIF disk image of the restore image's `OS` member (`vmlab-hv-firmware/src/apple/udif.rs`, called through `vmlab-hv-firmware`): `Udif::open` with the trailer, the XML property list, base64 and the block tables, and reads of the disk through zero fill, raw, ignored, zlib and LZFSE chunks |
| T18 | `apple_decmpfs` | `fuzz/` | #2237 | a compressed file of an APFS volume, the firmlink list of the user's system volume and the files of the dyld shared cache in the user's OS cryptex (`vmlab-hv-firmware/src/apple/apfs/write/content.rs`, `lzfse.rs` and `lzbitmap.rs`, compiled by their paths): `content::decompressed` with the decmpfs header, the kinds 1, 3, 7, 11 and 13 in the attribute, the chunk table and the chunks of the kinds 8, 12 and 14 in the resource fork, stored pieces, the LZBITMAP decoder `lzbitmap::decode` (#2793) and the bare LZVN decoder `lzfse::lzvn` |
| T19 | `agent_records` | `guest/agent-proto/fuzz/` | #2326 | File RPC responses with raw payloads, watch records and app records through their streaming `RecordDecoder`s, with a round trip for each complete record |
| T20 | `archive` | `fuzz/` | #2410 | OCI layer survey including whiteouts and hard links, and template unpack into temporary staging |
| T21 | `fuse` | `fuzz/` | #2467 | a session of up to 64 FUSE requests through `Server::handle_message` into `PassthroughFs` over a fresh temporary directory, after an INIT unless the input skips it, each request split over two readable and two writable buffers; the oracle adds that nothing beside the share changes and no reply carries the contents of a file outside it |
| T22 | `rfb_client` | `fuzz/` | #2499 | what a VNC server sends, through `VncClient` over a byte slice (its stream a type parameter, `UnixStream` by default): the handshake, then by the first byte a one-shot `capture` or the stream of `start_stream` and `next_update` with each update fed on into the recorder core as the executor feeds it; the oracle adds that every rectangle lies inside the screen and carries exactly its pixels, every cursor is within 512 a side with its pixels, and a capture is the screen's size |
| T23 | `record_core` | `fuzz/` | #2499 | `record::core::Core` driven by a script of events: connects, disconnects, screen sizes within the sources' limits, rectangles of any size with any number of pixels, native and RFB cursor shapes up to 512 a side with whole or short pixel buffers, pointer states, vmlab's inputs, ticks, with a clock that also steps back; the oracle adds that every frame is the output size, the queue holds at most its limit and a finished recording has a frame |
| T24 | `ahci` | `fuzz/` | #2562 | the AHCI controller (`vmlab-hv-devices/src/ahci/`, compiled by its path with the ATA layer and the device seam `seam.rs`) driven by a script of BAR5 and BAR4 reads and writes, config-space writes, guest-memory writes, resets, snapshot round trips, CD-ROM media changes and late attaches, over a guest-memory image of two touching regions and one past a hole, with a disk, a CD-ROM and a read-only disk in memfds (sizes up to LBA48 and 2^32 CD sectors); commands run on the worker, waited for or racing the script; the oracle adds that no disk request lies outside the disk and that a saved state restores and saves the same again |
| T25 | `ide` | `fuzz/` | #2562 | the PIIX3 IDE function (`vmlab-hv-devices/src/ide/`, with the ATA and ATAPI layer) driven by the same kind of script: task-file and control writes and reads, data-port bursts of words and dwords, bus-master registers and PRD tables, config writes, resets, snapshot round trips and media changes, a disk, a CD-ROM, a read-only disk and an empty CD-ROM; the same oracle |
| T26 | `virtio_blk` | `fuzz/` | #2562 | the virtio-blk device (`vmlab-hv-devices/src/virtio/block.rs`, with the shared ring helpers `virtio/ring.rs`) driven by what its transport hands it: features, configuration reads and writes, queue setup and activation checked as `virtio/pci.rs` checks them, kicks, resets, snapshot round trips and, with the worker's queue wake, its own kicks; descriptor chains, indirect tables, request headers and discard ranges are the guest memory the script writes; the disk hands reads over buffered, as a file (`read_file`, the `preadv` path) or sparse; the same oracle |
| T27 | `snapshot_format` | `fuzz/` | #2594 | the vmstate stream (`vmlab-hv-vmm/src/snapshot/format.rs`, compiled by its path): `read_header`, `read_section`, `validate_ram_regions` and `decode_ram_regions`, through the slice `Reader` and the `StreamReader` with reads that fail from an offset; the input a whole stream, patches to a made-up one, or the RAM part after its sections; the oracle adds that both readers agree, a stream that validates decodes, every run written lies inside a region the stream names, no more bytes are written than the stream holds, and a decoded state encodes into a stream that decodes to the same header, sections, regions and RAM |
| T28 | `device_state` | `fuzz/` | #2594 | `restore_state` of the x86 device models (`vmlab-hv-devices`, compiled by their paths): the CPU inventory, HPET, ISA DMA and PIT, LPC, i8042, RTC, SMBus, Apple SMC, 16550 UART, floppy, NVMe, AHCI, IDE and virtio-blk on an active queue; a section as it is or as patches to what the model saves, then a script of register and configuration accesses, guest-memory writes, time, resets, round trips and further sections into the model that has run, over the guest-memory image of `storage_fuzzing.rs`; the oracle adds that a state the model accepts saves, restores and saves the same again |
| T29 | `x11_setup` | `fuzz/` | #2612 | what a guest X client writes on a shared app's connection (`src/appshare/x11.rs`): `read_setup` over the bytes, the cookie check and `rewrite_setup` with the session cookie the client presented or another, with a host cookie or none; and over the same bytes the Xauthority reader with `pick_cookie` for a local, a loopback and a remote display, and `parse_display`; the oracle adds that the reader takes exactly the padded prefix, a rewritten setup reads back as the same client with the host cookie, and a refusal is a well-formed `Failed` reply |
| T30 | `nat_tcp` | `fuzz/` | #2612 | the guest TCP state machine of the NAT engine through `NatEngine::handle_frame`, with no host socket: the engine's new `Connector` seam hands each guest-opened flow one end of an in-memory pipe (of 1 B to 64 KiB, or a refused or a hanging connect), and tokio's paused clock runs only when the script moves it; a script of guest SYNs with MSS or raw options, segments of any flags near the flow's sequence numbers or anywhere, raw TCP frames, host-side reads, writes, shutdowns and closes, active opens toward the guest (`open_tcp_to_guest`) and time up to past the idle reset, over four guest-opened flows (one of which may name a refused destination) and two engine-opened ones; the oracle adds that every emitted frame is IPv4 and TCP with valid checksums, every byte delivered to the guest is the host side's byte at that sequence number and one it wrote, and every byte the host side reads is the guest's next byte |
| T31 | `legacy_agent` | `guest/agent-legacy/fuzz/` | #2612 | the legacy C agent's own loop, `agent_run` in `agent.c`, over what a host sends down its port (one read hands over 1 to 256 bytes, so frames arrive split everywhere): the frame decoder with its restart scan (`wire.c`), the JSON reader (`json.c`) and every control message, on a stub platform whose child process prints, takes stdin and exits; a libFuzzer harness in C (`fuzz_agent.c`) built by clang with `-fsanitize=fuzzer,address`; the oracle adds that every frame the agent writes decodes within the protocol's cap, every control message parses as a JSON object with an `event`, a clock set is a civil time, and no session's process is used after it is freed or outlives the loop |
| T32 | `xhci` | `fuzz/` | #2638 | the xHCI controller (`vmlab-hv-devices/src/usb/xhci.rs`, through the crate) with emulated devices only, the tablet on port 5 and a keyboard or a hub with a keyboard and a tablet on port 6, driven by a script of BAR0 reads and writes of any width, doorbells, config-space writes, guest-memory writes (the command ring, the contexts, the transfer rings and the event ring segment table), polls, pointer and key input, resets, snapshot round trips and late attaches and detaches; the oracle adds that a saved state restores and the restored controller saves |
| T33 | `uhci` | `fuzz/` | #2638 | the PIIX3 UHCI (`vmlab-hv-devices/src/usb/uhci.rs`, through the crate) with the full-speed tablet on port 1 and a keyboard or a hub on port 2, driven by the same kind of script: I/O reads and writes of every width, config writes, guest-memory writes (the frame list, queue heads and TD chains), running time of up to 128 frames a call, pointer input, resets and snapshot round trips; the same oracle as T32 |
| T34 | `e1000` | `fuzz/` | #2638 | the 82540EM (`vmlab-hv-devices/src/nic/e1000/`, through the crate): MMIO and I/O-window reads and writes, config writes, guest-memory writes (legacy, context and data transmit descriptors with checksum offload and TCP segmentation, receive descriptors and buffers), frames of up to 16 KiB from the switch into the receive path, the link's timers at any time, the carrier, ring tails, resets and snapshot round trips, with the frames it sends taken off its link; the oracle adds that a saved state restores and saves the same bytes |
| T35 | `virtio_gpu` | `fuzz/` | #2638 | the virtio-gpu device in its 2D mode (`vmlab-hv-devices/src/virtio/gpu/`, through the crate, no renderer) driven by what its transport hands it: features, configuration reads and writes, queue setup and activation checked as `virtio/pci.rs` checks them, kicks, resets, guest-memory writes and whole commands on the control queue (resources, backing lists, scanouts, transfers, flushes, EDID, the cursor queue), the console's reads of the frame and the cursor, size requests, and with or without a display sink and its frame thread; the oracle adds that a saved state restores into the device and into a fresh one, which then save the same bytes when no sink is set |
| T36 | `worktree_base` | `fuzz/` | #2687 | a worktree base archive's `base.json` and `digests.json` (`src/freeze/base/`): `BaseManifest::parse` with its length bound, the format gate (K1) and the rules of every name that becomes a path and every string that reaches a message, `Digests::parse` with its path rules, and the checks K1 to K7 (`check::check`); the oracle adds that both files write out and read back the same, a manifest is accepted against the facts it describes and refused by K3 by a lab that declares nothing, and an input that does not parse is refused by K1 alone |
| T37 | `apple_sep` | `fuzz/` | #3044 | a key store request of the Apple M1's SEP (`vmlab-hv-devices/src/apple/sep/key_store.rs`, compiled by its path): `read` with the size of the message against the guest's buffer, and `Request::parse` with the part of the commands that have one; the oracle adds that no access lies outside the buffer. Since #3678 also a sequence of requests of the user's key bags (`key_bags.rs`, the same way), which must not unlock a bag without its password, and since #3704 must not wrap or unwrap a key of a class that needs the password while the bag is locked. Since #3694 also the user's `sep_session` file (`vmlab_hv_proto::sep_session`, `SepSession::parse`): a file that is taken keeps the limits, has a locked state and reads back the same, and the answer made from one never calls a locked bag unlocked. Since #3859 also a sequence of requests about the passwords of users (`key_bags/verifiers.rs`): a verifier says yes only for the password of its own user, a changed or replaced block is refused, and a token opens only with its own verifier |
| T38 | `apple_aea` | `fuzz/` | #3259 | an Apple Encrypted Archive, the form of the encrypted images of the macOS 27.3.1 restore image (`vmlab-hv-firmware/src/apple/aea.rs`, through the crate): `fields`, `Aea::open` with the prologue, the root header, the cluster headers and the padding, and reads through stored, LZFSE, LZVN, LZBITMAP and zlib segments; the input a whole archive, patches to a sealed one, or patches to its headers and segments before it is sealed, so that they are authentic |
| T39 | `apple_wkdm` | `fuzz/` | #3485 | Apple M1 `wkdmd` reads one bitstream (`vmlab-hv-tcg-aarch64/src/wkdm.rs`, compiled by path). Each group starts with four two-bit tags followed by their values. The first fuzz byte modulo three selects how to use the remaining bytes. Mode 0 expands them directly, mode 1 compresses a page and checks the round trip if it fits, and mode 2 patches a compressed test page before expansion. Each patch gives a little-endian 16-bit offset modulo the page size and one replacement byte. |
| T40 | `link` | `fuzz/` | #3612 | what the other side of a server mode connection sends (`server/link/`, reached through `vmlab::fuzzing`): by the first byte a server or a client (`Decoder`, `Mux::handle`) against forged frames and plain bytes, between the steps of the program at this end (open, accept, refuse, read, write, finish, reset, release, time), two correct ends over a wire that cuts the bytes anywhere, or `Hello::parse`, both messages of the pairing, the greeting, the answer byte and `PublicKey::from_der`; the oracle adds that the bounds on channels, windows, their store and waiting answers hold after each step, that what goes out is correct frames, and for two correct ends that no side finds a broken rule, every byte arrives in order, what was ended is complete and no channel is left over |
| T41 | `client_files` | `fuzz/` | #3617 | what a server sends on a `files` channel to the file server of a client (`src/client_files/`, reached through `vmlab::fuzzing`): by the first byte `Request::decode`, `Answer::decode`, `Note::decode` (a message about a change), or a script of requests against a lab on the disk (open, read, write, make, link, rename, remove, change, seek), with paths into the list, beside it, through links and into the folders of vmlab; the oracle adds that a decoded message writes out the same bytes, that no answer has content of a hidden file, and that every read-only, hidden and outside file is unchanged at the end |
| T42 | `remote_console` | `fuzz/` | #3623 | the messages of a console on a server (`src/remote_console/`, reached through `vmlab::fuzzing`): by the first byte the pictures of a server (`Receiver::take`: the size, blocks with zstd, the end), one message of the channels `picture`, `input`, `clipboard`, `sound` and `microphone` (`FromClient::decode`, `FromServer::decode`, `decode_input`, `decode_state`, `Clip::decode`, `decode_sound`), or two correct ends with pictures painted from the input; the oracle adds that a picture has the size that was announced and no changed area outside of it, that a decoded message gives the same message again, and that both ends have the same pixels after each picture |

`just fuzz <seconds>` runs T1, T2, T3, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31, T32, T33, T34, T35, T36, T37, T38, T39, T40, T41 and T42. The
bodies of T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18 and T38 are `raspi::fuzzing::one`, `apple::fuzzing::one`,
`agx::fuzzing::one`, `apple::apfs::fuzzing::one`, `agx::fuzzing::shaders`, `agx::vdm_fuzzing::one`, `agx::texture_fuzzing::one`, `agx::cdm_fuzzing::one`, `agx::probe_set_fuzzing::one`, `apple::udif::fuzzing::one`, `apple::apfs::write::decmpfs_fuzzing::one` and `apple::aea::fuzzing::one`, which the tests
of `vmlab-hv-firmware` (T8, T9, T11, T17, T18, T38) and `vmlab-hv-devices` (T10, T12, T13, T14, T15, T16) also run for a fixed number of iterations over a
seeded mutator, so the merge bar fuzzes them. T21 is not in the default
list: it serves a host directory, so `scripts/fuzz.sh` runs it only inside a
bwrap sandbox (the file system read-only, the shares on a private tmpfs, no
network, the run's own corpus and artifact directory the one writable host
path), with `FUZZ_TARGETS=fuse`. Its body is `virtio::fs::fuzzing::one`, which
the tests of `vmlab-hv-devices` run over a seeded mutator too. T6 and T7 reach private
modules of the main crate through `vmlab::fuzzing` (`src/fuzzing.rs`), as do T22
and T23, which is
compiled under `--cfg fuzzing` only.

T24, T25 and T26 share one harness, `storage_fuzzing.rs` of
`vmlab-hv-devices` (the input read as a script, the guest-memory image, the
memfd disk). Their bodies are `ahci::fuzzing::one`, `ide::fuzzing::one` and
`virtio::block_fuzzing::one`, which the tests of `vmlab-hv-devices` run over
a seeded mutator from a seed command each, so the merge bar fuzzes them too.
The device seam of that crate moved out of `lib.rs` into `seam.rs`, and the
ring helpers of `virtio.rs` into `virtio/ring.rs`, so that a target compiles
a model by its path without the modules that link virglrenderer.

T27's body is `snapshot::format::fuzzing::one` (`vmlab-hv-vmm`), and T28's
`state_fuzzing::one` (`vmlab-hv-devices`), which builds each model as the
machine builder does and reuses the guest-memory image and the memory disk
of `storage_fuzzing.rs`. The tests of both crates run them over a seeded
mutator, so the merge bar fuzzes them too. Neither needs a corpus: their
patch modes start from a state the decoder or the model accepts.

T29's body is `appshare::x11::fuzzing::one` and T30's `net::nat::fuzzing::one`,
both reached through `vmlab::fuzzing`; the tests of the main crate run each
over a few scripts, so the merge bar builds them. T30 needs tokio's
`test-util` feature for the paused clock, which `fuzz/Cargo.toml` turns on.
It feeds no UDP or ICMP frame: those paths still open host sockets or run
`ping`. The engine's ISN is random, so an input that depends on where the
sequence number wraps does not replay exactly. T31 is C: `scripts/fuzz.sh`
builds it with clang, and the conformance tests
(`src/labd/legacy_agent_tests.rs`) build it with the host's `cc` and
`-DFUZZ_STANDALONE`, a `main` that runs each of its checked-in seeds
(`guest/agent-legacy/fuzz/corpus/legacy_agent/`) once.

T32 to T35 (#2638) use the harness of `storage_fuzzing.rs` (the input read
as a script, the guest-memory image). Their bodies are `usb::fuzzing::xhci`,
`usb::fuzzing::uhci`, `nic::e1000::fuzzing::one` and
`virtio::gpu::fuzzing::one`, compiled under `cfg(any(test, fuzzing))`, which
the tests of `vmlab-hv-devices` run over a seeded mutator from a seed each,
so the merge bar fuzzes them too. Unlike T24 to T28 they are not compiled by
their paths: the fuzz crate depends on `vmlab-hv-devices` itself, which it
already links through `vmlab` and `vmlab-hv-firmware`, because the
virtio-gpu module cannot be built apart from its renderer. The USB oracle
does not compare the bytes of two saves: the HID devices and the xHCI's
interval counters save the time that has passed. `scripts/fuzz-seeds.py`
writes the same seeds as the tests.

T36's body is `freeze::base::fuzzing::one` (#2687), reached through
`vmlab::fuzzing` and compiled under `cfg(any(test, fuzzing))`. The test
`the_fuzz_body_holds_on_its_seeds` of the main crate runs it over the
checked-in seeds of `fuzz/corpus/worktree_base/`, so the merge bar builds it.

T37's body is `sep::fuzzing::one`, `key_bags` and `session_file` (#3044, #3678, #3694), which a test of `vmlab-hv-devices`
runs over a seeded mutator too. It needs no corpus.

T39's body is `wkdm::fuzzing::one` (#3485), which a test of
`vmlab-hv-tcg-aarch64` runs over seeded inputs too. It needs no corpus.

T40's body is `vmlab_link::fuzzing::one` (#3612), compiled under
`cfg(any(test, fuzzing))`. A test of `vmlab-link` runs it over a seeded
mutator, so the merge bar fuzzes it too. The body found three faults before the
code was merged. A server that takes a channel and lets go of it at once sends
`RESET` without `ACCEPT`, which the client took for a broken rule. A client that
gave up an open before it was sent put its opens out of order. A channel that
ended with the connection did not give its window back. `scripts/fuzz-seeds.py` writes one seed for each way.

T41's body is `client_files::fuzzing::one` (#3617). A test of `vmlab` runs it
over a seeded mutator too. A script works on a lab in a temporary folder and
picks its paths from a list of names, because the file server works on the real
disk and the input must not choose a path there. `scripts/fuzz-seeds.py` writes
one seed for each way.
The security review of the files of the client (#3666) ran it for 65 minutes in
three processes: 22.6 million inputs, 9,822 edges, no finding.
T42's body is `remote_console::fuzzing::one` (#3623). A test of `vmlab` runs it
over a seeded mutator too, and `scripts/fuzz-seeds.py` writes a seed for each way.
The security review of the connection (#3615) ran T40 for 65 minutes in three
processes: 7.3 million inputs, 2,074 edges, no finding.

## 2. The list

### 2.1 vmlab-hv: input from the guest through a device

The split virtqueue itself is walked by the external `virtio-queue` crate,
MMIO instructions are decoded by KVM, and bzImage loading is the external
`linux-loader`. The list has the in-tree code only.

| Code | Parser | Entry | Input from | Target |
|---|---|---|---|---|
| P1 | virtio-fs FUSE server and passthrough backend | `virtio/fs/fuse/server/sync_io.rs:31` `handle_message`, `virtio/fs/passthrough.rs` | guest, every byte, acts on the host file system | **yes, T21**: not DAX (SETUPMAPPING answers ENOSYS in-process), not the vhost-user worker, not `save_state`/`restore_state` |
| P2 | virtio-blk descriptor chains, indirect tables, request header, discard ranges | `virtio/block.rs:297`, `:494`, `:556`, `:725` | guest | **yes, T26** |
| P3 | virtio-net TX, control queue | `virtio/net.rs:1157`, `:1204`, `:1564` | guest | part: T5 reaches the header decode and the offload completion, not the queue code |
| P4 | virtio-net RX from the switch socket, RX checksum parse | `virtio/net.rs:804`, `:1038`, `virtio/net/checksum.rs:117` | other guests, through the switch | no |
| P5 | vnet stream record: virtio-net header, GSO and checksum completion | `vmlab-hv-proto/src/net.rs:43`, `:86`, `:124`, `:136`, `:343` | guest (TX header), other guests (RX) | **yes, T5** |
| P6 | virtio-gpu 2D commands, backing lists | `virtio/gpu/mod.rs:804`, `:1088`, `:1159` | guest | **yes, T35**: the 2D mode only, not the renderer's 3D, blob and present-copy commands |
| P7 | virtio-gpu 3D command stream (handed to virglrenderer) | `virtio/gpu/renderer.rs:456`, `:1098` | guest | no |
| P8 | virtio-snd control and PCM messages | `virtio/sound/mod.rs:254`, `:472`, `:611`, `:751` | guest | no |
| P9 | virtio-console TX and control | `virtio/console.rs:562`, `:680`, `:746` | guest | no |
| P10 | virtio-pci transport, legacy transitional I/O | `virtio/pci.rs:711`, `:1029`, `virtio/transitional.rs` | guest MMIO and PIO | no |
| P11 | AHCI command headers, FIS, PRDT | `ahci/mod.rs:350`, `:562`, `:628` | guest | **yes, T24** |
| P12 | IDE task file, BMDMA PRD walk; ATA and ATAPI packets | `ide/mod.rs:328`, `:499`, `:897`, `ata/mod.rs:61`, `ata/atapi.rs:128` | guest | **yes, T25** |
| P13 | floppy controller commands | `floppy/mod.rs:312`, `:415`, `:796` | guest PIO | no |
| P14 | xHCI TRBs, input contexts, event ring segments | `usb/xhci.rs:388`, `:616`, `:716`, `:847`, `usb/ring.rs:71` | guest memory | **yes, T32** |
| P15 | UHCI frame list, QH and TD chains | `usb/uhci.rs:376`, `:396`, `:428` | guest memory | **yes, T33** |
| P16 | USB setup packets: keyboard, tablet, host passthrough | `usb/keyboard.rs:149`, `usb/tablet.rs:176`, `usb/host/mod.rs:350` | guest | no |
| P17 | HDA CORB verbs, buffer descriptor lists | `hda/mod.rs:297`, `:501`, `hda/codec.rs:31` | guest | no |
| P18 | e1000 TX descriptors and TSO, RX | `nic/e1000/mod.rs:684`, `:734`, `:1205`, `:944` | guest (TX), other guests (RX) | **yes, T34** |
| P19 | PCnet init block, descriptors | `nic/pcnet/mod.rs:344`, `:501`, `:565`, `:687` | guest, other guests | no |
| P20 | TPM TIS FIFO, swtpm response length | `tpm/mod.rs:135`, `:317`, `tpm/backend.rs:112` | guest, the swtpm socket | no |
| P21 | pflash CFI commands | `pflash/mod.rs:78`, `:229` | guest MMIO | no |
| P22 | Cirrus blitter, standard VGA and Bochs registers | `display/cirrus/mod.rs:330`, `display/cirrus/blit.rs:109`, `display/mod.rs:350` | guest | no |
| P23 | fw_cfg DMA descriptor, the SMM negotiation wrapper | `vmlab-hv-firmware/src/fw_cfg.rs:221`, `vmlab-hv-vmm/src/smm/fwcfg.rs:167` | guest | no |
| P24 | shared-memory display header (vdisplay) | `vdisplay.rs:215`, `:287` | guest | no |
| P25 | Apple SMC, UART registers, vfio config writes | `applesmc.rs:83`, `serial.rs:336`, `vfio.rs:303` | guest | no |

Paths without a crate name are under `hv/crates/vmlab-hv-devices/src/`.

### 2.2 vmlab-hv: input from a disk image, a snapshot or a socket peer

| Code | Parser | Entry | Input from | Target |
|---|---|---|---|---|
| P26 | qcow2 header, L1/L2, refcounts, snapshot table | `vmlab-disk/src/qcow2/mod.rs:203`, `qcow2/snapshot.rs:136` | template, disk image | part, T1: not the read-write open with `recovery.rs:12`, writes, refcount allocation, snapshot apply and delete, `read_vmstate`, backing chains |
| P27 | raw and format probe, `info`, `convert`, `commit` | `vmlab-disk/src/raw.rs:17`, `qcow2/mod.rs:1497`, `ops.rs:158` | template, disk image | no |
| P28 | vmstate: header, sections, RAM regions, FPU, XSAVE, MSRs, LAPIC, each device's `restore_state` | `vmlab-hv-vmm/src/snapshot/format.rs` `read_header`, `read_section`, `decode_ram_regions`, `snapshot.rs` `decode_fpu`, `decode_msrs`, `decode_lapic`, `snapshot/cpu.rs` `restore_xsave` | the vmstate area of a qcow2, so a template | part, T27 and T28: the stream and the `restore_state` of the x86 models listed for T28; the CPU state readers and other device models remain uncovered |
| P29 | control protocol, machine description | `vmlab-hv-proto/src/codec.rs:51`, `fd.rs:103`, `machine.rs` | a control socket client | yes, T2 (the fd-passing reader shares the decoder) |
| P30 | native display protocol | `vmlab-hv-display/src/protocol.rs:287`, `transport.rs:72`, `core.rs:454` | a display socket client | no |
| P31 | RFB client messages | `vmlab-hv-display/src/rfb.rs:80`, `:121` | a display socket client | no |
| P32 | gdb remote protocol (external `gdbstub`) | `vmlab-hv-proto/src/gdb.rs:60` | a TCP peer, when debugging is on | no |
| P33 | Sail IR | `vmlab-hv-sail-ir/src/lib.rs:712` | build-time model | yes, T4 |
| P72 | Raspberry Pi firmware stage: `config.txt`, MBR, GPT and FAT, the kernel image, the device tree, overlays and parameters | `vmlab-hv-firmware/src/raspi/mod.rs` `prepare` | the SD card, which the guest writes before a reset | **yes, T8** |
| P80 | the M1 GPU model: the USC word lists of a fragment job's background and end-of-tile programs, their code (straight code of the AGX table) and uniform words, translated to SPIR-V (for the fragment, compute and, since GZ7b, vertex stages) | `vmlab-hv-devices/src/apple/agx/background.rs` `background`, `end_of_tile`; `vmlab-hv-agx/src/program.rs` `decode_run`, `translate/mod.rs` `translate` | guest memory that the guest's Mesa writes, through the UAT | **yes, T12** |
| P81 | the M1 GPU model: a vertex job's VDM control stream, its PPP records, links and index lists, read with the table of the 84 structures of the command stream | `vmlab-hv-devices/src/apple/agx/vdm.rs` `walk`, `ppp_record`; `cmdbuf.rs` `Struct::unpack` | guest memory that the guest's Mesa writes, through the UAT | **yes, T13** |
| P82 | the M1 GPU model: the texture, sampler and border descriptors a USC word list names, the layout of the image (linear, GPU-tiled, twiddled, mipmaps, layers, compression metadata) and its conversion, and the ETC2 and EAC blocks decoded on the host CPU | `vmlab-hv-devices/src/apple/agx/texture.rs` `decode_texture`, `decode_sampler`, `decode_border`; `miptree.rs` `Miptree::new`, `to_host`, `to_guest`; `etc.rs` `decode_block` | guest memory that the guest's Mesa writes, through the UAT | **yes, T14** |
| P83 | the M1 GPU model: a compute job's CDM control stream, its launches in the three modes, links and returns, and the indirect words of a launch, read with the table of the command stream | `vmlab-hv-devices/src/apple/agx/cdm.rs` `walk`, `grid` | guest memory that the guest's Mesa writes, through the UAT | **yes, T15** |
| P84 | the M1 GPU model: the probe's set of a draw with a texture at a computed offset, 8,192 64-bit keys and a lost count that the guest's program writes, read back as the sorted keys of the draw's table | `vmlab-hv-devices/src/apple/agx/probe_set.rs` `read_set` | a host buffer the guest's translated program writes | **yes, T16** |
| P87 | the M1's SEP: the key store's requests in the buffer that the guest set up, their size, the size word of a part, and the fields and the block of a key bag | `vmlab-hv-devices/src/apple/sep/key_store.rs` `read`, `Request::parse`; `key_bags.rs` `KeyBags::run` | guest memory, through the SEP's DART | **yes, T37** |
| P88 | the M1's page compression: the compressed page of `wkdmd` | `vmlab-hv-tcg-aarch64/src/wkdm.rs` `Expander::go_on`, `expand` | guest memory | **yes, T39** |

### 2.3 vmlab: frames a guest sends into the userspace fabric

| Code | Parser | Entry | Target |
|---|---|---|---|
| P34 | Ethernet, ARP, IPv4, UDP, TCP, ICMP views and ICMP reply builders | `src/net/frame.rs:109` to `:681` | **yes, T6** |
| P35 | DHCP server, BOOTP options | `src/net/dhcp.rs:148`, `:465` | **yes, T6** |
| P36 | DNS server, query names | `src/net/dns.rs:423`, `:539` | **yes, T6** |
| P37 | L3 rules: block, redirect, return path, block replies | `src/net/rules.rs:275`, `:327`, `:457`, `:520` | **yes, T6** |
| P38 | vnet stream framing on a switch port | `src/net/framing.rs:72`, `:126` | part, T5: the record body, not the async length-prefix reader |
| P39 | NAT engine: guest TCP state machine, MSS option, UDP flows, ICMP | `src/net/nat/mod.rs:194`, `nat/vtcp.rs:103`, `:128`, `:488`, `:613` | **part, T30**: the TCP state machine and the MSS option; not UDP flows and ICMP, which open host sockets or run `ping` |
| P40 | router between segments, TTL, ICMP errors | `src/net/router.rs:198`, `:297`, `:324` | no |
| P41 | switch ingress, MAC learning; gateway ARP and IPv4 dispatch | `src/net/switch.rs:440`, `src/net/gateway.rs:374` | no |
| P42 | eBPF fast path classifier (shared logic crate) | `ebpf/fastpath-logic/src/lib.rs:80`, `:192`, `:240` | no |

### 2.4 vmlab: what a guest sends over the agent channel and the display

| Code | Parser | Entry | Target |
|---|---|---|---|
| P43 | agent frames and control messages | `guest/agent-proto` `FrameDecoder`, `src/labd/vm_agent.rs:2358` | yes, T3 |
| P44 | records inside agent channels: file RPC responses, watch records, app records | `guest/agent-proto/src/fileops.rs:369`, `watch.rs:153`, `app.rs:241` | **yes, T19** |
| P45 | guest-reported paths of the workspace syncer | `src/labd/workspace/ignore.rs:441`, `scan.rs:388`, `apply.rs:73` | no |
| P46 | boot identity, playbook reports (guest `exec` output) | `src/labd/boot_id.rs:99`, `:110`, `:127`, `src/labd/playbook.rs:319` | no |
| P47 | container init events | `src/labd/container_ctl.rs:82`, `:177`, `guest/cinit-proto` | no |
| P48 | X11 connection setup of a shared app | `src/appshare/x11.rs:322`, `:476` | **yes, T29** |
| P49 | RDP credentials reply | none (RDP RemoteApp was removed in AC12) | no |
| P50 | RFB server messages (QEMU relays guest pixels, cursor, clipboard) | `src/vnc.rs:89`, `:224`, `:267`, `:425` | **yes, T22** |
| P51 | recorder core: rectangles and cursor shapes | `src/record/core.rs:251`, `:288`, `:295` | **yes, T22 and T23** |
| P52 | native frames and sound as vmlab consumes them | `src/hvdisplay.rs:77`, `:326` | no (the message decode is P30) |
| P53 | QMP replies and events | none: the QMP client is removed (phase 3d C16) | no |

### 2.4a vmlab: what the other side of a server mode connection sends

Unfinished, and in no release (PRD §23). The TLS below it is `rustls`, an
external crate.

| Code | Parser | Entry | Target |
|---|---|---|---|
| P89 | greeting, answer byte, hello, both messages of the pairing, frames and the channel state machine | `server/link/src/hello.rs` `Hello::parse`, `server/link/src/pairing.rs` `PairingMessage::parse` and `PairingAnswer::parse`, `server/link/src/frame.rs` `Decoder::next_frame`, `server/link/src/mux.rs` `Mux::handle` | **yes, T40** |
| P90 | the packets between the port service and the accounts of the server: JSON of at most 4 KiB | `server/link/src/accounts.rs` `decode` into `Request` and `FromService` | no (serde derives only; the caller is a local account that an administrator allowed, or the service) |
| P91 | the messages of a `command` channel: the request of a paired client, and the answers of a server to the client | `src/remote_command.rs` `serve` (JSON into `Request`, then `Request::check`), `Sent::decode`, `Answer::decode`, and `Shown`, which lets only colours of the output through to a terminal | no (serde derives and one byte for the kind; the frames of P89 limit the length; unit tests cut the output at every byte) |
| P92 | the messages of the `files` and `changes` channels: the requests of a server for files of the client, the answers, and what the client tells about changes | `src/client_files/message.rs` `Request::decode`, `Answer::decode` and `Note::decode`, `server.rs` `FileServer::answer` | **yes, T41** |
| P93 | the messages of the `picture`, `input`, `clipboard`, `sound` and `microphone` channels: the blocks of a server for the picture of the client, the cursor, the keys and the pointer of a client, and the sound in both directions | `src/remote_console/message.rs` `FromServer::decode`, `Unpacker::unpack`, `decode_state`, `FromClient::decode`, `decode_input`, `Clip::decode` and `decode_sound`, `picture.rs` `Receiver::take` | **yes, T42** |

### 2.5 vmlab: what a registry, a template or an image supplies

| Code | Parser | Entry | Target |
|---|---|---|---|
| P54 | manifest and index, variant annotations | `src/oci/manifest.rs:342`, `:373`, `:487`, `:519` | **yes, T7** |
| P55 | template config blob, packed VARS | `src/oci/config_blob.rs:215`, `:276`, `:295` | **yes, T7** |
| P56 | container image config | `src/oci/image/model.rs:31` | **yes, T7** |
| P57 | `Www-Authenticate` challenge | `src/oci/auth.rs:239` | **yes, T7** |
| P58 | references (template and image) | `src/oci/reference.rs:29`, `src/oci/image/reference.rs:58` | **yes, T7** (local input mostly) |
| P59 | token, tag list and catalog JSON, `Link` header | `src/oci/client.rs:1530`, `:1747`, `:1799`, `:1816` | no |
| P60 | catalog providers: Docker Hub and GitHub JSON, the GitHub packages page | `src/oci/catalog.rs:145`, `:261`, `:319`, `:381` | no |
| P61 | layer flatten: tar in gzip or zstd, whiteouts, path normalising | `src/oci/image/flatten.rs` survey | **yes, T20** (survey only) |
| P62 | chunk assembly (zstd, capped window) | `src/oci/chunking.rs:167` | no |
| P63 | template archive unpack (tar in zstd) | `src/template/store.rs` `unpack_template` | **yes, T20** |
| P64 | template metadata WCL, also the round trip of registry strings through `to_wcl` | `src/template/meta.rs:338`, `:424` | no |
| P65 | backing file of a qcow2 header, `qemu-img info` JSON | `src/template/store.rs:837`, `src/template/qimg.rs:358` | no |
| P66 | version pins against registry tags | `src/template/store.rs:1040`, `:1088`, `:1118` | no |
| P67 | image `/etc/passwd` and `/etc/group` in the guest init | `guest/cinit/src/users.rs:25`, `:45`, `:62` | no |
| P85 | worktree base manifest and digests list (#2300), the file another machine wrote | `src/freeze/base/mod.rs` `BaseManifest::parse`, `Digests::parse`, `check.rs` `check` | **yes, T36** |
| P86 | worktree base archive unpack (tar in zstd), its staged qcow2 headers and `state.json` records (#2690) | `src/freeze/base/unpack.rs` `read_manifest`, `unpack`, `check_staged` | no (its two JSON files are P85) |

### 2.6 Guest agents: input from the host channel

The host is the trusted side here. The parsers are listed because two of them
are in C and HolyC.

| Code | Parser | Entry | Target |
|---|---|---|---|
| P68 | Rust agent: frames, `HostMsg`, file RPC requests, watch requests, clipboard helper | `guest/agent/src/main.rs:211`, `mux.rs:510`, `fileops.rs`, `watch/mod.rs:122`, `clipboard.rs:194` | part, T3 covers frames and `HostMsg`, T19 covers watch records |
| P69 | cinit: control commands, kernel command line, container spec | `guest/cinit/src/ctl.rs:230`, `cmdline.rs:22` | no |
| P70 | legacy C agent: wire decoder and JSON parser | `guest/agent-legacy/src/wire.c:40`, `:73`, `json.c:149`, `:240`, `:303` | **yes, T31** |
| P71 | TempleOS agent: frame reader and JSON parser in HolyC | `guest/agent-templeos/VmlabAgt.HC:73`, `:222` | no, and no native way to fuzz it |

### 2.7 Local input, lower hostility

Listed so the list is complete. None has a target.

| Code | Parser | Entry | Input from |
|---|---|---|---|
| P72 | daemon wire protocol | `src/proto/server.rs:134`, `:207`, `src/proto/vocab.rs:141` | a local socket client, same user |
| P73 | lab file, template file, host config, profiles (WCL) | `src/config/mod.rs:137`, `:223`, `src/config/host.rs:214`, `src/profiles/mod.rs:176` | the user's own files; a cloned repository's lab file is the hostile case |
| P74 | Jarrah lexer, parser and compiler | the crate `jarrah-compiler` at the revision that `Cargo.toml` pins | the user's scripts; a template's first-boot script runs only when trusted |
| P75 | USB sysfs scan, selectors | `src/usb/mod.rs:163`, `:195`, `:265` | a physical USB device's strings |
| P76 | fast-path helper requests | `src/net/fastpath/helper/proto.rs:198` | the unprivileged daemon, to the privileged helper |
| P77 | `.git` files, `worktree.json`, ports record | `src/freeze/mod.rs:74`, `src/instance.rs:100`, `src/freeze/ports.rs:246` | the checkout |
| P78 | sync ledger, ignore files | `src/labd/workspace/ledger.rs:255`, `ignore.rs:157` | host files; an ignore file can come from the guest by sync |
| P79 | Xauthority, smbd log | `src/appshare/x11.rs:95`, `src/smb/server.rs:308` | host files |
| P92 | the pipeline list of an `agx` guest (`shader-list` of the data directory) | `hv/crates/vmlab-hv-devices/src/apple/agx/shader_list.rs` `Entry::parse` | the user's own files, mode 600. They hold programs of the guest, whose decoder and translator T12 covers |

## 3. The choice of three

Ranked by how hostile the input is, the parsers with no target were, at the
start of this card:

1. P1, the FUSE server with its passthrough backend.
2. P2, P6 and P11 to P15: the device models that walk guest memory.
3. P5, P34 to P37: what a guest NIC sends, on both sides of the switch socket.
4. P44, the records inside the agent channels.
5. P54 to P57, P61: what a registry serves.
6. P28, the vmstate a template can carry.

The three targets of this card are T5 (P5), T6 (P34 to P37) and T7 (P54 to
P58). The reasons:

- T5 and T6 take the bytes of a guest's NIC with no setup, in the process
  that runs every lab (the lab daemon) and in vmlab-hv, and their code is
  hand-written offset arithmetic. They are the most hostile input that a
  target can reach today with a byte slice.
- T7 covers the third adversary the card names, a registry, which had no
  target of any kind.
- P1 and the device models rank higher and got no target here. A target for
  them is not a harness of a few lines: `vmlab-hv-devices` links virglrenderer
  (the `hv-virgl-build` step), the slice-backed `Reader` and `Writer` of the
  FUSE transport are `#[cfg(test)] pub(crate)`, and a fuzzed passthrough file
  system must run in a sandbox so that a path escape cannot touch the host
  that runs the fuzzer. That is its own card: N1 and N2 below.

### Next targets

| Code | Target to add | Why | Cost |
|---|---|---|---|
| N1 | FUSE server over a temporary directory, in a bwrap sandbox (P1) | most hostile parser without a target | **Fixed in #2467** by T21, in `fuzz/` (the server and the file system compiled by their paths), `Reader`/`Writer::from_slices` behind `cfg(fuzzing)`, run R5 |
| N2 | device models driven by a script of register writes over a guest-memory image: virtio-blk (P2), AHCI and IDE (P11, P12), xHCI and UHCI (P14, P15), virtio-gpu 2D (P6), e1000 RX and TSO (P18) | guest memory walkers, several with `unsafe` | **Fixed.** The storage part in #2562 by T24 (AHCI), T25 (IDE) and T26 (virtio-blk), in `fuzz/` with one harness shape (`storage_fuzzing.rs`), runs R9 to R11, faults D6 and D7. The rest in #2638 by T32 (xHCI), T33 (UHCI), T34 (e1000, RX and TSO) and T35 (virtio-gpu 2D) on the same harness, runs R18 to R21, no fault found |
| N3 | agent channel records (P44) | guest input on every file transfer and every sync | **Fixed in #2326** by T19 |
| N4 | vmstate decode and each device's `restore_state` (P28) | a template can carry a vmstate | **Fixed in #2594** by T27 (`snapshot_format`) and T28 (`device_state`), runs R12 to R14, fault D8. Left: the models of the other machines (aarch64, riscv64, Raspberry Pi, Apple), e1000, the virtio-pci transport and the other virtio devices |
| N5 | layer flatten and template unpack (P61, P63) | registry tar with hostile paths | **Fixed in #2410** by T20 |
| N6 | recorder core and RFB client (P50, P51) | guest-influenced through QEMU | **Fixed in #2499** by T22 and T23, in `fuzz/`, `VncClient` generic over its stream, runs R6 and R7 |
| N7 | X11 setup (P48), NAT TCP state machine (P39), legacy C agent (P70) | see the list | **Fixed in #2612** by T29 (`x11_setup`), T30 (`nat_tcp`) and T31 (`legacy_agent`), runs R15 to R17. Left: the UDP and ICMP paths of the NAT engine |

## 4. The runs

Host: helios, the account vmlab, 2026-11-22 (local time of the host). One
target at a time, at nice 19, in a user unit with 24 GiB of memory. Toolchain
nightly-2026-07-21, cargo-fuzz 0.13.2, ASan, debug assertions on. Each run:

```
FUZZ_TARGETS=<target> \
FUZZ_ARGS='-fork=2 -ignore_crashes=1 -ignore_ooms=1 -ignore_timeouts=1' \
  ./scripts/fuzz.sh 1800
```

with the limits of `scripts/fuzz.sh`: 10 s for one input, 2048 MiB of RSS,
inputs up to 1 MiB.

| Run | Target | Commit | Time | Executions | Coverage (edges) | Corpus kept | Crash, OOM, timeout |
|---|---|---|---|---|---|---|---|
| R1 | `vnet_offload` | 49912227 | 1813 s | 119 099 777 | 533 | 470 files, 2.0 MiB | 0, 0, 0 |
| R2 | `net_frame` | 49912227 | 1813 s | 50 439 302 | 1866 | 1248 files, 7.4 MiB | 0, 0, 0 |
| R3 | `oci_document` | 7c86ddab | 1814 s | 172 928 072 | 5129 | 6627 files, replaced by R4's | 0, 0, 0 |
| R4 | `oci_document`, seeds corrected | f7544746 | 1818 s | 138 115 476 | 5870 | 6837 files, 27 MiB | 0, 0, 0 |
| R5 | `fuse`, in the bwrap sandbox | d419dbe0 | 1813 s | 2 217 673 | 2796 | 962 files, 3.8 MiB | 0, 0, 0 |
| R6 | `rfb_client` | c0534be2 | 1838 s | 1 043 388 | 1556 | 407 files, 1.6 MiB | 0, 0, 0 |
| R7 | `record_core`, before the fix of D5 | c0534be2 | 1844 s | 115 074 | 905 | 618 files, 2.5 MiB | 0, 0, 0 |
| R8 | `record_core`, D5 fixed, on R7's corpus | 75fcd8bc | 1827 s | 125 870 | 899 | 675 files, 2.7 MiB | 0, 0, 0 |
| R9 | `ahci` | 0f072c4b | 1811 s | 16 445 121 | 1646 | 1133 files, 4.5 MiB | 0, 0, 0 |
| R10 | `ide` | 0f072c4b | 1815 s | 4 055 702 | 2274 | 1382 files, 5.4 MiB | 0, 0, 0 |
| R11 | `virtio_blk` | 0f072c4b | 1813 s | 38 921 141 | 1196 | 1172 files, 4.6 MiB | 0, 0, 0 |
| R12 | `snapshot_format`, no fork | 9241502a | 1801 s | 27 923 754 | 1054 | 512 files, 2.0 MiB | 0, 0, 0 |
| R13 | `device_state`, no fork, stopped by D8 | 9241502a | 520 s | 910 777 | 8914 | replaced by R14's | 1 (D8), 0, 0 |
| R14 | `device_state`, D8 fixed, on R13's corpus | d0055a60 | 1819 s | 6 225 023 | 9377 | 10 925 files, 43 MiB | 0, 0, 0 |
| R15 | `x11_setup` | d1d0fff4 | 1810 s | 206 929 345 | 861 | 289 files, 1.4 MiB | 0, 0, 0 |
| R16 | `nat_tcp` | d1d0fff4 | 1815 s | 2 615 533 | 4689 | 1333 files, 5.3 MiB | 0, 0, 0 |
| R17 | `legacy_agent`, no fork | d4a37679 | 1801 s | 10 658 281 | 488 | 3816 files, 17 MiB | 0, 0, 0 |
| R18 | `xhci` | cca6fece | 1838 s | 156 823 | 2221 | 986 files, 3.9 MiB | 0, 0, 0 |
| R19 | `uhci` | cca6fece | 1818 s | 665 761 | 1277 | 914 files, 3.7 MiB | 0, 0, 0 |
| R20 | `e1000` | cca6fece | 1833 s | 102 225 | 2023 | 940 files, 3.7 MiB | 0, 0, 0 |
| R21 | `virtio_gpu` | cca6fece | 1821 s | 1 390 644 | 2558 | 1212 files, 16 MiB | 0, 0, 0 |
| R22 | `worktree_base` | 20e9b494e | 1815 s | 154 245 296 | 4515 | 4571 files, 18 MiB | 0, 0, 0 |

R5 ran on 2026-12-16 with the same command and `FUZZ_TARGETS=fuse`, so
inside the bwrap sandbox of `scripts/fuzz.sh`, in a user scope with
`MemoryMax=24G`. It found no crash, no hang and no change outside the share,
and no reply carried the file outside it. It is about 600 sessions a second,
each a fresh directory and up to 64 requests, so far fewer executions than the
byte-slice targets. Its coverage still grew in its last minutes (2787 edges at
1566 s), so a longer run can reach more.

R6 to R8 ran on 2026-12-16 with the same command, one target at a time, in
a user unit with `MemoryMax=24G`, beside a `just ci::check` for part of R6 and of R7.
Both targets are slow for byte-slice targets. The likely cause, not
measured: an input that admits a large screen makes the recorder core
allocate and scale it, and `record_core` composes a frame for each interval
of up to 10 s of its clock. R6 gained 9 edges after 1072 s. R7 found no
fault in 30 minutes, D5 included, which the target reaches with an input of
16 KiB (a 64x64 cursor and its pixels): the fuzzer did not build one. D5 was
found by reading and reproduced with T23. R8 ran the same target on the fix,
on top of R7's corpus, and found no fault. Its coverage was 899 edges from
836 s on.

R9 to R11 ran on 2026-12-16 with the same command, one target at a time, in
a user unit with `MemoryMax=24G`, on the commit that has the fixes of D6 and
D7. They found no crash, no hang, no out-of-memory and no breach of the
oracle (a disk request outside the disk, a saved state that does not restore
or saves differently). Two faults were found before them and fixed first: D6
by the seeded tests of the IDE body in the merge bar, D7 by a smoke run of
`virtio_blk` (30 s, no fork) that timed out after 11 s. The coverage of R9
and R10 still grew in their last minutes (R9 1620 to 1646 edges after
1727 s, R10 2268 to 2274 after 1375 s), so longer runs can reach more of
AHCI and IDE. R11 was flat at 1196 edges from 1127 s. `ide` is the slowest
of the three: its data-port bursts move a sector a word at a time.

R12 to R14 ran on 2026-12-17 one target at a time, in a user unit with
`MemoryMax=24G`, beside other work on helios (a load of 10 to 44). R12 and
R13 ran without `-fork=2 -ignore_crashes=1 -ignore_ooms=1
-ignore_timeouts=1`, by a mistake in the script that started them: one
process, which stops at the first fault, with the same limits. R12 found no
fault; its coverage was flat at 1054 edges from about 620 s. R13 stopped
after 520 s on D8. R14 ran with the command above on the fix, on top of
R13's corpus and that of a run of 40 s on the first, partial fix
(07e9a527b), stopped when it found a crash that the whole fix also clears.
R14 found no crash, no hang, no out-of-memory and no breach of the oracle. Its coverage still grew in its last minutes (9321 edges at
1344 s, 9377 at 1776 s), so a longer run can reach more of the models.
`device_state` is slower than the stream: about 1900 inputs a second over
two workers, each building its model, against 15 500 for `snapshot_format`.
Before them, a 60 s smoke run of `snapshot_format` stopped on a fault of
its own oracle, not of vmlab-hv: the re-encoding compared the minor
version, which a load accepts whatever it is and the encoder writes as this
build's. The test `a_stream_of_another_minor_version_encodes_again` holds
that input. D2 was already fixed in `next` (4d010783b) before these runs: both
counts are bounded by the bytes that remain, and R12 found no large
allocation.

R15 to R17 ran on 2026-12-17 with the same command, in user units with
`MemoryMax=24G`. R15 and R16 ran one after the other; R17 ran beside them
and beside a `just ci::check`. R17's commit differs from R15's only in
Rust code and formatting: the C agent and its harness are the same. R17 ran as one process
without `-fork=2 -ignore_crashes=1 -ignore_ooms=1 -ignore_timeouts=1`:
the libFuzzer of clang 23.1.4 that `scripts/fuzz.sh` links into the C
target crashes in its own fork-mode parent (a SEGV in
`fuzzer::GlobalEnv::secondsSinceProcessStartUp`, written out as a crash
of the empty input) within seconds, twice, before the agent's code is at
fault; the empty input runs clean on its own. R17 went on from the corpus
of those two attempts and of the seeds. The
cargo-fuzz targets link the libFuzzer of `libfuzzer-sys`, which forks
without the fault. None of the three runs found a crash, a hang, an
out-of-memory or a breach of its oracle, so this card fixes no fault of
the agent, the proxy or the engine. R15 was flat at 861 edges from 464 s.
R16 still grew in its last minutes (4685 edges at 1339 s, 4689 at 1771 s),
so a longer run can reach more of the state machine. It is slow for a
byte-slice target, about 500 to 1500 inputs a second over two workers:
each input builds a runtime and lets the flow tasks run after every op.
Before the runs, smoke runs of 45 s (`x11_setup`, `nat_tcp`) and 60 s
(`legacy_agent`) found nothing either.

R18 to R21 ran on 2026-12-17 with the same command, in two user units
with `MemoryMax=24G` that ran side by side (R18 then R19 in one, R20 then
R21 in the other), beside a `just ci::check` for most of R18 and R20 and
beside other work on helios. Before them, smoke runs of 60 s each without
fork found nothing; the UHCI seed of that smoke run wrote no frame list
(a fill of 4096 bytes is a fill of none), which the seed test now catches,
so R19 ran on the corrected seed. None of the four runs found a crash, a
hang, an out-of-memory or a breach of its oracle, so this card fixes no
fault of the models. The coverage of all four still grew in their last
minute (R18 at 1795 s, R19 at 1818 s, R20 at 1792 s, R21 at 1781 s), so
longer runs can reach more. `xhci` and `e1000` are slow for their size,
about 35 to 90 and 20 to 40 inputs a second over two workers under that
load: each input builds the controller (the xHCI with its 64 slots of 31
endpoints, the e1000 with its socket pair) and a guest-memory image, and the
xHCI's poll walks every endpoint.

R22 ran on 2026-12-17 with the same command and `FUZZ_TARGETS=worktree_base`,
from a copy of the branch checkout in a user unit with `MemoryMax=24G`,
beside a `just ci::check` for its first 18 minutes. A smoke run of 60 s
without fork came first (2 980 384 inputs, 3760 edges). Neither found a
crash, a hang, an out-of-memory or a breach of the oracle, so the manifest
parser, the digests parser and the checks K1 to K7 of #2687 needed no fix.
Its coverage still grew in its last minutes (4506 edges at 1649 s, 4515 at
1815 s), so a longer run can reach more. It is a fast target, about 43 000
inputs a second over two workers.

R3 does not count for the config blob: the checked-in `template-config` seed
lacked the required `created` field, so R3 very likely had no input that parsed as a config
blob, and `TemplateConfig::vars` and `into_meta` were not reached in any
depth. R4 covers 741 more edges than R3. The seeds were corrected (and a variant config and a variant
manifest added) and the target ran again as R4, on top of the corpus of R3.

The corpora are kept on helios, outside the build cache that `stc clean`
removes:

```
/home/vmlab/src/stc/fuzz-corpus/card-382/vnet_offload/
/home/vmlab/src/stc/fuzz-corpus/card-382/net_frame/
/home/vmlab/src/stc/fuzz-corpus/card-382/oci_document/
/home/vmlab/src/stc/fuzz-corpus/card-382/reproducers/
/home/vmlab/src/stc/fuzz-corpus/card-382/run.log      (R1 to R3)
/home/vmlab/src/stc/fuzz-corpus/card-382/run-r4.log
/home/vmlab/src/stc/fuzz-corpus/card-2467/fuse/
/home/vmlab/src/stc/fuzz-corpus/card-2467/run-r5.log
/home/vmlab/src/stc/fuzz-corpus/card-2499/rfb_client/
/home/vmlab/src/stc/fuzz-corpus/card-2499/record_core/
/home/vmlab/src/stc/fuzz-corpus/card-2499/reproducers/
/home/vmlab/src/stc/fuzz-corpus/card-2499/run-r6-r7.log
/home/vmlab/src/stc/fuzz-corpus/card-2499/run-r8.log
/home/vmlab/src/stc/fuzz-corpus/card-2562/ahci/
/home/vmlab/src/stc/fuzz-corpus/card-2562/ide/
/home/vmlab/src/stc/fuzz-corpus/card-2562/virtio_blk/
/home/vmlab/src/stc/fuzz-corpus/card-2562/reproducers/
/home/vmlab/src/stc/fuzz-corpus/card-2562/smoke.log     (the run that found D7)
/home/vmlab/src/stc/fuzz-corpus/card-2562/run-r9-r11.log
/home/vmlab/src/stc/fuzz-corpus/card-2594/snapshot_format/
/home/vmlab/src/stc/fuzz-corpus/card-2594/device_state/
/home/vmlab/src/stc/fuzz-corpus/card-2594/reproducers/
/home/vmlab/src/stc/fuzz-corpus/card-2594/smoke.log     (the run that found the oracle fault)
/home/vmlab/src/stc/fuzz-corpus/card-2594/run-r12-r13.log
/home/vmlab/src/stc/fuzz-corpus/card-2594/run-r14.log
/home/vmlab/src/stc/fuzz-corpus/card-2612/x11_setup/
/home/vmlab/src/stc/fuzz-corpus/card-2612/nat_tcp/
/home/vmlab/src/stc/fuzz-corpus/card-2612/legacy_agent/
/home/vmlab/src/stc/fuzz-corpus/card-2612/run-r15-r16.log
/home/vmlab/src/stc/fuzz-corpus/card-2612/run-r17.log
/home/vmlab/src/stc/fuzz-corpus/card-2612/legacy-fork-mode.log  (the two fork-mode attempts)
/home/vmlab/src/stc/fuzz-corpus/card-2638/xhci/
/home/vmlab/src/stc/fuzz-corpus/card-2638/uhci/
/home/vmlab/src/stc/fuzz-corpus/card-2638/e1000/
/home/vmlab/src/stc/fuzz-corpus/card-2638/virtio_gpu/
/home/vmlab/src/stc/fuzz-corpus/card-2638/smoke.log
/home/vmlab/src/stc/fuzz-corpus/card-2638/run-r18-r19.log
/home/vmlab/src/stc/fuzz-corpus/card-2638/run-r20-r21.log
/home/vmlab/src/stc/fuzz-corpus/card-2687/worktree_base/
/home/vmlab/src/stc/fuzz-corpus/card-2687/smoke.log
/home/vmlab/src/stc/fuzz-corpus/card-2687/run-r22.log
```

To continue a run from a kept corpus, copy it to
`$CARGO_TARGET_DIR/fuzz-runs/<target>/corpus/` before `just fuzz`. They are
not in the repository: 84 MiB in about 20 000 files up to card #2594, and
25 MiB in 5438 files of #2612, and 27 MiB in 4052 files of #2638, and 18 MiB in 4571 files of #2687. The checked-in seeds are the
hand-written ones under `fuzz/corpus/` and
`guest/agent-legacy/fuzz/corpus/`, and those `scripts/fuzz-seeds.py`
generates.

What a clean run says, and what it does not:

- The oracle is a panic, a sanitizer report, a 10 s hang, 2 GiB of memory, and
  the assertions of each harness: a reply the DHCP or DNS server builds parses
  again with valid checksums, a rewritten packet is IPv4, a vnet header
  survives encode and decode, each segment for a raw port is a frame of legal
  size. A segment with a wrong TCP checksum or a wrong sequence number would
  pass: the targets have no reference implementation to compare with.
- 30 minutes found no input that breaks these. The coverage of T5 was flat
  after 10 minutes. T6 and T7 still gained edges in their last minutes, so a
  longer run of those two can still reach new code.

## 5. Findings

Up to R11 no run of the table produced a crash artifact (D7 came from a
smoke run before R11). R13 found D8. R15 to R17 found nothing. For card #382: one defect was found
by reading the code while writing the list and then reproduced with the new target (D1). Three
more were seen by reading and are not reproduced (D2 to D4): each needs a
target that does not exist yet. Nothing is fixed in this card: no fix is one
line.

### D1 (draft card): the packed VARS of a template config blob unpack without a size cap

- Kind: bug, security. Priority suggestion: P2.
- Where: `TemplateConfig::vars`, `src/oci/config_blob.rs:276`. It base64-decodes
  `secure_boot_vars` and calls `zstd::decode_all` on the result.
- Who controls it: the registry. `Registry::resolve_manifest_meta` calls
  `config.vars()` at `src/oci/client.rs:637`, straight after
  `TemplateConfig::from_json`, before the trust checks and before any disk
  chunk is fetched. The config blob
  itself may be 1 GiB (`MAX_BLOB_BODY`).
- Effect: a config blob of 176 KB makes the process that resolves the template (the
  supervisor, which owns the store: ADR-0010) allocate 4 GiB. A larger one
  allocates until the kernel kills it.
- Reproducer: `/home/vmlab/src/stc/fuzz-corpus/card-382/reproducers/oci_document-vars-bomb.json`
  on helios (sha256 `b42f1c914f0710279ba087411d384604334a66d1d89535fe01b1a770d4bf468e`). Made with:

  ```
  vars=$(head -c 4294967296 /dev/zero | zstd -19 -q -c | base64 -w0)
  printf '{"name":"t","arch":"x86_64","version":"1.0.0","created":"2026-11-21T00:00:00Z","secure_boot_keys":"vars","secure_boot_vars":"%s"}' "$vars" > oci_document-vars-bomb.json
  ```

  Run: `target/fuzz-runs/build/x86_64-unknown-linux-gnu/release/oci_document -rss_limit_mb=2048 oci_document-vars-bomb.json`.
  Result: `ERROR: libFuzzer: out-of-memory (malloc(2147483648))`, with
  `zstd::stream::read::Decoder` copying into a `Vec<u8>` on the stack.
- Fix to consider: read through `zstd::Decoder` with `take(limit + 1)` and
  refuse a longer result. The limit can be the largest variable store vmlab
  ships, with a margin. Cap the config blob itself well below 1 GiB too. Add the reproducer's small
  form (a frame that unpacks past the cap) as a unit test.
- The fuzzer did not find this alone in R4, with a valid packed VARS in its
  seeds. A target finds a decompression bomb only with a low RSS limit or
  with an explicit assertion on the unpacked size.

### D2 (fixed in 4d010783b): a vmstate can ask for a huge allocation

Fixed in `next` before #2594 by 4d010783b: `walk_ram_regions` refuses a
region count the stream cannot hold and `decode_msrs` a count that is not
the section's length. R12 found no large allocation.


- Kind: bug, security. Priority suggestion: P3.
- Where: `decode_ram_regions`, `hv/crates/vmlab-hv-vmm/src/snapshot/format.rs:322`,
  and `decode_msrs`, `hv/crates/vmlab-hv-vmm/src/snapshot.rs:999`. Both read a
  `u32` count and call `Vec::with_capacity(count)` before any element is read.
- Who controls it: whoever supplies the vmstate area of a qcow2: a template or
  a disk image with an online snapshot. The restore checks a machine digest
  first, which the same file supplies.
- Effect, by reading: `count = 0xffff_ffff` asks for 64 GiB (16 bytes for each
  entry), and a failed allocation aborts vmlab-hv.
- Reproducer: none. It needs N4, a target on `snapshot::format`.
- Fix to consider: bound the count by the bytes that remain in the reader.

### D3 (draft card, not reproduced): the recorder draws a cursor of size zero, or with a short pixel buffer

Fixed before #2499 by 29e9c1054 (`draw_cursor` skips such a shape). T22 and
T23 send both shapes, and R6 and R7 found no fault there.

- Kind: bug. Priority suggestion: P3.
- Where: `draw_cursor`, `src/record/core.rs:606`. It computes
  `u32::from(cursor.height) - 1` and `u32::from(cursor.width) - 1`, and indexes
  `cursor.rgba[i + 3]` with no check of the buffer's length.
- Who controls it: the display. On RFB the size comes from the cursor
  rectangle QEMU sends (`src/record/executor.rs:314`). On the native path
  `src/hvdisplay.rs:368` passes `width`, `height` and `argb` of a
  `CursorShape` message on with no check that `argb` holds
  `width * height * 4` bytes.
- Effect, by reading: a 0 by N cursor underflows (a panic in a debug build,
  an index out of range in a release build), and a short `argb` indexes out
  of range. The recording task panics and the recording ends. No memory is
  corrupted.
- Reproducer: none. `vmlab::record::core::Core` is public and pure, so N6 can
  have a target in a few lines: `Core::cursor` with a zero width, then a frame.
- Fix to consider: refuse a shape whose width or height is zero or whose
  buffer is shorter than `width * height * 4`, where the shape enters `Core`.

### D4 (draft card, not reproduced): the RFB client allocates what the server's length fields say

Fixed before #2499 by 54d8c671d (every size is checked before an
allocation, the reason is capped and the name and cut text are skipped
through a fixed buffer). T22 reaches each of these, and R6 found no fault.

- Kind: hardening. Priority suggestion: P4.
- Where: `src/vnc.rs:102` (refusal reason), `:127` (desktop name), `:257` with
  `skip` at `:447` (server cut text). Each reads a `u32` and allocates a
  buffer of that size before reading.
- Who controls it: the VNC server, QEMU or vmlab-hv on the VM's own socket.
  The cut text is the guest's clipboard, relayed.
- Effect, by reading: up to 4 GiB of zeroed buffer for one message. The pages
  are touched only as bytes arrive, so the cost is what the server really
  sends.
- Reproducer: none. `VncClient` reads from a `UnixStream`, so a target needs
  the reader made generic first (N6).
- Fix to consider: cap the name and the reason, and discard cut text through
  a fixed buffer.

### D5 (fixed in #2499): the recorder walks the whole of a scaled-up cursor

- Kind: bug. Found by reading while T23 was written, and reproduced with it.
- Where: `draw_cursor`, `src/record/core.rs`. The cursor is scaled like the
  picture, and the loop walked every output pixel of the scaled cursor, also
  those outside the frame.
- Who controls it: the display. A screen of 1x1 (`check_screen` admits any
  size up to the limit) letterboxed into the default 1920x1080 output has a
  scale of 1080, so a 64x64 cursor is 69 120 pixels a side: about 4.8 billion
  steps for each frame, at 30 frames a second. The recording falls behind and
  its clock task stays busy.
- Reproducer: `/home/vmlab/src/stc/fuzz-corpus/card-2499/reproducers/record_core-cursor-scale`
  on helios: a 1x1 screen, a 64x64 cursor and frames at 120 a second into
  T23's 64x48 output (sha256
  `68e49f3cebf9b44cdecb2986fd67d520fb9493ab86585200efbe3d00706056c6`).
  `record_core -timeout=10` on it ends in `libFuzzer: timeout`, in
  `draw_cursor`. Built from the fix, it runs in 60 ms.
- Fix: the loop walks only the rows and columns that land in the frame. The
  test `a_cursor_scaled_far_past_the_frame_draws_only_what_lands_in_it`
  (`src/record/core/tests.rs`) draws a 64x64 cursor on a 1x1 screen into
  1920x1080 and checks its pixels. Without the fix it does not end.

### D6 (fixed in #2562): an IDE software reset in a PIO transfer saves a state that does not restore

- Kind: bug. Found by the seeded tests of T25's body (`ide::fuzzing`) in the
  merge bar, with the oracle that a saved state restores.
- Where: `write_control`, `ide/mod.rs`. A software reset (SRST) emptied the
  channel's buffer and left its `position` and `phase_bytes`, so a reset
  part way through a PIO read left, for example, a position of 260 behind an
  empty buffer. `restore_state` refuses a position or phase length past the
  buffer, so a snapshot taken after such a reset could not be restored.
- Who controls it: the guest, by the order of its register writes.
- Fix: the reset, and the start of each command, clear both. The test
  `a_software_reset_mid_transfer_saves_a_state_that_restores`
  (`ide/tests.rs`) reads 260 bytes of a sector, resets and restores what it
  saved.

### D7 (fixed in #2562): virtio-blk spins on an available ring at address 0

- Kind: bug, denial of service of the machine's own disk. Found by T26 in a
  smoke run: a timeout after 11 s, in `Block::process_queue`.
- Where: `process_queue`, `virtio/block.rs`. virtio-queue refuses an
  unaligned ring address and leaves the ring at its default of 0, so a driver
  that writes one gets a queue that passes `is_valid`. Its `iter` then
  answers `QueueNotReady` for an available ring at 0, so no chain is taken,
  while `enable_notification` still reports buffers: the drain loop went
  round forever on the thread that serves the queue. A driver that puts the
  ring at 0 itself gets the same.
- Reproducer: `/home/vmlab/src/stc/fuzz-corpus/card-2562/reproducers/virtio_blk-timeout-c742da23b2e819327bfc0e839e684834c28623bd`
  on helios (sha256
  `3c9c86994c7eb51273d37650adb92c4748fac7b222c30f655d20665bfbf4fb40`).
  Built from the fix, `virtio_blk -timeout=10` runs it in 0 ms.
- Fix: the loop drains again only after a pass that took a chain, as it
  already stopped for an available index out of range. The test
  `an_avail_ring_at_address_zero_does_not_spin` (`virtio/block.rs`) kicks
  such a queue and expects the call to return.
- Not fixed here: the in-process virtio-fs device has the same loop
  (`virtio/fs/device.rs`, `Some(true) => continue`), by reading.

### D8 (fixed in #2594): the Apple SMC saves a state that its restore refuses

- Kind: bug. Found by T28 in R13, after 520 s: the oracle that a saved state
  restores.
- Where: `data_write`, `vmlab-hv-devices/src/applesmc.rs`. The length byte of
  a read or write command was stored before the check that it is the key's
  length. A refused one ends the command, but its value stayed in the state,
  and `restore_state` refuses a length past 32.
- Who controls it: the guest, with one length byte past 32 on the SMC's
  data port (a macOS guest has the SMC). The snapshot taken after it does
  not restore.
- Reproducer: `/home/vmlab/src/stc/fuzz-corpus/card-2594/reproducers/device_state-crash-0fe773048adcf4955061b30c3fd5af1dc558e8da`
  on helios (sha256
  `4b503b8c90279ca211dd13507862ebee2045c74b2f935c58e73f5514fa4dfcb2`).
  Built from the fix, `device_state -runs=1` on it exits 0.
- Fix: the length is kept only when the key takes it. The test
  `a_refused_length_leaves_a_state_that_restores` (`applesmc.rs`) sends one
  for three keys and restores what it saves. `restore_state` also refuses a
  transfer whose cursor is at or past its length, which no guest reaches and
  which would make every later access move the cursor on: the test
  `a_transfer_with_no_bytes_left_does_not_restore`.

### Other notes for the lead

- O1. Fixed in #2340. `guest/cinit/src/ctl.rs` bounds command reads to
  4 MiB including the newline plus one probe byte and drains excess input
  through the newline. The host checks the same limit before sending.
  The QMP client was removed in phase 3d C16.
- O2. Fixed in #2612. `net_frame` leaves the NAT engine out because
  `NatEngine::handle_frame` opens host sockets to the destination a frame
  names. The engine now reaches a guest-opened TCP flow's destination through
  a `Connector` (`SocketConnector`, a host `TcpStream`, outside the fuzz
  target), so T30 drives the guest TCP state machine with no socket.
- O3. The nightly workflow `parser-fuzz.yml` now builds the main crate under
  ASan for two targets. Its timeout went from 30 to 60 minutes. It was not run
  on GitHub in this card.
- O4. `fuzz/` now has a `Cargo.lock` (a copy of the main one, then resolved).
  Without it cargo picked `filetime 0.2.30`, which does not build on the
  pinned nightly. A change of the main lock file must be repeated in `fuzz/`.
