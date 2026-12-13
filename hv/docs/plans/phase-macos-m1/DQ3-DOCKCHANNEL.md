---
slug: phase-macos-m1-dq3-dockchannel
kind: design
created: 2026-12-08
card: 1762
---

# DQ3 of phase macos-m1: the DockChannel UART in the open drivers, and what a model of it needs

A paper check for the decision DQ3 (thread 2, post 393, PL8): model the
DockChannel UART or not. It follows Q3 of `MS1-REPORT.md`. The codes of
`DESIGN.md` hold. This note adds `DS` (a source), `DR` (a register), `DI`
(an interrupt fact), `DK` (a part of a model), `DU` (an unknown) and `DO`
(an option).

It adds no feature code. No Apple file was downloaded, opened or handled,
and nothing was run on helios but the merge bar. Every fact is *measured*
on 2026-12-08 in the public texts of "Sources", unless it is marked
*inferred* or *est.*. Nothing of a source is copied: the note gives
offsets, bit numbers and names of files, nodes and properties (V6, MD2,
`asahi:D3`). The names that the XNU source gives its registers are not in
git: they are in factory memory, entry 689.

## The answer in short

- **Open drivers describe it.** Four open texts give the registers of the
  DockChannel block, and two of them drive the UART instance of the M1:
  m1n1 (DS1) and the published XNU serial code (DS5). The two others, the
  Asahi Linux fork (DS3) and OpenBSD (DS4), drive another instance of the
  same block on the M2 and agree on every offset they share.
- **The four pages that MS1 saw are the published start of that driver.**
  Each of the four first accesses of `MS1-REPORT.md` is one step of the
  published console start: the interrupt control, the drain period, the
  free-space count and one read at the far end of the FIFO.
- **Why MS1 printed nothing, by these texts.** The model answered 0 for
  the free-space count. To the driver that is a full FIFO, so it sends no
  byte.
- **A model is small.** The part that the kernel used at MS1, output by
  polling, is 1 unit (S). Input and the interrupt are 1 more unit, built
  only if the tree of the J274 asks for them (DU1). Mainline Linux and
  U-Boot have no driver and do not need the device.
- **What no open text gives** is in DU1 to DU6. None of them stops the
  output part.

## Sources

| Code | Text | Version read | Licence | What it gives |
|---|---|---|---|---|
| DS1 | m1n1 (T2): `src/dockchannel_uart.c` (158 lines), `src/dockchannel_uart.h`, and its use in `src/startup.c`, `src/iodev.c`, `src/uartproxy.c` | tag `v1.9.9` (`80954151`) | MIT | A polled driver for `/arm-io/dockchannel-uart` as a second console of m1n1: four registers. |
| DS2 | m1n1 (T2), the Python client: `proxyclient/m1n1/hw/dockchannel.py` (120 lines), `proxyclient/m1n1/trace/dockchannel.py`, `proxyclient/experiments/dockchannel_irq.py`, `proxyclient/experiments/mtp.py`, `proxyclient/m1n1/hv/__init__.py` (`setup_adt`) | tag `v1.9.9` | MIT | The layout of the whole block by pages, the interrupt registers, the thresholds, the data registers of each width. |
| DS3 | The Asahi fork of Linux (T4, `asahi:W5`): `drivers/soc/apple/dockchannel.c` (404 lines), `include/linux/soc/apple/dockchannel.h`, `drivers/hid/dockchannel-hid/dockchannel-hid.c` (1,217 lines), `drivers/soc/apple/Kconfig`, `arch/arm64/boot/dts/apple/t8112.dtsi`, `t8103.dtsi` | branch `asahi` at `201be96df565` of 2026-11-16 | GPL-2.0-only OR MIT (the two driver files), GPL-2.0+ OR MIT (the trees) | The FIFO with interrupts, the interrupt block as an interrupt controller with 32 lines, the binding. |
| DS4 | OpenBSD (T5, `asahi:W7`): `sys/arch/arm64/dev/apldc.c` (1,528 lines) | `master` at `5a490adc7a60` of 2026-12-07 | ISC | A second text for the same registers. |
| DS5 | The XNU source (T3): `pexpert/arm/pe_serial.c`, `pexpert/pexpert/arm/dockchannel.h`, `osfmk/arm/arm_init.c`, `osfmk/console/serial_protos.h` | tag `xnu-8796.141.3` | APSL 2.0, facts only (MD2) | What the kernel of 13.5 does with the block, as far as the published text says: which registers, which properties of the node, which boot words. |
| DS6 | The Asahi documentation (T1): `docs/hw/soc/memmap.md`, `docs/sw/m1n1-hypervisor.md`, `docs/sw/kernel-config.md` | `91f1406` of 2026-11-24 | documentation | The two `reg` ranges of the node on the M1. No page describes the registers. |

Looked at and found empty:

- **Mainline Linux** (`torvalds/linux` at `36727e33dc6a` of 2026-12-07):
  `drivers/soc/apple/` has no DockChannel file. The driver is in the Asahi
  fork only.
- **U-Boot** (`u-boot/u-boot` at `ece349ade297`): `arch/arm/mach-apple/`
  and `drivers/serial/` have no DockChannel file. Its console on these
  machines is the Samsung-type port (`serial_s5p.c`).
- **The Linux trees of the M1**: `t8103.dtsi` of DS3 has no DockChannel
  node. Linux on the M1 never touches the block, which is why `asahi:`
  left it out ("Not in the minimum").

## The node and its names

- **Apple's tree.** `/arm-io/dockchannel-uart`, with no `compatible`
  (`MC2-REPORT.md`, MU6). DS1 opens the same path and takes the first
  range of `reg` as its base. DS5 finds the node by its name, not by a
  `compatible`, which fits a node that has none. DS5 requires exactly two
  ranges in `reg`: the first is the FIFO, the second is the interrupt
  block. The experiment of DS2 reads them in the same order.
- **The ranges on the M1** (DS6): range 0 is `0x2_3d12_8000` to
  `0x2_3d13_8000`, range 1 is `0x2_3d10_c000` to `0x2_3d10_c018`. Both lie
  inside range 23 of the power manager's node, so the map of the model has
  to let the DockChannel win over a power manager register file there
  (DK4).
- **The properties that DS5 reads** on the node: `reg`, `interrupts`,
  `max-aop-clk`, `enable-sw-drain` and `dock-wstat-mask`. Which of them
  the tree of the J274 has is DU1.
- **The Linux binding** (DS3) is a name of the Asahi project for its own
  trees: `apple,dockchannel`, with `apple,t8112-dockchannel` before it, on
  a node `fifo@24eb14000` with the range `irq`. A child
  `apple,dockchannel-hid` has the ranges `config`, `data`, `rmt-config`
  and `rmt-data`, two interrupts `tx` and `rx` of the parent, and
  `apple,fifo-size`. That node is the keyboard and trackpad coprocessor of
  the M2 (`/arm-io/dockchannel-mtp` in Apple's tree, by DS1 and DS2), not
  the UART. DS4 binds to `apple,dockchannel` and
  `apple,dockchannel-hid` too.
- **Against `MC2-REPORT.md`.** None of the 85 `compatible` strings of the
  J274 tree is a DockChannel string, and the report names one DockChannel
  node, the UART. So the J274 needs one instance, the UART, and the HID
  protocol of DS3 and DS4 is no part of a model. The string `dock,usb-c`
  of the report belongs to no driver read here.

## The register layout

By DS2 the block is a set of 16 KiB pages: one page of global registers,
up to six pages of interrupt registers, then four pages for each channel.
The four pages of a channel are a configuration page and a data page for
each of its two ends. What one end sends, the other end receives.

*Inferred* from DS2 and DS6 together: the block of the M1 starts at
`0x2_3d10_0000`, range 1 of the node is the second interrupt page of DS2's
list, and range 0 is the first channel.

Offsets in range 0. The near end is the end of the main processor.

| Code | Offset | Register | Sources | Behaviour |
|---|---|---|---|---|
| DR1 | `0x0000` | Send threshold | DS2, DS3, DS4, DS5 | The send interrupt is raised when the free space reaches this value. |
| DR2 | `0x0004` | Receive threshold | DS2, DS3, DS4 | The receive interrupt is raised when this many bytes wait. |
| DR3 | `0x0008` | Drain period | DS5 only | A timer of the hardware that empties the FIFO when nobody reads it. The kernel writes it once at the start. |
| DR4 | `0x4004` | Send 1 byte | DS1 to DS5 | A write puts the low byte into the FIFO. |
| DR5 | `0x4008`, `0x400c`, `0x4010` | Send 2, 3, 4 bytes | DS2, DS3 (4 bytes also DS4) | Little-endian. The published kernel code and DS1 do not use them. |
| DR6 | `0x4014` | Free space | DS1 to DS5 | The count of bytes that fit. 0 means full. The kernel masks it with `dock-wstat-mask`, or with `0x1ff` when the tree has no such property. |
| DR7 | `0x4018` | Received count | DS5 only | The low 7 bits are the count of bytes that wait. |
| DR8 | `0x401c` | Receive 1 byte | DS1 to DS5 | A read takes one byte: bits 15 to 8 are the byte, the low bits are a count (8 bits by DS2, 7 by DS4). |
| DR9 | `0x4020`, `0x4024`, `0x4028` | Receive 2, 3, 4 bytes | DS2, DS3 (4 bytes also DS4) | As DR5. |
| DR10 | `0x402c` | Received count | DS1 to DS4 | The count of bytes that wait, as a whole word. |
| DR11 | `0x8000`, `0xc000` | The far end: the same two pages again | DS2, DS3 (`rmt-config`, `rmt-data`), DS5 | The kernel reads the far end's DR8 at `0xc01c` to drop one byte of its own output: once at the start, and later when the FIFO stays full and the tree asks for a software drain. |

Offsets in range 1, the interrupt block.

| Code | Offset | Register | Sources | Behaviour |
|---|---|---|---|---|
| DR12 | `0x00` | Interrupt mask | DS2, DS3, DS4, DS5 | A set bit lets the interrupt through. |
| DR13 | `0x04` | Interrupt flags | DS2, DS3, DS4, DS5 | A read gives the pending interrupts. A write of 1 clears a bit, and the bit stays set while its condition holds (DS2's experiment). |
| DR14 | `0x08`, `0x0c` | Error interrupt mask and flags | DS5 only | The kernel clears both at the start and uses them no further. |

## The interrupts

- **DI1.** One interrupt block serves up to 32 lines (DS3, DS4). Each
  channel has two: bit `2n` is send and bit `2n + 1` is receive for
  channel `n` (DS2). The UART is channel 0: bit 0 send, bit 1 receive. DS5
  agrees: it uses bit 0 for send and clears bits 0 and 1.
- **DI2.** The lines are level interrupts (DS3). The block has one output
  to the AIC.
- **DI3.** The AIC number of the UART's block on the M1 is in no open
  text. DS3 gives 850 for the M2's keyboard instance only, and the
  experiment of DS2 exists to find the number by measurement on a real
  machine with a later AIC. On the model the number comes from
  `interrupts` of the node in the user's tree, as for every device of the
  macOS path (DU2).
- **DI4.** The published kernel code uses the interrupt only when the node
  has `interrupts`. Without it the driver polls. With it the driver
  writes DR1, sets bit 0 of DR12 while it waits for space, and clears the
  bit again.
- **DI5.** DS1 uses no interrupt. It polls DR6 before each byte and DR10
  before each read.

## The four accesses of MS1, read with these texts

`MS1-REPORT.md` lists the first access to four pages. Each is a step of
the published start of the console (DS5), at the offset that DS2 names:

| Address of MS1 | Range and offset | Register | The step |
|---|---|---|---|
| `0x2_3d10_c000` | range 1, `0x00` | DR12 | Clear the interrupt mask and flags. |
| `0x2_3d12_8008` | range 0, `0x0008` | DR3 | Set the drain period. |
| `0x2_3d13_401c` | range 0, `0xc01c` | DR11 | Drop one byte at the far end. |
| `0x2_3d12_c014` | range 0, `0x4014` | DR6 | Read the free space. |

So the unmodified kernel starts this driver as the published text does.
The model answered 0 at DR6, which says that the FIFO is full.

One thing does not fit and stays open (DU3). By DS5 every byte of output
goes to each registered port in turn and waits there until the port has
space. A FIFO that stays full would then hold the kernel at its first
byte, unless the tree turns the software drain on. At MS1 the kernel ran
on to its panic. MS1 also found that the running kernel differs from the
published text for `uart0`.

## A model, by its parts

Sizes in the units of `DESIGN.md` (S is 1 unit, M is 2.5). The line
counts are *est.*, from the Samsung-type port of the model
(`vmlab-hv-devices/src/apple/uart.rs`, 389 lines and 333 of tests).

| Code | Part | Registers | Mark | Size |
|---|---|---|---|---|
| DK1 | Output by polling. A write of DR4 goes to the host stream at once, so the FIFO is always empty: DR6 reads a constant, DR1 to DR3 are stored, a read at DR11 gives 0. DR5 sends its bytes the same way. | DR1 to DR6, DR11 | E with macOS (MS1 touched DR3, DR6, DR11), E with m1n1 (DS1 prints its console there) | about 150 lines and 150 of tests |
| DK2 | The interrupt block as stored registers with no line: DR12 to DR14 keep what is written, DR13 reads 0. | DR12 to DR14 | E with macOS (the clear at the start) | in DK1 |
| DK3 | Snapshot and reset of DK1 and DK2 (MR4). | | | in DK1 |
| DK4 | The machine: the two ranges in the map under the node name `/arm-io/dockchannel-uart` (`apple::model_map`, V4), ahead of a power manager register file on range 23, and the host stream of the bytes. A row of our own tree for the m1n1 path only if the proof uses m1n1. | | | about 60 lines |
| DK5 | Input: a receive FIFO from the host stream behind DR7 to DR10. | DR7 to DR10 | D until a guest reads (DS1 reads it as its proxy port, the kernel as its console input) | about 80 lines with tests |
| DK6 | The interrupt line: DR13 from the two conditions of DR1 and DR2, masked by DR12, to the AIC number of the tree. | DR1, DR2, DR12, DR13 | D until the tree has `interrupts` (DU1) | about 80 lines with tests |

- **DK1 to DK4 are 1 unit (S).** That is the whole of what the kernel
  used at MS1 and of what the published text uses on a node without
  `interrupts`.
- **DK5 and DK6 are 1 more unit (S)**, and by `asahi:D7` they wait until
  a guest exercises them.
- **Proof without an Apple file (S9, C2).** A unit test with made-up
  bytes for each part, and m1n1 as an open guest: DS1 writes its console
  to the DockChannel when the tree has the node, so a boot of m1n1 on a
  tree with that node prints its banner there.
- **Not a part of a model:** the global page and the other interrupt
  pages (no text says what they hold, and MS1 saw no access), the
  channels after the first, the HID protocol of DS3 and DS4, the drain
  timer as a timer, and the far end as a second port. On a real machine
  the far end belongs to the debug hardware.

## Unknowns

- **DU1. The properties of the node in the J274 tree.** Whether it has
  `interrupts`, `enable-sw-drain`, `dock-wstat-mask` and `max-aop-clk`.
  `MC2-REPORT.md` did not list them. The card that builds DK1 reads the
  names with the boot stage's reader by the checklist F5. Names may be
  reported, values may not (V6).
- **DU2. The AIC number** (DI3). From the same read, used at run time and
  not written down.
- **DU3. Whether the running kernel follows the published driver after
  its start** (the paragraph above). The first boot with DK1 under the
  stop mode of P2 shows it: either bytes arrive, or an access outside DR1
  to DR14 stops the boot and names the register. By HM3 such a register
  is then stored and marked TR.
- **DU4. The depth of the UART's FIFO.** DS3 gives `0x800` for the M2's
  keyboard instance. The default mask of DS5 allows 511. The model needs
  only a constant for DR6 that is not 0 under the mask of the tree.
- **DU5. The count in the low bits of DR8**, before or after the byte is
  taken. No text says. It matters for DK5 only, and DS1 and DS3 do not
  read those bits.
- **DU6. Where the kernel's output goes when both ports are registered.**
  By DS5 each byte goes to every registered port, so `uart0` and the
  DockChannel would both print.

## What this means for DQ3

- **DO1. Model it: DK1 to DK4 now, 1 unit, as a card of its own before
  MC6.** Recommended. Every later stage reads the kernel's serial output
  (HM2, and the pass lines of MS1 and MS2), and today that output exists
  only in the kernel's log buffer in RAM. The registers come from four
  open texts that agree, so the part is E and not TR.
- **DO2. Model it inside MN9 (MC7).** The same work later. MC6 would then
  run without serial output and read each stop from RAM, as MS1 did.
- **DO3. Do not model it, and wait for output on `uart0`.** Not
  recommended. MS1 tried the published boot words for `uart0` and got no
  byte, and no open text says when the running kernel would print there.

With DO1 or DO2, row H1 of `DESIGN.md` grows by the 1 unit of DK1 to DK4,
and MN9 stays S if DO1 takes the part out of it. The row V3n (`/defaults`
`serial-device`) can stay as built: m1n1 writes it for the same kernel,
and DS5 registers the DockChannel from the node alone.

## How to read again

```
# Each into an empty directory. Nothing of them is committed.
git clone https://github.com/AsahiLinux/m1n1 && git -C m1n1 checkout v1.9.9
git -C m1n1 grep -il dockchannel
git clone --depth 1 https://github.com/AsahiLinux/docs
grep -rin dockchannel docs/docs
# One file of a large repository, at a commit or tag:
curl -H 'Accept: application/vnd.github.raw' \
  'https://api.github.com/repos/AsahiLinux/linux/contents/drivers/soc/apple/dockchannel.c?ref=201be96df5654336bdcbe1da2103f193d7a0b940'
# The same form for openbsd/src (sys/arch/arm64/dev/apldc.c) and for
# apple-oss-distributions/xnu at xnu-8796.141.3 (the files of DS5).
# A directory listing, for "found empty":
curl 'https://api.github.com/repos/torvalds/linux/contents/drivers/soc/apple'
curl 'https://api.github.com/repos/u-boot/u-boot/contents/arch/arm/mach-apple'
# The facts of DS5 by name: factory memory, entry 689.
```

## Addendum of card #1774: DK1 to DK4 built, DU1, DU3 and DU6 measured

Card #1774 built DK1 to DK4 by DO1 (`vmlab-hv-devices/src/apple/
dockchannel.rs`, the machine in `vmlab-hv-vmm/src/apple.rs`). Its bytes go
to a log of their own beside the serial log (`serial.dockchannel.log`
beside `serial.log`), not to `com1`, because m1n1 also writes its console
there and runs its proxy on `com1`. Our own tree names
`/arm-io/dockchannel-uart` with both ranges, and V4's map checks both.

Every fact below is *measured* on helios on 2026-12-08, as the account
vmlab, by the checklist F5, on the branch `card-1774`, from the boot set of
MS1 read again out of the restore image into `b1774/set`. Names and counts
only (V6). The logs stay on helios under `/home/vmlab/src/stc/b1774`.

- **m1n1 (S9, C2).** m1n1 v1.9.9 on our own tree prints `Initialized
  dockchannel UART at 0x23d128000`, its banner and its device info on the
  DockChannel, beside the same lines on `uart0`, and still reaches
  `Running proxy...` on `com1` (the S1 test
  `m1n1_prints_its_banner_and_runs_its_proxy_which_reads_and_writes_memory`
  with `VMLAB_HV_TEST_APPLE_M1N1`, P4 not run).
- **DU1. The node in the J274 tree** has nine properties: `name`,
  `device_type`, `AAPL,phandle`, `reg`, `interrupts`, `interrupt-parent`,
  `dock-wstat-mask`, `enable-sw-drain` and `max-aop-clk`. It has no child.
  So the tree asks for the interrupt (DI4) and the software drain. V4
  accepts the tree's two ranges at the addresses of DS6. DR6's constant
  `0x1ff` is not 0 under the tree's `dock-wstat-mask` (checked as a yes or
  no, the value not read out).
- **DU3. The kernel follows the published start and then sends nothing.**
  With the stop mode on and `-v serial=3`, and again with `debug=0x8` and
  with `debug=0x14e` added, the kernel's first accesses are, in order: a
  read of DR6, a read and a write of each of DR12, DR13 and the two words
  of DR14, a write of DR3 and a read of DR11 at `0xc01c`. Then it writes no
  byte (no DR4 or DR5 write, no second read of DR6) and stops on the panic
  of MS1 (`lock-regs`, `aperture-count`), at the same place. It makes no
  access outside DR1 to DR14, so no register was added and none is TR. It
  does not touch DR1 either, though the node has `interrupts`.
- **DU6. Where the output goes.** Not measurable at this stop: neither
  port gets a byte before it (`serial.log` and `serial.dockchannel.log`
  are empty). So the pass line of MS1 still has no line on a port, and
  the version line stays where MS1 found it, in the log buffer in RAM.
  The kernel's verbose output can show on the DockChannel only after the
  boot passes `lock-regs` (MD11, the operator's Q1 of `MS1-REPORT.md`).

## Addendum for #2180 (DK5 and DK6)

The sources above leave these choices open. Card #2180 models them as follows.

- **DU4 (DK5), open.** The receive FIFO holds 127 bytes, the largest
  count DR7 can report in seven bits. DR6 still reports 511 bytes free
  on the send side.
- **DU5 (DK5), open.** DR8 returns the count before taking the byte.
  A final NUL therefore has count 1, while an empty FIFO gives count 0.
- **Zero thresholds (DK6), open.** A zero send threshold (DR1) or receive
  threshold (DR2) disables the corresponding condition. Taken literally,
  DR1 would always be satisfied at zero because free space is never
  negative. The boot in DU3 did not exercise this choice. The kernel
  left DR1 untouched and cleared the interrupt mask (DR12).
- **Host socket (DK5), open convention.** To select the DockChannel,
  vmlab must supply a `ports` entry in the machine description with
  `transport` set to `com1`, `name` set to `dockchannel-uart` and
  `socket` set to the host socket path. This moves both directions of
  that socket from the S5L console (`uart0`) to the DockChannel, keeping
  m1n1 proxy traffic separate. Any other `com1` name keeps the socket
  on the S5L console. vmlab does not yet supply the DockChannel entry.
