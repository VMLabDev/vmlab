---
slug: phase-asahi-z21
kind: verification
created: 2026-12-04
card: 1484
---

# Z21 of phase asahi: the PCIe host and the Broadcom network function

The verification report of row Z21 of `DESIGN.md` (N24, K8; built by the
answer to Q6). The codes are those of the design. Every number is
*measured* on helios on 2026-12-04 at the commits of the branch
`card-1484`, unless it says otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only, or from memory.

- **N24, the PCIe host** (`vmlab-hv-vmm/src/apple/pcie.rs`): the
  `pcie@690000000` of `t8103.dtsi` and the ADT's `apcie`. Its ECAM at
  `0x6_9000_0000` (16 MiB), its core block at `0x6_8000_0000` with a PHY
  per port, a register block per port at `0x6_8100_0000`,
  `0x6_8200_0000` and `0x6_8300_0000` on AIC IRQs 695, 698 and 701, the
  AXI block m1n1 names (a register file), and the two windows: CPU
  `0x6_a000_0000` (512 MiB) is PCI memory at the same address, CPU
  `0x6_c000_0000` (1 GiB) is PCI `0xc000_0000`. Each port has a root port
  on bus 0 (its type 1 header, a PCI Express root port capability and the
  DesignWare words m1n1 writes from 0x700, writable while `DBI_RO_WR`
  allows), a bus of its own behind it, PERST#, the link that comes up on
  `PORT_LTSSMCTL` when a function is behind it and stays down on an empty
  port, `PORT_INTSTAT` with its mask and the INTx levels, and the RID to
  SID table. E: m1n1's `pcie_init` and Linux's `pcie-apple`. D: the root
  port's ID `106b:100c` and the 16 entries of the RID to SID table are
  from memory; entries 16 to 63, which Linux probes, read as zero and
  ignore writes.
- **N24, message interrupts**: a write of the function to the address of
  `PORT_MSIADDR` while `PORT_MSICFG` enables them pulses AIC interrupt
  704 + `PORT_MSIBASE` + the data, of the 32 of the tree's `msi-ranges`.
  The AIC keeps a pulse as an edge latch (`Aic::pulse_irq`) that the
  event read takes, and a masked pulse waits out its mask. E: Linux's MSI
  domain of `pcie-apple` and tg3's MSI test.
- **N24, three DARTs**: `pcie0_dart_<n>` at `0x6_8n00_8000`, n = 1 to 3,
  on AIC IRQs 696, 699 and 702, the DART of Z9 with bypass. The function
  does every DMA through stream 1 of port 2's DART (the tree's
  `iommu-map`, RID `0x300`). E: Linux's `apple-dart`, which puts the
  function in a domain of type DMA.
- **N24, the Broadcom function** (`vmlab-hv-devices/src/nic/tg3/`): a NIC
  of the description with the model `bcm57762` (new in
  `vmlab-hv-proto`) is the BCM57762 at 03:00.0 behind port 2, PCI
  `14e4:1682`, product ID `0x57766001`, on the switch socket (`stream`).
  One 64-bit BAR of 64 KiB, MSI with one vector, the BCM57765 PHY, the
  tagged status protocol, the send, standard receive and return rings in
  host memory, checksum and VLAN offloads, and TCP segmentation (HW TSO
  3). No NVRAM: the device address comes from the tree, which m1n1 fills
  from the ADT's `/chosen/mac-address-ethernet0`. E: Linux's `tg3`. D: no
  MSI-X (F2), the byte-swap modes of `GRC_MODE`, the subsystem ID, and no
  firmware patch (the driver asks for `tigon/tg357766.bin` and goes on
  without EEE).
- **The ADT for m1n1**: `/arm-io/apcie` with `#ports`, its six shared
  blocks and four per port, its power state (`APCIE_GP`, child of
  `APCIE`, in `clock-gates`), the PHY IP tunables it needs, and a
  `pci-bridge<n>` per port with its four tunables, each one entry that
  changes nothing.
- **Validation**: one `bcm57762` NIC at most, on `stream`, with no rom
  and no pci; a q35 or virt machine refuses the model.
- **Snapshots and reset.** The three DARTs, the host (`apple/pcie`, the
  root ports' BARs, link and interrupt state) and the function
  (`apple/bcm57762-<mac>`) are sections in that order, so that a restore
  has the tables before the function reads its rings. A reset puts each
  back to power-on.
- **P7 for the row.** `tests/asahi/linux-z21.config` (the PCIe host with
  MSI, the DART with strict invalidation, `tg3`, the network stack) over
  the configurations of Z5, the stage `z21` of `scripts/asahi-linux.sh`
  with the initramfs of G1 and the udhcpc script of Z7, and the tree of
  the J274 as Linux 6.18.36 has it, whose `pcie@690000000` names the
  ports, the DARTs and `ethernet@0,0` behind port 2. `asahi-g1.sh` builds
  it for `ci::hv-gate`, which hands it to the seam as
  `VMLAB_HV_TEST_APPLE_Z21_LINUX`.

## The proofs of the row

### P3

Unit tests in `just ci::check`:

- `vmlab-hv-vmm/src/apple/pcie/tests.rs`: the core block gives the clock
  and acknowledges each PHY request of m1n1; the link of the port with the
  function comes up, latches `LINK_UP` and raises AIC 701, and an empty
  port stays down; the ECAM holds the three root ports and the function on
  bus 3 once port 2's secondary bus names it; the link capabilities are
  writable only while `DBI_RO_WR` allows; the function's BAR is reached
  through the window, and its message with the data 5 reaches the AIC as
  event 709, and is dropped while `PORT_MSICFG` is off.
- `vmlab-hv-vmm/src/apple/tests.rs`,
  `one_bcm57762_nic_is_the_broadcom_function_behind_port_2_of_the_pcie_host`:
  the validation's refusals, and the three root ports on bus 0 of the
  assembled machine with and without the function.
- `vmlab-hv-devices/src/nic/tg3/tests.rs`, 11 tests: the identity through
  the product ID register; the core reset (the inverted magic, the MAC,
  the NVRAM arbiter, no NVRAM, the boot code's service loop); the PHY and
  its link; a sent frame and its consumer in the status block; checksum,
  VLAN and segmentation requests; a received frame with its return
  descriptor; MSI in one-shot mode; the driver's MSI test after a core
  reset; INTx and its mask; a link change; a snapshot and a reset.
- `vmlab-hv-devices/src/apple/aic/tests.rs`,
  `a_pulse_is_pending_until_the_event_read_takes_it_and_waits_out_a_mask`.

On helios at `7172ee321`: `cargo test -p vmlab-hv-vmm -p vmlab-hv-devices
-- apple tg3 aic`, 132 and 56 passed, 0 failed.

### The seam: a lease and 100 MiB each way

`linux_gets_a_lease_and_moves_100_mib_each_way_through_the_broadcom_function_on_the_pcie_host`
in `s1_apple.rs`, run on helios with `cargo test --release -p
vmlab-hv-tests --test s1_apple broadcom -- --include-ignored` against the
inputs of `asahi-m1n1.sh` and `asahi-linux.sh ... z21` (commit
`ced8146af`, the release `vmlab-hv` of that commit): the 16K Linux
6.18.36 at EL2 on `apple-m1`, 2 vCPUs, a BCM57762 with the MAC
`52:54:00:12:34:56` on the switch socket of the test, whose peer is the
DHCP server and the TCP endpoint of `vmlab_hv_tests::tcp_peer`. Exit 0, 1
passed, 12.25 s.

- m1n1 brings up port 2's link. `pcie-apple` finds ports 0 and 1 down
  (nothing is behind them) and port 2 up, the DART puts the function in a
  domain of type DMA, and tg3 binds it with the tree's MAC:

  ```
  apple-dart 683008000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, bypass forced: 0, AS 32 -> 36] initialized
  pcie-apple 690000000.pcie: Link up on /soc/pcie@690000000/pci@2,0
  pci 0000:03:00.0: [14e4:1682] type 00 class 0x020000 PCIe Endpoint
  pci 0000:03:00.0: Adding to iommu group 0
  tg3 0000:03:00.0 eth0: Tigon3 [partno(BCM57762) rev 57766001] (PCI Express) MAC address 52:54:00:12:34:56
  tg3 0000:03:00.0 eth0: Link is up at 1000 Mbps, full duplex
  ```

- busybox's udhcpc gets the lease from the peer, 3.5 s after the start of
  the machine, and the peer acknowledged it to the function's MAC:

  ```
  udhcpc: lease of 10.42.0.50 obtained from 10.42.0.1, lease time 3600
  ```

- Up: 100 MiB from `/dev/urandom` in the guest, through busybox's `nc` to
  the peer's sink: 1.5 s (66.6 MiB/s), the sink's SHA-256 is the guest's
  (`6544e0ae...`). Down: the peer's 100 MiB source through `nc` into
  `sha256sum` in the guest: 2.5 s (40.0 MiB/s), the guest's SHA-256 is the
  source's (`e8b77f00...`). The peer dropped no segment for a wrong IPv4
  or TCP checksum, which the function inserted, and saw no
  retransmission.
- `/proc/interrupts`: 15,527 on `PCI-MSI-0000:03:00.0 0 Edge eth0`, none
  on the fault handler of any of the three DARTs. tg3's MSI test passed:
  the kernel log has no "Switching to INTx".
- The log of vmlab-hv has no undefined register or instruction.

## Findings

- **F1. The first seam run fell back to INTx** and still passed the
  transfers: tg3 reported "No interrupt was generated using MSI". The
  driver sets `MSGINT_MODE`'s enable once, in `tg3_ints_init`, before the
  chip reset of `tg3_init_hw`, and puts it back after a reset only on the
  5780 class (`tg3_restore_pci_state`). The model's core reset cleared
  every register. It now keeps `MSGINT_MODE`, and the unit test of the
  driver's MSI test runs after a core reset.
- **F2. One MSI vector and no MSI-X.** The real BCM57762 has MSI-X with
  five vectors and receive-side scaling. The model offers MSI only (mark
  D); tg3 probes MSI-X, finds no capability and uses MSI.
- **F3. The boot code's service loop.** tg3 polls `RX_CPU_HWBKPT` for
  `TG3_SBROM_IN_SERVICE_LOOP` before it would patch a 57766's firmware,
  10 ms at each reset when it is absent ("Boot code not ready for service
  patches"). The model reads it as the boot code in its loop.
- **F4. Two empty ports cost the boot about 0.4 s**: `pcie-apple` waits
  for the link of ports 0 and 1, which have nothing behind them, as on a
  board without the Wi-Fi function. The tree of 6.18 enables all three.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of P7's 16K
Linux of Z5 (`asahi-linux.sh ... z5`, whose tree also has the PCIe node,
so the branch's m1n1 now brings up port links) on `apple-m1`, no NIC:
release builds of `next` at `71cd254a7` (the base of this card) and of
this card at `ced8146af`, alternating, helios at a load average of 5.4 to
6.1. The time is from the start of the process to `asahi init: shell` in
the serial log, polled every 20 ms (`b1484/boot.py` on helios).

| Build | 1 vCPU (s) | 8 vCPUs (s) | median, 8 vCPUs (s) |
|---|---|---|---|
| base | 2.09, 2.05, 2.05 | 3.04, 2.98, 2.96, 2.96, 3.08 | 2.98 |
| branch | 2.07, 2.05, 2.05 | 2.94, 2.96, 3.04, 3.06, 2.98 | 2.98 |

No row moves. What the card adds to the boot path: one more word in the
AIC's pending scan (the edge latch) and the host's regions on the bus,
which only the PCIe accesses reach.

## Restore of snapshots saved before Z21 (#1643)

On helios, the release build of `a738cec38` (the first parent of the
`65ebc3154` merge) booted Z5's 16 KiB Linux on J274 with the
`apple-m1` CPU model, two vCPUs and no NIC. The guest wrote
`pre-z21` to `/snapshot-marker` in its in-memory filesystem.
`snapshot_save` saved the running guest to a qcow2 disk. After the old
VM exited, `snapshot_load` on the unmodified `65ebc3154` build failed
with `snapshot lacks section "apple/regs@68c000000"`.

The fixed build loaded that same snapshot. It logged a reset for the
absent AXI register file, each of the three PCIe DARTs, and the PCIe host.
The restored guest shell ran a new command and printed
`restored:pre-z21`. A J274 with a configured BCM57762 still requires
its PCIe sections because that machine description was introduced with
the host.

`apple_m1_resumes_a_snapshot_from_before_the_pcie_host` in
`s1_apple.rs` writes a snapshot with the old device section list,
loads it over the control socket on a fresh VM, and checks the five
reset messages and the resumed Z5 counter.

## Shared interfaces changed

- `vmlab-hv-proto`: `NicModel::Bcm57762`.
- `vmlab-hv-devices`: `apple::aic::Aic::pulse_irq` and the AIC state's
  `edge` (serde default); the module `nic::tg3`.
- `vmlab-hv-vmm`: the module `apple::pcie`; the q35 and virt builders
  refuse `bcm57762`.

## Open

- The lab side: vmlab's J274 board still gives a lab VM the LAN7800 as a
  USB adapter (`src/config/model.rs`, `Board::nic_model`). Moving it to
  `bcm57762` is a change of vmlab's default, not of this row.
- The branch carries a debug commit (`02b098e6b`) that a later commit
  removes; it was pushed before the fix, so it stays in the history.
