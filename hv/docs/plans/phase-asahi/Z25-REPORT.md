---
slug: phase-asahi-z25
kind: verification
created: 2026-12-07
card: 1712
---

# Z25 of phase asahi: the IOMFB transport, the boot of the DCP and the modes

The verification report of row Z25 of `DESIGN.md` (I5, and I6 steps 1 to
3). The codes are those of the design. Every number is *measured* on
helios on 2026-12-07 at the commits of the branch `card-1712` that each
section names, unless it says otherwise.

## What the card built

- **IOMFB on the DCP's endpoint `0x37`** (`vmlab-hv-devices/src/apple/iomfb.rs`,
  `Asc::dcp`). `SET_SHMEM` gives the model the bus address of the 1 MiB
  shared memory, which it reads and writes through stream 0 of `dcp_dart`,
  and it answers `INITIALIZED`. Every later message names a context, an
  offset and a length. The AP's calls are read where the driver writes
  them (`+0` for the callback and command contexts, `+0x8000` for the
  out-of-band pair). The model writes its callbacks and acks where the
  driver reads them (`+0x60000` for callbacks, the channel offset of the
  context for an ack). A packet is the reversed tag, the two lengths, the
  input and room for the output, and the next packet of a region starts
  at the last one's end aligned to 64 bytes. Calls and callbacks nest up
  to depth 8. E: the fork's `apple-dcp`.
- **The six contexts** (callback 0, command 2, async 3, out-of-band
  callback 4, out-of-band command 6, out-of-band async 7) with the offsets
  of `dcp_tx_offset` and `dcp_channel_offset`. The boot uses command and
  callback. The model reads a call on any of the four call contexts and
  sends no asynchronous message yet. E for command and callback, D for the
  rest.
- **The table of 13.5** (`iomfb::V13_5`): the 23 calls of the driver's
  `iomfb_v13_3.c` by tag, and the four callbacks the model makes (`D120`,
  `D126`, `D127`, `D128`). The model answers each call of the table, with
  zeros where the driver reads nothing. `A426` gets back the mode it asks
  for, `A411` gets 0 (an external display), and `A408` gets a status of 1
  until card Z26 builds the swaps, so that the driver sends its own vblank
  and does not wait. A call outside the table gets zeros and a warning.
- **The boot** (I6 step 1). Inside `A401` the model calls back `D120`.
  The AP's six calls (`A373`, `A445`, `A029`, `A466`, `A000`, `A463`)
  nest inside it, and then the AP acks `D120`. Still inside `A401` the
  model sends the two dictionaries and then acks `A401`. The modes have to
  arrive before `A411`, because `res_is_main_display` counts the connector
  connected when there is at least one mode (F1).
- **The modes** (I6 step 2, `iomfb/dict.rs`): the serializer of the `0xd3`
  format, with its six types (dictionary, array, 64-bit integer, string,
  blob, bool), and the chunked transfer of `D126` (length), `D127` (4 KiB
  of data, offset, length) and `D128` (the key). `DisplayAttributes` gives
  an image of 53 by 30 cm. `TimingElements` gives three modes of ours, each
  with one colour mode (RGB, SDR, 8 bits, full range): 1024x768 at 60 Hz
  (VESA DMT, preferred, the size of the boot framebuffer), 1280x720 and
  1920x1080 at 60 Hz (CEA-861). The values are vmlab-hv's own (V3 source
  4, I14).
- **Start** (I6 step 3): `A426`, `A449`, `A456` and `A411` are answered.
- **Snapshots**: IOMFB's shared memory address and its open calls are in
  the DCP's section. A section from before this card has no IOMFB. It
  restores with IOMFB at its reset state, and the AP's next `SET_SHMEM`
  starts it again. A reset forgets IOMFB.
- **`just asahi-z25`** in `hv/` builds the input of Z24 and runs the seam.
  `ci::hv-gate` already passes `VMLAB_HV_TEST_APPLE_Z24_LINUX`, so it runs
  the new seam beside Z24's.

## Findings

- **F1. The modes have to come before the ack of `A411`.** The driver sets
  the connector's state once, in `res_is_main_display`, from the number of
  modes. A `D576` hotplug would also set it, but only for a display that
  is not the main display, and only after `A411`. The model sends the
  dictionaries inside `A401`, so no hotplug callback is needed.
- **F2. An ack of a call made in the callback context moves the packet.**
  The driver writes such a call at `+0` plus the offset (`dcp_tx_offset`),
  and reads its ack at `+0x60000` plus the offset of the ack
  (`dcp_channel_offset`). The model writes the header, input and output
  into the callback region at the call's offset. The callback that is
  still open lies before that offset, so the two do not overlap.
- **F3. DRM probes the connector only when asked.** At the shell,
  `status` in sysfs says `unknown` until something probes, because no DRM
  client has probed the connector after the hotplug work. The seam writes
  `detect` to `status` first. Then the connector is `connected` with the
  three modes, preferred first.
- **F4. The wait for IOMFB is gone.** Linux reached the shell after 5.8 s
  and 5.4 s in the two runs of this card (Z24's report measured 8.3 s).
  The DP-AV service's timeout of 2 s stays, until Z28.

## The proofs of the row

### P3 with the boot conversation as a script

`vmlab-hv-devices`, `apple::iomfb::tests`, through the DCP's registers
after RTKit's boot. The AP's side of the test holds the conversation as
the driver does (`dcp_push`, `dcpep_handle_cb`, `dcpep_handle_ack`,
`dcp_ack`, the chain from `boot_1` to `boot_done` and from `dcp_started` to
`res_is_main_display`), and reads the dictionaries as `parser.c` does:

- `linux_boots_iomfb_and_reads_the_modes_of_our_display`: the order on the
  wire is `A401 D120 A373 A445 A029 A466 A000 A463`, then
  `D126 D127 D128` two times, then the ack of `A401`, and
  `A426 A449 A456 A411`. Each ack carries the tag of its call, both
  channels are back at depth 0 at "DCP booted", `A411` answers 0, the
  image size and the three modes read back, and the driver's rules accept
  each mode (a colour mode that is not virtual, RGB SDR, 8 bits). The
  preferred mode has the best score and is 1024 wide, and the pixel clocks
  of `calculate_clock` are 64996, 74250 and 148500 kHz.
- `the_0xd3_format_has_its_header_tags_and_alignment`: the header word,
  the tags, the alignment and the round trip; a 5000-byte transfer is
  `D126`, two `D127` (the second at offset 4096 with 904 bytes) and `D128`.
- `a_call_inside_a_callback_is_acked_into_the_callback_region` (F2).
- `an_unknown_call_gets_zeros_and_a_swap_is_declined`.
- `a_packet_that_disagrees_with_its_message_or_overflows_is_refused`: the
  lengths of a packet header are the guest's. A packet that does not equal
  the message's length, or that does not fit in the shared memory where it
  is written or where its ack goes, is refused before anything is
  allocated for it (review of #1712).
- `a_snapshot_inside_the_boot_finishes_it_after_a_restore`: a snapshot
  inside `D120` restores into a new DCP that finishes the boot. A section
  without IOMFB restores, and a reset forgets the shared memory.

The `apple::` unit tests of `vmlab-hv-devices` at `4dc7ad75`: 134 passed,
0 failed.

### Seam: "DCP booted", `is_main_display: 0`, and `HDMI-A-1` connected with the model's modes

`the_dcp_boots_iomfb_and_hdmi_a_1_is_connected_with_the_modes_of_ours`
(`s1_apple.rs`). It ran as a release build at `6baf7089`, with m1n1
v1.9.9 and the fork at `asahi-7.3.4-2` with the tree of the stage `z24`,
on `cpu_model = "apple-m1"` at 8 vCPUs. The test passed, and the shell
came after 5.8 s. Linux:

```
[    4.563040] apple-dcp 231c00000.dcp: Failed to start DPAVSERV endpoint: -110
[    4.571602] apple-dcp 231c00000.dcp: DCP booted
[    4.572099] apple-dcp 231c00000.dcp: DCP is_main_display: 0
```

`dcp_hotplug() connected:1 valid_mode:0 nr_modes:3` follows in the log,
with no "DCP[0] not ready" and no "received unknown callback". In the
shell, after `detect` (F3):

```
card0-HDMI-A-1 connected
1024x768
1920x1080
1280x720
```

vmlab-hv's log has no undefined register or instruction. In the same run,
Z24's seam
`the_dcp_binds_and_boots_its_rtkit_behind_the_display_darts_and_memory_of_the_boot_stage`
passed, with the shell after 5.4 s. The boots of the other stages do not
reach the DCP: their trees disable it. The card did not run them again.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::asc::Asc::dcp` takes a third argument, a
  `DmaRead` of the shared memory, and `Asc::iomfb` was added. The module
  `apple::iomfb` (with `dict`) is new.
- `vmlab-hv-vmm`: `display_parts` gives the DCP a reader through the same
  `dcp_dart` window.

## Open

- I6 steps 4 and 5, the mode set, the swaps and the frame: Z26. Until
  then `A412` is acked with zeros, and the model declines `A408`.
- AFK on `0x20` and `0x28` and the EDID: Z28.

## Sources read

W5 at `asahi-7.3.4-2`: `drivers/gpu/drm/apple/iomfb.c`, `iomfb.h`,
`iomfb_internal.h`, `iomfb_template.c`, `iomfb_template.h`,
`iomfb_v13_3.c`, `parser.c`, `parser.h`, `dcp.c` (`dcp_start`,
`dcp_wait_ready`, the connector type), `dcp-internal.h`, and
`arch/arm64/boot/dts/apple/t8103.dtsi` and `t8103-j274.dts` (the connector
type `HDMI-A`). The timings of the three modes come from VESA DMT and
CEA-861. Read for facts under D3, nothing copied. No Apple file and no
Apple device tree (C2).
