---
slug: phase-asahi-z14-f3
kind: verification
created: 2026-12-02
card: 1529
---

# Z14's F3: the type C PHY and the dwc3-apple block for a distribution kernel

Finding F3 of `Z14-REPORT.md` said that a distribution kernel reaches USB
through mainline's `dwc3-apple` glue and `phy-apple-atc` type C PHY
drivers, which need PHY blocks and tunables the machine lacked. Z16's run
of Fedora Asahi Remix showed it: `phy-apple-atc ... Failed to read tunable
apple,tunable-axi2af: -2`, no DWC3, no network (RO7 4). This card models
those blocks and tunables, and Fedora's own kernel now enumerates the USB
network function of Z14 and gets a lease. Every number is measured on
helios on 2026-12-02 at the commits of the branch `card-1529`.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **The PHY's `core` block** (`vmlab-hv-devices/src/apple/atcphy.rs`,
  `AtcCore`), 0x4c000 bytes at `0x3_8300_0000` and `0x5_0300_0000`, a
  register file in which `ATCPHY_POWER_STAT` reads the two sleep bits of
  `ATCPHY_POWER_CTRL` (E, the driver's power-on and power-off), and
  `ACIOPHY_TOP_PHY_STAT` reads lane 0's bit 0 set and bit 23 clear, so the
  BIST of host mode finds the lane ready (E). The AUSPLL command override
  acknowledges a request, the common block reports command-ready and the
  DisplayPort clock reads locked (D: the DisplayPort path, which no guest
  of this card takes).
- **The pipe handler** (`Pipehandler`), until now a plain register file
  (Z13): its lock acknowledgement follows its lock request (E). The PIPE
  mux changes nothing else, because the xHCI core of Z14 has no PIPE
  interface to switch.
- **`lpdptx` and `axi2af`** of each PHY (`0x3_8305_0000`, `0x3_8000_0000`
  and the port 1 equivalents) and **the `dwc3-apple` block** of each DWC3
  (`+0xcd00`, 0x3200 bytes) as register files: `axi2af` takes the
  tunable (E), `dwc3-apple` its link timers (E), `lpdptx` is the
  DisplayPort AUX block (D).
- **The eFuse words** that m1n1 reads for the PHYs' fuses (`0x2_3d2b_c430`
  to `0x2_3d2b_c43f`, a block of 0x4000 at `0x2_3d2b_c000`) read 0 (D: no
  open text gives an M1's fuses, and 0 is a valid code for each field).
- **The tunables in the ADT.** Each `atc-phy<n>` has every tunable that
  m1n1 v1.9.9 requires of a T8103 (`atcphy::ADT_TUNABLES`, 27 properties),
  each one entry at the block's first word with an empty mask: the driver
  reads it and writes nothing. An emulated PHY has nothing analogue to
  calibrate and no open text gives Apple's values. Each property still has
  an entry because m1n1 makes a Linux property only by appending to it,
  and `devm_apple_tunable_parse` fails a missing property with -ENOENT.
  m1n1 also reports `tunable_CIO_CIO3PLL_TOP not found`, which it treats
  as optional.
- **The Linux tree keeps the `atcphy0` and `atcphy1` aliases**
  (`scripts/asahi-linux.sh`, the tree of stage z12 that the Fedora Mach-O
  carries). Card Z12 removed them because m1n1 panicked at an `atc-phy`
  with no `compatible`. Z16 gave the nodes a compatible, and m1n1 copies
  the tunables only through these aliases. The first run of this card
  failed on it: m1n1 said `FDT: Unable to find alias atcphy0` and the PHYs
  still failed with -2 (F1).
- **Snapshots and reset.** Each new block is a section of its own
  (`apple/regs@<address>`), and a reset of the machine clears it.

The DWC3 front end is still host only (Z14's D). Its GHWPARAMS0 says so,
and the core driver prints `dwc3-apple 382280000.usb: Configuration
mismatch. dr_mode forced to host` and continues. That is a notice, not an
error.

## The proofs

### P3, unit tests in `just ci::check`

- `vmlab-hv-devices`, `apple::atcphy::tests`: the power status follows the
  sleep bits; the status registers read what the driver waits for and
  keep it across a write and a reset; the pipe handler acknowledges its
  lock; both blocks keep their state in a snapshot; the ADT form of a
  tunable entry.
- `vmlab-hv-vmm`, `apple::tests::the_type_c_phy_of_each_port_has_the_blocks_and_tunables_of_mainlines_drivers`:
  every required tunable in both ADT `atc-phy` nodes. On the machine's bus,
  for each port: the power-on, lane ready, the pipe handler lock, and
  `axi2af`, `lpdptx` and `dwc3-apple` keeping writes, plus the eFuse words.
  All of it through a save, a reset and a restore.

### The seam S1: Fedora Asahi Remix gets a lease through the type C port

`s1_apple_acceptance.rs` now has RO7 4. The description has a LAN7800 on
the test's switch socket, a USB adapter in type C port 0 (Z14's N20). Its
peer is `vmlab_hv_tests::tcp_peer`, which serves DHCP. The run:
`cargo test -p vmlab-hv-tests --test s1_apple_acceptance -- --nocapture
--test-threads 1 fedora` in `hv/` on helios, the gate's terms (debug test
binary, release `vmlab-hv`), at commit `afe9793c` (`d0120eb0` only
rustfmts it). It used the gate's cached Fedora disk of #1517
(`fedora-44-minimal-202612011600.zip`, kernel
`7.3.4-401.asahi.fc44.aarch64+16k`) and a Mach-O with the gate's m1n1
v1.9.9, the z12 tree with the two aliases and U-Boot 2025.10, which is
what `asahi-g1.sh` now builds. Exit 0, `1 passed`, 271.3 s, agent ready at
91.4 s, every item of Z16 and RO7 4:

```
RO7 4: the guest's log has the lease: ... NetworkManager[841]: <info>  [...] dhcp4 (enu1): state changed new lease, address=10.42.0.50, acd pending
RO7 4: both PHYs and both DWC3s bound with no error line, the adapter on lan78xx behind 382280000.usb, the lease acknowledged at 95.7 s
...
RO7 8: the copy ended with the right sum after the save and after the load
RO7 7, P6: the reboot came back to the agent at 264.5 s, and the file kept its sum
RO7 7: the power-off ended the machine at 271.1 s
```

The test asserts that the peer acknowledged the lease to the adapter's MAC.
It also asserts that NetworkManager's journal in the guest names the
address. No kernel line of `phy-apple-atc`, `383000000.phy`,
`503000000.phy`, `dwc3-apple`, `382280000.usb`, `502280000.usb`,
`xhci-hcd` or `lan78xx` may hold an error word. Both PHYs and both DWC3s
must be bound in sysfs. The adapter's interface must be on `lan78xx` under
`/sys/devices/platform/soc/382280000.usb/xhci-hcd.0.auto/usb1/1-1/1-1:1.0`.
The kernel log of the run:

```
dwc3-apple 382280000.usb: Configuration mismatch. dr_mode forced to host
xhci-hcd xhci-hcd.0.auto: irq 85, io mem 0x382280000
dwc3-apple 502280000.usb: Configuration mismatch. dr_mode forced to host
xhci-hcd xhci-hcd.1.auto: irq 86, io mem 0x502280000
usb 1-1: new high-speed USB device number 2 using xhci-hcd
usb 1-1: Product: LAN7800
lan78xx 1-1:1.0 enu1: renamed from eth0
```

The order of bring-up is the driver's own: the port controller (`cd321x`,
Z13) reports a USB 2 data connection with the port as host, `tipd` sets the
mux to USB, `phy-apple-atc` powers the PHY on, and the role switch starts
`dwc3-apple`. That deasserts the PHY's reset of the DWC3, probes the core,
writes the link timers, switches the PIPE handler under its lock and
starts `xhci-plat`. The keyboard and tablet of Z17 enumerate on the same
port. The log of vmlab-hv has 86 lines and no undecoded access.

## Findings

- **F1. The tree of the gate removed the aliases that m1n1 copies the
  tunables through.** `asahi-linux.sh` deleted `atcphy0` and `atcphy1`
  from the 7.3.7 tree after card Z12's panic. The panic had been gone since
  Z16 gave `atc-phy` its compatible. The script now keeps them.
- **F2. Tunables cannot be empty.** An empty ADT table is valid to m1n1,
  but then it never creates the Linux property, and the driver refuses
  the PHY. So each table has one entry that changes nothing.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the
linux16k image of `asahi-g1.sh` (the 16K Linux of Z5) on `apple-m1`, 8 GiB.
Release builds of `next` at `b5dc0e48` (the base of this card) and of this
card at `afe9793c`, alternating, five rounds, helios at a load average of
about 10. The time is from the start of the process to `asahi init: shell`
in the serial log, polled every 20 ms (`b1529/bench.py` on helios, not
committed).

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.05, 2.06, 2.06, 2.01, 2.05 | 2.05 | 6.37, 5.93, 6.91, 6.20, 6.64 | 6.37 |
| branch | 2.05, 2.06, 2.05, 2.02, 2.03 | 2.05 | 5.50, 6.91, 6.23, 6.36, 6.87 | 6.36 |

Base and branch are the same within the spread. The card adds blocks on
the MMIO bus that this boot does not touch, and changes no path of
compiled code. The aarch64 boot row of the bench did not run, as in Z3 to
Z16: its inputs are not on helios, and the card changes nothing of `virt`.

## Shared interfaces changed

- `vmlab-hv-devices`: the module `apple::atcphy` (`AtcCore`,
  `Pipehandler`, `adt_tunable`, `ADT_TUNABLES`, `EFUSE`).
- `vmlab-hv-vmm`: `apple::map::{ATC_CORE, ATC_LPDPTX, ATC_AXI2AF}`. The
  pipe handlers are `Pipehandler` instead of `RegisterFile`, under the
  same section names.
- `scripts/asahi-linux.sh` keeps the `atcphy` aliases of the z12 tree.
- `s1_apple_acceptance.rs` has a LAN7800 and the test peer, and RO7 4.

## Open

- Dual role (device mode) of the DWC3, the second DART's master, and the
  port controllers' interrupt for a hot-plugged adapter (Z14's Open).
- USB 3 on the PHY: the xHCI core's SuperSpeed root ports have no device
  and no PIPE link. A USB 2 adapter is all that a description can plug in.

## Sources read

- W4: Linux mainline `drivers/phy/apple/atc.c`, `drivers/usb/dwc3/
  dwc3-apple.c`, `drivers/soc/apple/tunable.c`, `drivers/usb/typec/tipd/
  core.c` (the `cd321x` mode and role handling), and
  `arch/arm64/boot/dts/apple/t8103.dtsi` and `t8103-jxxx.dtsi` (the PHY's
  five blocks, the `atcphy` aliases, the connector graph).
- W2: m1n1 v1.9.9 (MIT) `src/kboot_atc.c` (the ADT tunables it requires,
  their form, the eFuse words of the T8103, the aliases).
- Read for facts, nothing copied. No Apple file, no Apple device tree and
  no macOS boot chain (D1, O32).
