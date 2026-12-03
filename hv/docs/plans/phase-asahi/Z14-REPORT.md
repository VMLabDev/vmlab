---
slug: phase-asahi-z14
kind: verification
created: 2026-12-01
card: 1482
---

# Z14 of phase asahi: the DWC3 host and a USB network function

The verification report of row Z14 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commits of the branch `card-1482`, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **N18, the DWC3 host of each type C port** (`vmlab-hv-vmm/src/apple.rs`,
  `usb_port`): the xHCI core of phase raspi behind the DWC3 front end of
  `raspi:RG4` (`usb/dwc3.rs`), at the `dwc3-core` block of
  `usb@382280000` and `usb@502280000` of mainline's `t8103.dtsi` (W4 at
  `7cd8495c`), 0xcd00 long, on AIC IRQs 777 and 857. The xHCI core's
  tablet is taken out: on the Mac nothing is plugged in until the
  description says so. E: Linux's `dwc3` core in host mode and
  `xhci-plat`. D: the release and the parameters of the core
  (`GSNPSID`, `GHWPARAMS`) are those of RP1's (no open text gives the
  Apple core's), the core is host only where the real one is dual-role,
  and the `dwc3-apple` block at +0xcd00 is not decoded (no guest of this
  card touches it).
- **N18, the two DARTs of each controller**: `dwc3_<n>_dart_0` and
  `dwc3_<n>_dart_1` at `0x3_82f0_0000`, `0x3_82f8_0000`, `0x5_02f0_0000`
  and `0x5_02f8_0000`, the DART of card Z9 with bypass, the two of a port
  on one AIC interrupt (781 and 861) that is high while either drives it.
  The xHCI core does every DMA through stream 0 of the first DART: its
  memory is the DART's window (Z9's K1 wrapper), so with the stream off it
  reaches nothing, and a write that the tables do not map is dropped and
  reported. E: Linux's `apple-dart`, which puts each controller in a
  domain of type DMA with both DARTs. D: what reaches RAM through the
  second DART's stream 1, which the tree names and Linux programs: no
  device is behind it here, and no open text says which master is.
- **N20, a USB network function**: a NIC of the description with the
  model `lan7800` or `lan9514` is a USB adapter in a type C port, the
  first in port 0 and the second in port 1, in the first USB 2 root port
  of the xHCI core (a high-speed device). The functions are those of
  `raspi:RG5` (`usb/net`), on the switch socket (`stream`). Other NICs
  stay virtio-net on virtio-mmio (Z7). E: Linux's `lan78xx` (the seam)
  and, by the same standard requests, `smsc95xx` (unit test only).
- **Snapshots and reset.** Each DART, each xHCI core and each front end
  is a section of its own (`apple/dart-usb<n>-<m>`, `apple/xhci<n>`,
  `apple/dwc3-apple/xhci<n>`), in that order, so that a restore has the
  tables before the controller reads its rings. A reset of the machine
  resets them; an adapter stays plugged in.
- **The poll.** The machine's events thread polls both xHCI cores each
  millisecond, which resumes the transfers that a device NAKed: the
  network function's receive among them.
- **P7 for the row.** `tests/asahi/linux-z14.config` (the DART with
  strict invalidation, the DWC3 core in host mode, `xhci-plat`,
  `lan78xx`, `smsc95xx`, and the network stack) over the configurations of
  Z5, the stage `z14` of `scripts/asahi-linux.sh` with the initramfs of G1
  and the udhcpc script of Z7, and the test tree (below).
  `asahi-g1.sh` builds it for `ci::hv-gate`, which hands it to the seam as
  `VMLAB_HV_TEST_APPLE_Z14_LINUX`. `just asahi-z14` in `hv/` builds the
  inputs and runs the seam.

### The test tree

Linux 6.18.36, the kernel that P7 pins, has no DWC3 node in `t8103.dtsi`
and no `dwc3-apple` glue driver; mainline at `7cd8495c` has both, with the
type C PHY driver `atc.c` that the glue needs (Z13's F2). So the stage
`z14` adds to the tree of the J274, under `/soc`, the nodes of mainline
with two differences: the DWC3 is `"apple,t8103-dwc3", "snps,dwc3"` with
`dr_mode = "host"`, which the generic DWC3 core of 6.18 binds, and it has
no `phys` and no `resets`. Each DWC3 and each DART is in the power domain
of its port, `ps_atc0_usb` or `ps_atc1_usb` of the second power manager
at `0x2_3d28_0000`, as in mainline. The power domains have no phandle in
6.18's tree, so the script gives each one, and each DART, the next free
phandle. m1n1 keeps both DWC3 nodes: the first `reg` of each ADT
`usb-drd<n>` node (Z13) is the DWC3's address (`dt_disable_missing_devs`).

## The proofs of the row

### P3

Unit tests in `just ci::check`:

- `vmlab-hv-vmm/src/apple/tests.rs`,
  `each_type_c_port_has_a_dwc3_whose_xhci_does_dma_through_its_first_dart`:
  both DWC3s answer at their addresses with the DWC3 release and both
  DARTs of each with a 16K page and bypass; a LAN7800 of the description
  is connected in port 0's first USB 2 root port and nothing else is; the
  controller started as Linux starts it with rings in RAM reaches nothing
  while its stream is off; with the stream in bypass a No Op command
  completes with success in RAM; with the stream translating through
  tables that map a second segment table and not its event ring, the port
  status change of a port reset is dropped, the DART holds the fault with
  its address, the shared interrupt 781 is high, the second DART reports
  nothing, and the write-back lowers the line; a reset of the machine
  resets the DART and the controller and keeps the adapter.
- `a_usb_nic_is_an_adapter_in_a_type_c_port_and_three_are_refused`: two
  USB NICs fill both ports, a third, one on `stream_vnet`, and one of a
  model that is neither USB nor virtio are refused by name.
- `usb/net/tests.rs`, `both_functions_take_set_address` (F1), and
  `usb/dwc3.rs`, `a_named_front_end_has_its_machine_in_its_section`.

### The seam: a lease and 100 MiB each way

`linux_gets_a_lease_and_moves_100_mib_each_way_through_a_usb_network_function_on_the_dwc3`
in `s1_apple.rs`, run on helios with `cargo test --release -p
vmlab-hv-tests --test s1_apple usb_network_function` against the inputs of
`asahi-m1n1.sh` and `asahi-linux.sh ... z14` (commit `db79521d`): the 16K
Linux 6.18.36 at EL2 on `apple-m1`, 2 vCPUs, a LAN7800 with the MAC
`52:54:00:12:34:56` on the switch socket of the test, whose peer is the
DHCP server and the TCP endpoint of `vmlab_hv_tests::tcp_peer`. Exit 0, 1
passed, 12.5 s.

- Both DWC3s bind behind their DARTs, each controller in an IOMMU group
  of its own, and the first enumerates the adapter:

  ```
  apple-dart 382f00000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, bypass forced: 0, AS 32 -> 36] initialized
  platform 382280000.usb: Adding to iommu group 1
  xhci-hcd xhci-hcd.1.auto: irq 61, io mem 0x382280000
  usb 3-1: new high-speed USB device number 2 using xhci-hcd
  lan78xx 3-1:1.0 eth0: Link is Up - 1Gbps/Full - flow control rx/tx
  ```

- busybox's udhcpc gets the lease from the peer, 3.4 s after the start of
  the machine, and the peer acknowledged it to the adapter's MAC:

  ```
  udhcpc: lease of 10.42.0.50 obtained from 10.42.0.1, lease time 3600
  ```

- Up: 100 MiB from `/dev/urandom` in the guest, through busybox's `nc` to
  the peer's sink: 1.9 s (52.6 MiB/s), the sink's SHA-256 is the guest's
  (`7faec494...`). Down: the peer's 100 MiB source through `nc` into
  `sha256sum` in the guest: 2.0 s (50.0 MiB/s), the guest's SHA-256 is the
  source's (`e8b77f00...`). The peer dropped no segment for a wrong IPv4
  or TCP checksum, which the LAN7800 inserted.
- `/proc/interrupts`: 16,426 on `xhci-hcd:usb3`, none on the fault
  handler of any DART. Every buffer that the controller reached was at a
  bus address of the DART's 32-bit aperture while RAM is at 32 GiB, so it
  went through the tables.
- The log of vmlab-hv has no undefined register or instruction.

### Split command-ring abort under load (#1592)

The xHCI core used to reload the command dequeue and cycle from the
programmed CRCR base when the upper dword of an abort reached it. The low
dword had already stopped the command ring. A doorbell could then replay
completed commands from the base. After a wrap, the stale cycle could
instead leave the controller waiting at the base with a Stop Endpoint
command pending. The upper dword now updates only the upper dequeue
address bits, preserving the live lower address and consumer cycle.

The device tests hold the stopped ring between the two register writes and
exercise both paths. The first blocks a bulk transfer in the backend and
checks that restarting the command ring produces the Stopped Transfer
Event and the Stop Endpoint completion in order. The second wraps the
command ring before the abort and checks that it still consumes the new
Stop Endpoint command with cycle 0. On helios, the replay test failed
against the pre-fix controller. Both tests passed with the fix at
`a23b6f3b57` using `cargo test --release -p vmlab-hv-devices command_ring_abort`
(exit 0, two passed).

The earlier Fedora serial logs from #1588 captured the timeout and the
mismatched completions on separate boots. The mismatch followed an
ANS2-path soft lockup by 0.38 guest seconds. Those logs contain no CRCR
trace, so they do not establish whether abort recovery preceded either
failure. The optional `vmlab_hv_devices::usb::xhci=trace` filter now logs
command fetch and completion addresses, aborts, event dequeue updates and
platform interrupt assertions.

On helios the Z14 initramfs test passed on CPUs 24–27, with 100 MiB
verified in each direction and no bad checksums. Fedora on the same four
CPUs repeatedly reset at the boot watchdog before Linux. On CPUs 0–11 it
verified both 100 MiB transfers and the USB replug without either xHCI
message, then the full acceptance case failed after snapshot restore
when the agent port closed. The focused
`fedora_asahi_usb_transfers_at_the_dwc3` case exercises the transfer and
replug without the snapshot and reboot steps.

The first traced repeat with the fixed controller on CPUs 0–11 hit
`nvme nvme0: Reset failure status: -62` and stalled waiting for its root
disk before the agent answered. The trace prefix had 80 command fetches
and 80 completions, including 20 Stop Endpoint commands. It showed no
command-ring abort and at most 3 of 512 event entries occupied when a
command completion was written. This boot is excluded from the completed
USB runs.

Twenty fresh Fedora boots completed the focused USB test on helios using
the release controller and test built at `a23b6f3b57`. The runs used
`taskset` with CPU lists 12–31, 0–15 or 8–31 and overlapped other boots
or merge-bar work. Each verified the hashes of 100 MiB in each direction
and checked that the LAN7800 leased again after a replug. The successful
runs took 167–406 seconds each. Their guest logs contained zero Stop
Endpoint timeouts and zero mismatched command completions. The host
traces paired all 1,998 command fetches with completions by address,
including 492 Stop Endpoint commands. Peak event ring occupancy at
command completions was four entries. No successful run performed a
command-ring abort. The device tests cover that sequence.

Two additional attempts failed. Run 6 reached the agent and received a
lease, then its upload connection failed with `No route to host` before
the transfer completed. Run 16 exited before the agent answered when a
guest reset could quiesce only seven of eight vCPUs. Both attempts were
replaced. Run logs and the successful runs' ring traces and guest logs
are under `/home/vmlab/src/stc/b1592/wide-*/` on helios.

### The seams of the stages before

The machine now decodes the DWC3s and their DARTs on every boot, and its
snapshot has their sections, so two seams of the stages before ran again
on helios at `db79521d`, with the z13 kernel of `asahi-linux.sh ... z13`
as the 16K kernel: Z13's `linux_reports_a_device_on_each_type_c_port`
(m1n1 drives the I2C bus, both port controllers and both PHYs with no
error, and Linux reports both ports) and Z5's
`linux_with_16k_pages_reaches_the_shell_at_el2_on_8_vcpus_and_restores_a_snapshot_under_load`.
2 passed. The bench below boots the z5 kernel to its shell 20 times on
the branch.

## U4: a distribution kernel with the absent devices

U4 is not settled by a distribution boot in this card: a distribution
starts from its disk through U-Boot, and U-Boot reaches the disk only
through the NVMe controller of Z11 (M7), which is not built. What this
card did settle:

- **The tree of the J274 with absent hardware does not stop a boot.**
  With Linux 6.18.36 and the full tree of the J274 (less the `gpu` alias,
  Z2) the devices that the machine lacks fail their probe or wait, and the
  boot goes on to the shell in 1.7 s of guest time: `apple-dart
  235004000.iommu: probe ... failed with error -12`, the three PCIe DARTs
  come up with "pagesize 1" (Z9's F2), and the power manager's
  `sync_state()` waits on the consumers that never bind (the GPU, the
  audio, the NVMe, the PCIe). None is a timeout that holds the boot.
- **The USB path of a distribution kernel is not the path of this card.**
  A distribution kernel follows mainline: its tree has the `dwc3-apple`
  glue and the type C PHY (`apple,t8103-atcphy`, all five blocks), with
  `phys` and `resets` on the PHY. m1n1 v1.9.9 copies the PHY's fuses and
  tunables from the ADT `atc-phy<n>` node into that tree
  (`kboot_atc.c`); our ADT has neither, so m1n1 removes what it added and
  says "Unable to setup ATC tunables ... USB3/Thunderbolt will not work",
  and boots on (read in W2, not run). The PHY driver then probes against
  the three blocks the machine does not decode. So a distribution kernel
  reaches the network of this card only when the machine has the PHY's
  core, `lpdptx` and `axi2af` blocks and the glue's block with what the
  mainline drivers wait on. That belongs with Z16 (F3).
- **The radios, the GPU and the SEP** (X2 to X4) are modules in a
  distribution kernel, bound by their nodes. m1n1 disables a node whose
  ADT node is missing only for `usb@`, `cio@` and `i2c@`; the others stay
  in the tree and their drivers fail at probe. Whether each fails fast or
  times out is for the boot of Z16 to read.

## U7: which distribution image, and how, without Apple's installer

Settled on paper from the installer's own data (read 2026-12-01):

- The Fedora Asahi Remix installer data,
  `https://fedora-asahi-remix.org/installer_data.json`, lists for each
  flavour (KDE, GNOME, Server, Minimal, Fedora 44 and 45) a package
  `<flavour>-<date>.zip` under `https://fedora-asahi-remix.org/os/`
  (Fedora 44 Minimal of 2026-12-01: 1,185,543,973 bytes). Each package
  has three partitions: `EFI` (FAT, 500 MiB, from the zip's `esp/`
  directory), `Boot` (`boot.img`, 1 GiB) and `Root` (`root.img`), and
  names `m1n1.bin` as its boot object and `m1n1/boot.bin` as the next.
- What the installer adds that is Apple's: an APFS container with a stub
  macOS, iBoot and the boot policy that runs m1n1 as stage 1, and
  `copy_firmware: true`, which puts the vendor firmware it extracts from
  macOS (Wi-Fi, Bluetooth and others) into the ESP. All of it is absent
  by D1: the boot stage of the machine stands in for iBoot (B2), and P7's
  m1n1 is stage 1.
- So the image is a GPT disk with the three partitions of the package
  written as they are, the ESP without `vendorfw`, booted by P7's m1n1
  with U-Boot as its payload, which finds the ESP on the NVMe disk (Z11)
  and starts GRUB from it. The minimal flavour is the smallest. The
  installer data lists only the newest three builds of each flavour, so a
  pin by URL and sha256 (P7) needs a copy in the CI cache, not the URL
  alone (F4).

## Findings

- **F1. The USB network functions stalled SET_ADDRESS.** The functions of
  `raspi:RG5` were built behind the DWC2, where `usb::attached` takes
  SET_ADDRESS from the guest itself; an xHCI core sends it to the device
  with Address Device, and both functions answered with a stall, which
  Linux reported as "Device not responding to setup address" (-71). The
  standard requests of `usb/net` now take it. The first run of the seam
  found it.
- **F2. The power states of the type C ports are in the second power
  manager.** `ps_atc0_usb` and `ps_atc1_usb` of the Linux tree are at
  0x98 and 0xa0 of `0x2_3d28_0000`, which the machine models as
  `pmgr_mini`. Z13's `devices` table gives m1n1 the same offsets in the
  first power manager (its `ps-regs` triple is that block). Each block
  shows the requested state as the actual one, so neither guest notices.
- **F3. A distribution reaches USB through mainline's glue and PHY.**
  See U4. Linux 6.18, the kernel of P7, has neither; the network of this
  card is reached with the generic DWC3 binding of the test tree.
- **F4. The distribution packages are rotated.** See U7.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the z5
kernel (the 16K Linux of G1, no USB driver) on `apple-m1`: release builds
of `next` at `194de22e` (the base of this card) and of this card,
alternating, five rounds, helios at a load average of 21 to 30 (other
cards' jobs ran). The time is from the start of the process to `asahi
init: shell` in the serial log, polled every 20 ms (`b1482/bench.py` on
helios, not committed).

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.13, 2.13, 2.19, 2.18, 3.06 | 2.18 | 5.80, 6.13, 5.57, 5.59, 6.12 | 5.80 |
| branch | 2.11, 2.13, 2.19, 2.21, 2.94 | 2.19 | 5.50, 5.80, 6.66, 6.65, 5.43 | 5.80 |

The medians are the same within 0.01 s. The card adds two devices on the
MMIO bus and a poll of two xHCI cores each millisecond on the events
thread, and no work on a path of compiled code. The aarch64 boot row of
the bench (`bench/run.py --arch aarch64 --suite boot --guest debian-13`)
did not run, as in Z3 to Z13: its inputs are not on helios, and the card
changes nothing of `virt`.

## Shared interfaces changed

- `vmlab-hv-devices`: `usb::dwc3::Dwc3::named`, the front end with the
  machine's name in its snapshot section (`Dwc3::new` keeps `raspi`); the
  standard requests of `usb::net` take SET_ADDRESS (F1).
- `vmlab-hv-vmm`: `apple::map::{DWC3_IRQ, DWC3_DART_1, DWC3_DART_IRQ}`,
  `apple::DWC3_STREAM`. A NIC of the model `lan7800` or `lan9514` on an
  Apple machine is a USB adapter (validation and the ADT's virtio slots
  count the other NICs only).
- `scripts/asahi-linux.sh` takes the stage `z14`; `asahi-g1.sh` builds it
  and `ci::hv-gate` passes `VMLAB_HV_TEST_APPLE_Z14_LINUX`.

## Open

- The `dwc3-apple` block, the type C PHY's other three blocks and its
  tunables, for mainline's drivers and a distribution kernel (F3, Z16).
  Done by card #1529, `Z14-F3-REPORT.md`.
- Dual role (device mode) of the DWC3, and the second DART's master.
- A hot-plugged adapter needs the port controllers' interrupt (Z13's F3).
  Done by card #1555, `Z13-F3-REPORT.md`.
- The vmlab side (declare, describe, a profile) is Z15.

## Sources read

- W4: mainline `arch/arm64/boot/dts/apple/t8103.dtsi` at `7cd8495c` (the
  nodes of the DWC3s, their DARTs and the type C PHYs: addresses,
  interrupts, `iommus`, power domains); Linux 6.18.36's `t8103.dtsi` and
  `t8103-pmgr.dtsi` (no DWC3 node; `ps_atc0_usb` and `ps_atc1_usb`), the
  list of files of `drivers/usb/dwc3` (no Apple glue), and the Kconfig of
  `drivers/net/usb` (`lan78xx` on phylink). Read for facts, nothing
  copied.
- W2: m1n1 v1.9.9 (MIT): `src/kboot.c` (`dt_disable_missing_devs`, the
  order of the tree's preparation, `kboot_boot`), `src/kboot_atc.c`
  (`dt_copy_atc_tunables`), `src/usb.c`. Read for facts, nothing copied.
- The installer data of Fedora Asahi Remix (U7), read as data.
- The xHCI specification 1.2 for the commands and rings of the unit test.
- No Apple file, no Apple device tree, no macOS boot chain (D1, D2, O32).
