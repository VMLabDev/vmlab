---
slug: phase-asahi-z24
kind: verification
created: 2026-12-07
card: 1703
---

# Z24 of phase asahi: the display DARTs, the display memory and the DCP's ASC

The verification report of row Z24 of `DESIGN.md` (I9, I10, and the ASC
of I4). The codes are those of the design. Every number is *measured* on
helios on 2026-12-07 at the commits of the branch `card-1703` that each
section names, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, D for a
part known from documentation only.

- **I9, the two DARTs** (`vmlab-hv-vmm/src/apple.rs`, `display_parts`):
  `dcp_dart` at `0x2_3130_c000` and `disp0_dart` at `0x2_3130_4000` of the
  fork's `t8103.dtsi`, each Z9's DART, on their shared AIC IRQ 445. A DART
  now takes the streams that the boot stage leaves translating
  (`Dart::set_boot_streams`, `vmlab-hv-devices/src/apple/dart.rs`): at
  every power-on, and so at every reset of the machine, each is enabled
  with translate and its TTBR 0. The lock stays the software's: m1n1 sets
  it on `dart-disp0`, and a reset clears it. E: m1n1 v1.9.9 (`dart_init`
  with the tables kept, `dart_lock_adt`, `dart_search`), Linux's
  `apple-dart` of the fork (the locked path on `disp0_dart`, the reset
  and its own tables on `dcp_dart`).
- **I10, the display memory** (`DisplayMemory`): below the boot
  framebuffer the boot stage keeps four carveouts of 16 KiB, regions 50,
  57, 94 and 95 of m1n1's `disp_reserved_regions_t8103`, and below them
  the tables of three streams: `dcp_dart` stream 0, `disp0_dart` stream 0
  and `disp0_dart` stream 4 (the PIO DMA), a first-level and a
  second-level table of 16 KiB each. All of it is outside `mem_size`, which
  ends at the first table (it was the framebuffer's base). The tables map
  each region in the streams m1n1's table names for it, the framebuffer in
  `dcp_dart` 0 and `disp0_dart` 0, every region at bus address
  `0x200_0000` plus its distance from the first carveout, so that one
  region has one bus address in every stream, inside the window
  `0..0xfc00_0000` of the tree's `iommus`. The sizes and the bus addresses
  are vmlab-hv's own (V3 source 4). The boot stage writes the tables again
  at each reset with the ADT. E: m1n1, Linux.
- **The ADT nodes**: `/chosen/carveout-memory-map` with `region-id-50`,
  `-57`, `-94` and `-95` (the address and the size as two 64-bit words),
  `/vram` with the framebuffer in the root's cells, and `/arm-io/dart-dcp`
  and `/arm-io/dart-disp0`, compatible with `dart,t8020`. E: m1n1.
- **The DCP's ASC and mailbox** (`Asc::dcp`,
  `vmlab-hv-devices/src/apple/asc.rs`): `dcp@231c00000` with its mailbox
  at +0x8000 on AIC IRQs 427 to 430. Its CPU is stopped until the driver
  sets `RUN` at +0x44; then Z8's RTKit says `HELLO` and its map announces
  the three service endpoints and `0x20`, `0x28` and `0x37`
  (`DCP_ENDPOINTS`). Its DMA, the buffers of its service endpoints, is
  stream 0 of `dcp_dart`, through the DART's window. It answers nothing on
  its application endpoints. E: the fork's `apple-dcp` and RTKit.
- **Snapshots**: the two DARTs and the DCP are sections of their own. A
  snapshot from before this card lacks them, and they reset to the boot
  stage's streams (`DeviceNode::NewResettable`).
- **The stage `z24`** (`hv/scripts/asahi-linux.sh`): the kernel and the
  initramfs of `z23` with the fork's J274 tree that keeps the alias `dcp`,
  the DCP's node, its mailbox and its DART; the GPU's reserved memory and
  the four DARTs of absent devices stay disabled. Given the directory of
  `z23` it reuses that kernel build and writes `m1n1-linux-z24.macho`
  beside z23's. `asahi-g1.sh` builds it into the cache of `ci::hv-gate`,
  which passes it as `VMLAB_HV_TEST_APPLE_Z24_LINUX`; `just asahi-z24` in
  `hv/` builds it and runs the seam.

## Findings

- **F1. m1n1 v1.9.9 initialises each display DART twice.** Once for the
  carveouts and once for `/vram` (`dt_add_reserved_regions` runs for
  each), each time with the tables kept and shut down after. With the
  tables kept it writes TTBRs 1 to 3 of `dcp_dart` with tables of its heap
  and clears them again, and leaves TTBR 0 and the TCR as the boot stage
  set them. The lock holds them on `disp0_dart`.
- **F2. m1n1's `dart_search` reads neither table's last entry.** Its
  loops stop at index 0x7fe. The boot stage's bus addresses keep away from
  both last entries.
- **F3. The DART that m1n1 reads is the one of the Linux tree.**
  `dt_init_dart_by_node` takes the phandle and the stream of the first
  `iommus` entry of the alias's node and reads that DART's `reg` from the
  Linux tree, not from the ADT. The ADT's `dart-disp0` only serves the
  lock.
- **F4. Without the DCP's endpoints Linux waits 7 s in all.** `apple-dcp`
  starts the DP-AV service (the fork defaults `unstable_edid` on) and
  fails it after 2 s ("Failed to start DPAVSERV endpoint: -110"), and the
  display subsystem waits 3 s more for IOMFB ("DCP[0] not ready: -110").
  DRM registers `apple` with no mode, and the boot goes on. Z25 and Z28
  remove both waits.

## The proofs of the row

### P3 for the boot stage's tables

`just ci::check` at the last commit runs:

- `vmlab-hv-vmm`'s
  `the_boot_stage_maps_the_display_memory_in_both_darts_and_names_it_in_the_adt`:
  the ADT names the four carveouts, `/vram` and both DARTs; the carveouts
  end at the framebuffer and the tables start at the end of `mem_size`;
  after the boot stage each DART translates its streams with TTBR 0 at
  the stream's table; m1n1's `dart_search`, written again in the test,
  finds each region its stream maps at the region's bus address and no
  region of another stream; the device model's walk agrees to the region's
  last byte; the framebuffer has one bus address in both DARTs; and a
  reset unlocks `disp0_dart` and gives the boot stage's streams back.
- `the_dcp_waits_for_run_on_its_mailbox_behind_aic_irqs_427_to_430`: the
  DCP's CPU waits for `RUN`, its `HELLO` raises the fourth of AIC IRQs 427
  to 430, its sections and its DARTs' are in a snapshot, and a snapshot
  without them resets them.
- `vmlab-hv-devices`' `the_boot_streams_translate_at_every_power_on_and_the_lock_is_the_softwares`
  and `the_dcp_announces_its_endpoints_boots_and_answers_nothing_on_them`
  (the map's second group is `0x20`, `0x28` and `0x37`, the system log's
  line goes through the DMA, and a started application endpoint answers
  nothing).

The unit tests of `apple::` in both crates at `ac5ffa9a`: 118 passed in
`vmlab-hv-devices`, 58 in `vmlab-hv-vmm`, 0 failed.

### Seam: m1n1 writes the reserved memory and the firmware version; Linux finds `disp0_dart` locked, binds `apple-dcp` and boots its RTKit

`the_dcp_binds_and_boots_its_rtkit_behind_the_display_darts_and_memory_of_the_boot_stage`
(`s1_apple.rs`), a release build at `ee0dd7ce`, m1n1 v1.9.9 and the fork at
`asahi-7.3.4-2` with the tree of the stage `z24`, on `cpu_model =
"apple-m1"` at 8 vCPUs: passed, the shell after 8.3 s. m1n1:

```
OS FW version: 13.5 (iBoot-8422.141.2)
FDT: iommu phande:33 stream:0
dart: dart iommu@23130c000 at 0x23130c000 is a t8020
FDT: iommu phande:37 stream:0
dart: dart iommu@231304000 at 0x231304000 is a t8020 (locked)
FDT: iommu phande:37 stream:4
dart: dart iommu@231304000 at 0x231304000 is a t8020 (locked)
```

and no "no mapping found" and no "not continuously mapped". Linux:

```
[    1.870292] apple-dart 231304000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, bypass forced: 0, locked: 1, AS 32 -> 36] initialized
[    1.873723] apple-dart 23130c000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, bypass forced: 0, locked: 0, AS 32 -> 36] initialized
[    1.894145] apple-dcp 231c00000.dcp: RTKit: Initializing (protocol version 12)
[    1.902258] apple-dcp 231c00000.dcp: shmem_setup: iova: fbffc000, buffer: ffffc00080ee4000
[    1.903125] apple-dcp 231c00000.dcp: shmem_setup: iova: fbff8000, buffer: ffffc00081004000
[    1.903478] apple-dcp 231c00000.dcp: shmem_setup: iova: fbff4000, buffer: ffffc0008101c000
[    1.904424] apple-dcp 231c00000.dcp: RTKit: syslog message: vmlab-hv: the DCP is on (1)
[    1.905032] apple-drm soc:display-subsystem: bound 231c00000.dcp (ops 0xffffc000803e3858)
[    3.948182] apple-dcp 231c00000.dcp: Failed to start DPAVSERV endpoint: -110
[    7.178939] apple-drm soc:display-subsystem: DCP[0] not ready: -110
[    7.295413] [drm] Initialized apple 1.0.0 for soc:display-subsystem on minor 0
```

The system log's line is the coprocessor's, written through `dcp_dart`
into the buffer that Linux mapped at `0xfbff8000`. In the shell, the tree
that Linux got has in `/reserved-memory` `dcp_data@9ffcf0000`,
`region57@9ffcf4000`, `region94@9ffcf8000`, `region95@9ffcfc000` and
`framebuffer@9ffd00000` (compatible `framebuffer`), the DCP, its mailbox
and both DARTs `okay`, and on the DCP `apple,firmware-compat` = `00 00 00
0d 00 00 00 05 00 00 00 00`, 13.5.0. `apple-dcp` has `231c00000.dcp`, and
`apple-dart` both display DARTs. vmlab-hv's log has no undefined register
or instruction.

### Every other Apple boot

`cargo test --release -p vmlab-hv-tests --test s1_apple` at `ee0dd7ce`
with the inputs of the cache of `ci::hv-gate` on helios (m1n1, the P4
client, the 4K and the 16K Linux, U-Boot, the stages z6, z8, z11 with its
root, z12, z13, z14, z17, z20 and z21) and the stages z23 and z24 of this
card: 27 passed, 0 failed in 146 s. The boots of Z7 and Z9 had no input
(the gate builds none). So the smaller `mem_size`, the new ADT nodes and
the new devices change none of the earlier boots, Z23's included.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::dart::Dart::set_boot_streams`, and the
  helpers `dart::ttbr`, `dart::pte` and `dart::indices`;
  `apple::asc::Asc::dcp` and `asc::DCP_ENDPOINTS`.
- `vmlab-hv-vmm`: `apple::DisplayMemory`, `CARVEOUTS`, `DISPLAY_STREAMS`,
  `DISPLAY_IOVA`, `map::DCP`, `map::DCP_DART`, `map::DISP0_DART` and their
  interrupts. The boot arguments' `mem_size` ends 160 KiB lower.

## Open

- The IOMFB transport on `0x37` and the modes (Z25), AFK on `0x20` and
  `0x28` (Z28), which remove the two waits of F4.

## Sources read

W2, m1n1 v1.9.9: `src/kboot.c` (`dt_set_display`,
`dt_carveout_reserved_regions`, `dt_vram_reserved_region`,
`dt_add_reserved_regions`, `dt_init_dart_by_node`, `dart_get_mapping`,
`dt_set_dcp_firmware`, `dt_set_memory`), `src/dart.c` (`dart_init`,
`dart_lock_adt`, `dart_init_fdt`, `dart_search`, `dart_shutdown`),
`src/display.c`, `src/memory.c`, `src/firmware.c` and `rust/src/adt.rs`
(`get_reg_container`). W5 at `asahi-7.3.4-2`:
`arch/arm64/boot/dts/apple/t8103.dtsi`, `t8103-jxxx.dtsi`,
`t8103-j274.dts`, `t8103-pmgr.dtsi`, `drivers/gpu/drm/apple/dcp.c` and
`apple_drv.c`, `drivers/iommu/apple-dart.c`, `drivers/soc/apple/rtkit.c`.
Read for facts under D3, nothing copied. No Apple file and no Apple
device tree (C2).
