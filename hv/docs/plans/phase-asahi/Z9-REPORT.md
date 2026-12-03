---
slug: phase-asahi-z9
kind: verification
created: 2026-12-01
card: 1466
---

# Z9 of phase asahi: DART

The verification report of row Z9 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01, at the
commit of the branch `card-1466` that each section names.

## What the card built

- **N8, the DART** (`vmlab-hv-devices/src/apple/dart.rs`, mark E): a DART
  of the T8020 family as `apple,t8103-dart` names it. PARAMS1 says a 16K
  page and PARAMS2 whether bypass is supported. 16 streams, each with a
  TCR (translate, bypass, bypass of the DAPF) and four TTBRs. The stream
  command invalidates the TLB of the streams in STREAM_SELECT and is never
  busy. STREAMS_ENABLE gates each stream. The CONFIG lock holds the TCRs
  and the TTBRs until a reset. The tables are those of `io-pgtable-dart.c`
  for a 16K page: a TTBR points at a table of 2048 entries of 32 MiB, and
  each of those at a table of 2048 pages. A page entry carries the no-read
  bit 8 and the no-write bit 7. ERROR holds the first fault (stream,
  code, flag) with its address in ERROR_ADDR, a write of 1 clears it, and
  the interrupt is high while the flag is set.
- **The memory wrapper of K1** (`dart/window.rs`, mark E): `Dart::window`
  gives the bus address space of a stream as `GuestMemory`. A device model
  takes it in place of guest RAM and does not change. The window reserves
  64 GiB of address space (the output addresses). Each page of the TLB is
  the RAM page mapped again from the memfd behind RAM: shared when the
  device may write it, and private when it may not. Every other page is
  anonymous and reads zeros. An invalidation loads the TLB of the stream
  from the tables and replaces only the pages that changed (`MAP_FIXED`).
  The window sees each write a device makes through it
  (`WriteDiscard::watch`). A write to a writable page is passed on to the
  RAM region, so the emulated CPU drops translated code there. Any other
  write is dropped (`MADV_DONTNEED`) and reported in ERROR.
- **Mark D:** a device read is not checked. An unmapped page reads zeros
  and a write-only page reads its RAM, and neither is reported, because a
  read through plain memory leaves no trace. Subpage protection (bits 63
  to 40, which Linux sets to the whole page) and the DAPF are not modelled.
- **`VIRTIO_F_ACCESS_PLATFORM` on virtio-mmio**
  (`VirtioMmio::with_access_platform`): the transport offers the bit, so
  Linux maps the rings and buffers through the DMA API, and the device is
  not told of it.
- **The test DART on the machine** (`vmlab-hv-vmm/src/apple.rs`): every
  Apple machine has a DART at `0x7_1001_0000` on AIC IRQ 874, with bypass.
  Behind its stream 0 is a virtio-blk disk of 1 MiB in memory, on a
  virtio-mmio transport at `0x7_1001_4000` on AIC IRQ 875. Both addresses
  belong to vmlab-hv, above the transports of Z7 and the test coprocessor
  of Z8, and the two interrupts are below the four of Z8's mailbox. No ADT node names them,
  so m1n1 and a guest with the tree of the J274 never see them. The DART
  is in the snapshot of the machine and is reset with it. Guest RAM is now
  a shared memfd with `MADV_HUGEPAGE`, which the window needs.
- **P7, the test tree.** `scripts/asahi-linux.sh <dir> <m1n1> z9` merges
  `linux-z5.config` and the new `linux-z9.config` (the DART driver,
  strict invalidation, virtio-mmio and virtio-blk) over the configuration
  of the tests, with the initramfs of G1. It then adds two nodes to the
  tree of the J274 with `fdtput`: `iommu@710010000` (`apple,t8103-dart`,
  `#iommu-cells = 1`) and `virtio@710014000` with `iommus = <&dart 0>`.
  `just asahi-z9` in `hv/` builds m1n1 v1.9.9, the kernel and the tree,
  and runs the seam.

Why the test device is not in the ADT: m1n1 makes the Linux node of a
virtio transport from `/arm-io/virtioN` and copies only `reg` and
`interrupts` (`dt_transfer_virtios`, M6). It has no way to add `iommus`,
and a node of the same name in the tree makes it stop. So the machine
places the test device outside the ADT, and the tree that names it is the
test tree. A disk of the description stays on its Z7 transport, which has
no DART.

## The proof of the row

### P3, unit tests

`cargo test -p vmlab-hv-devices --lib -- apple::dart virtio::mmio` at
`9a496604`: 23 passed. 13 are the DART's:

- the parameters and the registers of the 16 streams;
- no access until a stream translates;
- reads and writes through the window are the RAM of the page, also
  across two pages that are not next to each other in RAM;
- a table change takes effect at the invalidation of its stream, and not
  at the invalidation of another stream;
- a write to an unmapped address is dropped and raises NO_PTE or NO_PMD
  with the address, the first error holds, and Linux's write-back clears it
  and lowers the line;
- a no-write page is read, and a write to it faults and leaves RAM as it
  was. A no-read page takes the device's writes;
- the translation function and its NO_TTBR, NO_PMD, NO_PTE, READ and
  WRITE codes, TTBR 1, and a disabled stream;
- bypass with and without support;
- the lock and a reset;
- a snapshot;
- a device write is a write to the RAM region, so the CPU's watch sees it;
- a window needs RAM mapped from a file;
- a virtio-blk device on a virtio-mmio transport behind the DART reads
  and writes sectors with its rings and buffers at bus addresses that only
  the tables turn into RAM.

One test of the transport checks that it offers `VIRTIO_F_ACCESS_PLATFORM`
and keeps the bit from its device. `cargo test -p vmlab-hv-vmm --lib --
apple`: 23 passed, of which 1 is new. It checks that the machine places
the test DART and its device, outside the ADT, on RAM from a file.

### Seam: a virtio-mmio test device behind a DART in a test tree does DMA through it

`linux_does_dma_through_the_test_dart_from_a_virtio_blk_device_behind_it`
(`s1_apple.rs`) runs a release build of vmlab-hv at `26fa0c21` (the
merge of `next`, with the test DART at its address beside Z8's test
coprocessor) through `just asahi-z9`. It uses `cpu_model = "apple-m1"`, 1
vCPU, and m1n1 with a 16K Linux and the test tree:

```
[    1.297260] platform 710014000.virtio: Adding to iommu group 0
[    1.299962] apple-dart 710010000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, bypass forced: 0, AS 32 -> 36] initialized
[    1.346044] virtio_blk virtio0: [vda] 2048 512-byte logical blocks (1.05 MB/1.00 MiB)
== the IOMMU groups ==
DMA 710014000.virtio
== the checksums ==
f927feeb25891575a0072e97f7f2d548625472545bcdaad8387aa3c1dbeeb402  /a
f927feeb25891575a0072e97f7f2d548625472545bcdaad8387aa3c1dbeeb402  /b
same
 54:          0      AIC 66410 Level     apple-dart fault handler
 73:        129      AIC 66411 Level     virtio0
```

The same test passed before the merge at `9a496604`, with the DART at
`0x7_1000_0000`.

The shell came 2.0 s after the start. The device is in an IOMMU group of
type DMA. Its bus addresses are in the DART's 32-bit aperture, and RAM
starts at 32 GiB, so every buffer the device reached went through the
tables. The shell wrote 1 MiB of random bytes with `oflag=direct`,
flushed the buffers, and read them back with `iflag=direct`. The two
checksums are equal. The DART logged no translation fault, its interrupt
did not fire, and the transport took 129 interrupts. Result: 1 passed, 0
failed.

## Findings

- **F1. A no-read page is a write-only buffer.** The first run of the
  seam left out of the TLB the pages with bit 8. Linux sets that bit on a
  buffer that the device only fills (`DMA_FROM_DEVICE`, here the reads of
  `dd iflag=direct`). The result was NO_PTE faults at `0xffff4000` and a
  checksum that differed. Such a page is now in the window, writable, and
  a unit test covers it.
- **F2. The tree of the J274 has DARTs that the machine lacks.** With the
  DART driver built in, Linux probes the DART nodes of `t8103.dtsi` at
  addresses where no device answers, and reads zeros there (T3):
  `681008000`, `682008000` and `683008000` (the PCIe DARTs) come up with
  "pagesize 1", and `235004000` fails with -12. Nothing uses them in this
  stage. The cards that model those masters (K6, K8) place their DARTs
  (`dart::Dart` at the address of the tree). Until then a tree for a
  kernel with `CONFIG_APPLE_DART` gets these lines.
- **F3. Apple RAM is a shared memfd.** The window maps RAM pages again,
  and anonymous private memory cannot be mapped twice. `MADV_HUGEPAGE`
  keeps the huge pages that anonymous RAM had on helios (`shmem_enabled`
  is `advise`). The speed check below compares the two.

## Speed (the bench pin of #1205)

The card changes no path of `virt` and nothing that the aarch64 boot row
of the bench runs (`debian-13` on `virt`). It does change the RAM of the
Apple machine and adds two devices to it. So the check follows Z7: the
time from the start of vmlab-hv to the initramfs shell of a G1 kernel at
1 vCPU, pinned to the bench's CPUs (`taskset -c 14-15,30-31`). It uses
release builds of `next` at `3ee527f8` (the base of this card) and of
this card at `9a496604`, alternating, five rounds, with a script under
`b1466` on helios that is not committed:

| Build | Z2's shell (s) | Median |
|---|---|---|
| base | 2.09, 2.09, 2.09, 2.09, 2.09 | 2.09 |
| branch | 2.08, 2.09, 2.09, 2.09, 2.09 | 2.09 |

The load average on helios was 17 (the work of other cards). The two
builds are the same within the resolution of the script, so the memfd RAM
with huge pages costs nothing that this boot shows. The boot of Z9's seam
to its shell took 2.1 s.

## Shared interfaces changed

- `vmlab-hv-devices`: the new module `apple::dart` (`Dart`, `Window`,
  `Tlb`, `Page`, `Fault`, the register constants), and
  `virtio::mmio::VirtioMmio::with_access_platform` and `F_ACCESS_PLATFORM`.
- `vmlab-hv-vmm`: `apple::map::TEST_DART`, `TEST_DART_IRQ`,
  `TEST_VIRTIO`, `TEST_VIRTIO_IRQ`, `apple::TEST_STREAM`,
  `apple::TEST_DISK_SIZE`. Apple RAM is a shared memfd.
- `scripts/asahi-linux.sh` takes the stage `z9`.

## Open

- The real DARTs of the T8103 at their addresses come with their masters
  (USB in Z14, PCIe in Z21).
- Resolved by card #1583. Apple M1 snapshots store the 1 MiB test disk in
  the machine state. The asset-free test
  `test_disk_rewinds_through_the_control_socket_and_survives_legacy_restore`
  writes through virtio-blk, saves over the control socket, overwrites the
  sector, restores, and reads back the original data. It also restores a
  snapshot with the pre-#1583 section set and reads back the latest data.
  Restoring such a snapshot logs that the current disk contents are kept.

## Sources read

W4, Linux v6.18: `drivers/iommu/apple-dart.c` (the registers of the T8020
family, `apple_dart_hw_t8103`, the reset at probe, the stream command, the
fault handler and its codes, the domain types) and
`drivers/iommu/io-pgtable-dart.c` (the TTBR, the levels of a 16K granule,
the bits of an entry, what map and unmap write), and `t8103.dtsi` (the AIC
node, the free addresses and interrupts). W2, m1n1 v1.9.9 (MIT):
`src/kboot.c` (`dt_transfer_virtios`). The VIRTIO 1.2 specification, §6.1.
Read for facts, nothing copied. No Apple file, no Apple device tree, and
no QEMU source.
