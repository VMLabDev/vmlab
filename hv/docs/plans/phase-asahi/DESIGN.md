---
slug: phase-asahi
kind: design
created: 2026-11-28
card: 1239
---

# Phase asahi of vmlab-hv: an Apple M1 machine model that boots m1n1, U-Boot and Linux

This document is the design of a machine model of an Apple M1 computer in
vmlab-hv. The guest software is open software only: m1n1, U-Boot and Linux.
Nothing in the repo models Apple silicon today. It is a design: it adds no
feature code and creates no card.

The codes of this document (`D`, `W`, `M`, `B`, `H`, `A`, `E`, `V`, `K`, `C`,
`P`, `G`, `N`, `U`, `R`, `Z`, `Q`) are stable. `S1` to `S8` are the questions
of the card, and each has a section. A code with a prefix is a row of another
design: `3d:` of `../phase-3d-aarch64/DESIGN.md`, `3e:` of
`../phase-3e-aarch64-jit/DESIGN.md`, `v8x:` of
`../phase-aarch64-v8x/DESIGN.md` (card #1235), `raspi:` of
`../phase-raspi/DESIGN.md`. `HV-Dn` is a row of `../vmlab-hypervisor/MAP.md`.
`F1` to `F5` are the CPU features of the list of card #1223.

A number marked *measured* comes from the sandbox of the card or from helios
on 2026-11-28, with the tool in `measure/`. "How to measure again" is at the
end. A fact marked *from memory* is what the author remembers of a public
text, and the card that builds the part checks it first. A number marked
*est.* is an estimate. Sizes: S is one card, M is two or three, L is four to
eight, XL is a phase of its own.

## The decisions of the operator (thread 2, posts 120 to 133)

- **D1.** The guest software is m1n1, U-Boot and Linux. No Apple file takes
  part in the boot, and none is in the repo or in CI: no boot ROM, no iBoot,
  no Apple device tree, no coprocessor firmware, no SEP firmware.
  For the macOS path of `../phase-macos-m1/DESIGN.md` (C1, MD3) Apple files
  of the user take part in the boot, at run time, from the paths of
  `hv/apple-assets/`. None is in the repo or in CI (C2). The path of m1n1
  and Linux stays as this row says.
- **D2.** No macOS boot path (O32). Nothing here designs one or prepares one.
  Where a question can only be answered with an Apple binary, this document
  says so and stops (section "Where the open sources end").
  Replaced by C1 (thread 2, post 302): `../phase-macos-m1/DESIGN.md`
  designs a macOS boot path. `X3` and `X6` hold for the path of m1n1 and
  Linux.
- **D3.** The source of m1n1 and of the Linux drivers for Apple hardware may
  be read for facts (Q1 of the card, answered yes). Nothing of them is copied
  into the repo. `3d:X1` to `3d:X3` stay for the CPU core.
- **D4.** As close to Apple hardware as we can (post 127). The faithful part
  is the goal. A shortcut is at most an early stage, and each shortcut below
  has the cost of replacing it.
- **D5.** The model is groundwork for something later (post 125). What that
  needs is question Q1 of this document.
- **D6.** No M1 Mac is available as a reference machine (post 133). The
  sources of truth, in this order: what m1n1 and Linux exercise when they
  boot on our model, the Asahi documentation, the source of m1n1 and of the
  Linux drivers.
- **D7.** No part is built that no guest exercises (post 133). Each stage
  ends in a guest that boots further.

**What D6 and D7 mean, stated once.** Behaviour that the open guest never
touches cannot be checked by anything we have. A part with the mark "from
documentation only" can be wrong and no test will show it. The tests of such
a part compare the model with our reading of a document, not with a chip.

## Summary

- **The machine.** One named machine: the Mac mini of 2020 (board J274, SoC
  T8103). B1 gives the reasons and what the choice costs.
- **S1.** A serial-console boot needs 10 parts (H1 to H10): RAM, the boot
  stage that we write, the serial port, the AIC, the FIQ sources in the CPU,
  the power manager with the CPU start block, the watchdog, the reset
  address registers of the CPUs, and register files for the frequency,
  clock and pin blocks. m1n1 at v1.9.9 uses 46 Apple system
  register names outside its hypervisor, and the Linux drivers that were read
  define 26 (M2). The documented set is 364 readable registers (M3).
- **S2.** EL2 with VHE is in scope. m1n1 also runs at EL1, and it tests the
  level in every place that matters (M4). So the first bring-up is at EL1, on
  the CPU that exists, and EL2 is built beside it. Stage G1 ends at EL2. EL2
  for a host kernel is size L, about 4,000 lines (E1 to E8). Stage 2 and the
  traps for a hypervisor inside the guest are a second L (E9).
- **S3.** m1n1 expects a Mach-O loaded in RAM, the MMU off, and in `x0` the
  address of a boot arguments structure that points to a device tree in
  Apple's binary format (ADT). We write an ADT builder. The node and property
  names are an interface. The values are ours (V1 to V7).
- **S4.** The real paths are the plan: DART, the mailbox and RTKit protocol,
  SART and the ANS2 NVMe controller, then USB. virtio devices beside the
  Apple ones are possible and cheap, because a development build of m1n1
  copies `virtio` nodes from the ADT into the Linux tree (M6). They are an
  optional first step, by Q3.
- **S5.** The guest needs all of F1 to F5. Card #1235 gives F2, F4 and most
  of F5. This phase adds EL2 with VHE, a CPU model with two core types, the
  Apple registers and instructions, and it needs the answer of `v8x:Q2`
  (pointer authentication) for F3.
- **S6.** Three kinds of proof: lockstep with QEMU for everything that is
  Arm architecture, test images and the m1n1 proxy for the Apple parts
  against the documentation, and "the guest boots" for the rest. The guest
  software is built from pinned sources on helios and runs in
  `just ci::hv-gate`.
- **S7.** Four stages (G1 to G4), 30 features (N1 to N30) with two sizes
  each, and 22 cards (Z1 to Z22).
- **Two assumptions of the card are not exact.** m1n1 is MIT only up to
  v1.9.9 (W3, Q2). And "the Asahi kernel" is two things: mainline Linux,
  which has the drivers of stages G1 and G2, and the Asahi fork, which alone
  has the display coprocessor driver (W5, checked by Z19: I11).

## Sources: what a card may read

| Code | Text | Licence | Use |
|---|---|---|---|
| W1 | The Asahi Linux documentation (`github.com/AsahiLinux/docs`, read at `91f1406b` of 2026-11-24) | documentation | The boot protocol, the ADT format, the AIC, the system registers and their dumps, the Apple instructions, SPRR and GXF, SMP start, the mailbox, the watchdog, the clocks. |
| W2 | m1n1 up to v1.9.9 (`AsahiLinux/m1n1`, tag `v1.9.9`) | MIT | What the stage after ours reads and writes. `3d:S8` already allows it. |
| W3 | m1n1 from v2.0.0 | GPL-2.0-or-later (its README, read at `5d915bad` of 2026-11-25) | Run as a guest. Read for facts only under D3, by Q2. This document used W2 only. |
| W4 | Mainline Linux: `arch/arm64/boot/dts/apple/` (GPL-2.0+ OR MIT) and the drivers for Apple hardware (GPL-2.0), read at `7cd8495c` of 2026-11-28 | GPL, and MIT for the trees | Addresses, interrupt numbers, which driver binds to what, and what each driver expects of its device. Read for facts under D3. |
| W5 | The Asahi fork of Linux (`AsahiLinux/linux`): the drivers that mainline lacks, first of all the display coprocessor (DCP, *from memory*) | GPL-2.0 | As W4, for stage G3. Read by Z19 at tag `asahi-7.3.4-2` (section "G3 in detail"). |
| W6 | U-Boot (`u-boot/u-boot`, read at `ece349ad`): `configs/apple_m1_defconfig`, the drivers under `arch/arm/mach-apple` and beside it | GPL-2.0+ | What U-Boot needs of the machine. Read for facts, under the device rule of `hv/AGENTS.md`. |
| W7 | OpenBSD/arm64, which runs on the same machines with drivers of its own (`aplintc`, `aplpmgr`, `aplns`, `apldart`, `aplsmc`, *from memory*) | ISC | A second readable text for device behaviour, and a second guest (P8). The card that first reads a file checks its header. |
| W8 | Standards: NVM Express, xHCI, USB, the Devicetree specification, the Mach-O file format as LLVM documents and implements it (`3d:S1` licence) | documents | The parts that are not Apple's. |
| W9 | `3d:S1` to `3d:S7` | as 3d | The CPU core: EL2 and every other part of the Arm architecture. |

Not a source: any Apple binary, any Apple device tree, XNU source, and QEMU
source under `target/arm`, `fpu`, `tcg` and `accel/tcg` (`3d:X1`). No card
reads a dump of an Apple device tree to get a value (V3).
For phase macos-m1 the XNU source may be read for facts (MD2), and the
user's device tree is data at run time (its V1). `V3` holds for the tree
that this design builds.

Each device file names in its header the sources that its author read. A fact
that a later card needs goes into factory memory, not into git.

## 1. What was measured

### M1. The Linux device tree of the machine (measured)

`measure/asahi.py dts` reads device tree sources with regular expressions.
Input: `t8103.dtsi`, `t8103-jxxx.dtsi` and `t8103-j274.dts` of W4, and
`t8103-pmgr.dtsi` apart.

- Without the power states: 62 nodes with an address and a `compatible`,
  with 31 distinct first compatibles. 36 of them are in a power domain, 4
  are behind an IOMMU, and 3 have a mailbox.
- 9 `apple,t8103-dart` nodes (IOMMUs): one for the display pipe of the Touch
  Bar, one for the serial I/O block, four for the two USB controllers, three
  for PCIe.
- 3 mailboxes (`apple,asc-mailbox-v4`): the GPU, the SMC and the NVMe
  coprocessor. So mainline describes three coprocessors.
- 127 power states (`apple,t8103-pmgr-pwrstate`) in two power managers.
- The NVMe node (`apple,nvme-ans2` at `0x2_7bcc_0000`) has no IOMMU. It has
  the SART (`0x2_7bc5_0000`) and a mailbox (`0x2_7740_8000`). So the disk
  needs no DART.
- The timer node names four FIQs of the AIC: the physical and virtual guest
  timers and the physical and virtual hypervisor timers.
- The eight CPUs are `apple,icestorm` at `reg` 0 to 3 and `apple,firestorm`
  at `0x10100` to `0x10103`, with `enable-method = "spin-table"` and a
  `cpu-release-addr` that the loader fills.
- The board file of J274 is 78 lines. It enables two serial ports, two USB
  type C ports with a `apple,cd321x` controller each on I2C, PCIe ports with
  WiFi, Bluetooth and an Ethernet function, and a `simple-framebuffer` that
  the loader fills.

### M2. The Apple registers that the guests touch (measured)

`measure/asahi.py sysregs` counts the distinct names `SYS_IMP_APL_*`.

| Source | Defined | Used in code |
|---|---|---|
| m1n1 v1.9.9, all of `src/` | 198 | 109 |
| the same without `hv/` (its hypervisor) | 198 | 70 |
| the same without `hv/` and `chickens/` (the per-core setup) | 198 | 46 |
| The 28 Linux driver files of W4 that were fetched (list in "How to measure again") | 26 | 13 |

- The 46 of m1n1 are: two fast IPI registers, `PMCR0`, the uncore PMU
  control and status, `CYC_OVRD`, `ACC_CFG`, `ACC_OVRD`, `SIQ_CFG`, five HID
  registers, two AMX registers, nine error status registers, three SPRR
  registers, fourteen GXF registers, and four that only later chips use
  (the counter redirect and a read-only region).
- The 13 of Linux are in two files. The AIC driver uses three fast IPI
  registers, `VM_TMR_FIQ_ENA_EL2`, `PMCR0` and the uncore PMU control and
  status. The PMU driver uses `PMCR0`, `PMCR1`, two event selectors, the
  status register and the counters. The other definitions are the ten
  counters and three control registers that the driver reaches by number.
- One m1n1 file uses Apple instruction words: `gxf_asm.S`, with `genter` and
  `gexit`. No Linux file does.

### M3. The documented register set (measured)

`measure/asahi.py dump` reads the page "System Register Dumps" of W1: 364
readable vendor registers on an M1 (343 read-write, 21 read-only), of which
105 have a name. The page gives the value of each on an Icestorm and on a
Firestorm core under m1n1. The page "System Registers" defines 113 names and
has a section with bits or behaviour for 72 registers.

### M4. How m1n1 starts (read in W2)

- The entry is the Mach-O entry point, with the MMU off and `x0` holding the
  address of the boot arguments (W1 "MachO Boot Protocol").
- Before it reads anything, m1n1 writes characters to a serial port at a
  fixed address (`0x2_3520_0000` for T8103) and polls its status register.
- m1n1 reads the exception level and takes both paths. At EL2 it writes
  `HCR_EL2` with E2H and TGE set and uses the `_EL12` and `_EL02` names. At
  EL1 it does not. It never needs EL2.
- The CPU setup goes by the part number in `MIDR_EL1`. For a part that it
  does not know, m1n1 writes no Apple register on its way to the proxy.
  When it prepares a Linux tree for such a part it reads two Apple
  registers of later chips. For an M1 part it writes HID, `CYC_OVRD`,
  `ACC_CFG`, `SIQ_CFG`, the AMX registers and the SPRR permissions, and it
  uses the fast IPI.
- m1n1 starts GXF and SPRR at boot only when `AIDR_EL1` has the GXF bit and
  the part is one with SPRR. So the model decides, through `AIDR_EL1`,
  whether m1n1 exercises them.
- m1n1 takes the translation granule from the ID register and has code for
  4K and 16K.
- m1n1 starts the secondary CPUs itself: it writes the start address to the
  implementation registers of the CPU (`cpu-impl-reg` of the ADT) and sets
  bits in the CPU start block of the power manager, at offset `0x54000` on
  the M1 (W1 "SMP"). Linux then gets the CPUs through a spin table.
- m1n1 finds the Linux tree among its payloads by the `target-type` of the
  ADT (`J274` selects the tree with `apple,j274`), changes it, and enters the
  kernel with the tree in `x0`.
- A missing ADT node is an error message and not a stop for the watchdog
  and the power manager. `/chosen` and `/cpus` are needed. What m1n1 does
  without the node of the memory controller is U1.

### M5. What m1n1 reads from the ADT (measured)

`measure/asahi.py adt`: 33 distinct node paths and 77 distinct property and
compatible names in v1.9.9. 55 of the reads are in `kboot.c`, which prepares
the Linux tree: the memory, the CPUs, the serial number, the MAC addresses,
the random seed, calibration data of radios and of the keyboard, and the
reserved memory of the coprocessors. The parts that a serial boot uses read
few: `startup.c` 4 names, `uart.c` 1, `wdt.c` 2, `smp.c` 4, `aic.c` 9 (most
for the later AIC versions), `pmgr.c` 6, `mcc.c` 7.

### M6. virtio beside the Apple devices (read in W2)

A build of m1n1 that is not a release build has a function that looks for
nodes `/arm-io/virtio0` to `virtio15` in the ADT and adds a `virtio,mmio`
node with the same `reg` and interrupt to the Linux tree, on the AIC. The
m1n1 hypervisor uses it. So virtio-mmio devices beside the Apple ones need no
change in any guest software: they need the nodes in our ADT and a
development build of m1n1.

### M7. U-Boot (read in W6)

`apple_m1_defconfig` builds one U-Boot for all Apple machines. Its default
tree is `apple/t8103-j274`. It has the Apple NVMe driver, xHCI on DWC3 and on
PCI, a USB keyboard, the SPI keyboard, and the simple framebuffer. It has
`CONFIG_NO_NET` and no virtio driver. So U-Boot reaches a disk only through
the Apple NVMe path or USB, unless we build it with a changed configuration.

### M8. What vmlab-hv has (read in the tree at `0838f6ee`)

- The emulator core with one CPU model, `vmlab-v8.0`: EL0 and EL1. The banks
  have a slot for EL2 (`state.rs`), `Regime` has one value (`mmu.rs`), and
  `target_el` returns EL1. A machine can add system register rows and take
  Undefined encodings (`3d:G3e`, tested in `exec.rs`). The core has an IRQ
  and a FIQ line.
- One `CpuModel` for all vCPUs of a machine (`sysreg.rs`).
- The `virt` machine with virtio-mmio slots and a PCI host, a device tree
  builder, the xHCI as a PCI function, a USB keyboard and a tablet.
- No NVMe model of any kind, no Samsung-type serial port, no I2C.
- helios has `clang`, `ld.lld`, `dtc` and `qemu-system-aarch64`. It has no
  `aarch64-linux-gnu-gcc`.

## 2. The machine and the boot path

- **B1. The machine is the Mac mini of 2020: board J274, SoC T8103.** The
  card proposed T8103, and this confirms it. The reasons: it is the first
  machine of Asahi and the one its documentation describes most. It is the
  build target that m1n1 names for its early serial port. It is the default
  tree of U-Boot (M7). Of the five T8103 boards it has the smallest board
  file (M1): no battery, no lid, no panel, no backlight, no Touch Bar, no SPI
  keyboard. It has a wired network port. What the choice costs: the wired
  port is a Broadcom function behind the Apple PCIe host, the display goes
  through the DCP coprocessor to HDMI, and the keyboard is USB only. The
  other candidate, the MacBook Air (J313), has its keyboard on SPI, which is
  simpler, and no wired network at all.
- **B2. vmlab-hv is the stage before m1n1.** On a real machine the boot ROM
  and iBoot run first, and iBoot loads m1n1 as if it were a kernel. None of
  that exists here (D1). vmlab-hv does the last step of iBoot in Rust, as
  `raspi:RF` does for the Broadcom firmware: it loads the Mach-O file that
  the user gives, writes the boot arguments and the ADT into RAM, and sets
  the entry state of the boot CPU. The result is a value (ADR-0003): the
  bytes with their addresses, the entry state, and a log.
- **B3. The file that the user gives** is an m1n1 Mach-O with its payloads
  appended, as Asahi installs it: the kernel, the Linux trees, an initramfs,
  or U-Boot. vmlab-hv does not look inside the payloads.
- **B4. The Mach-O loader** reads the 64-bit header, the segment commands and
  the thread command with the entry point. RAM starts at `0x8_0000_0000`
  (W1). The layout above the image follows the documented one: the ADT below
  the image, the boot arguments above it, then free memory. The regions that
  a real machine has for the SEP firmware and the trust cache are absent.
- **B5. The entry state.** The boot CPU is the first Icestorm core (*from
  memory*). PC at the entry point, the MMU off, `x0` the boot arguments, the
  level by E (EL2 at the end of G1). The reset address of the boot CPU is in
  the page of the entry point, where W1 says iBoot sets it, and it is
  locked.
- **B6. Reset and power-off.** The watchdog resets the machine (H7), and the
  boot stage runs again. Power-off comes with the SMC (N15). Until then
  `poweroff` in the guest halts and does not end the machine.
- **B7. No PSCI.** `HVC` and `SMC` are not served by the machine. With EL2 in
  the core, `HVC` from EL1 is an exception to EL2. `SMC` is Undefined or
  trapped by the HID bit that W1 names.

## S1. The minimum device set for a serial-console boot

Three tiers, as `raspi:RD`. **T1**: a working model with a snapshot and
tests. **T2**: a register file that keeps what is written and reads what lets
the driver finish. **T3**: absent. An access to an address with no device
reads 0, ignores the write and logs the first access (`3d:G3f`). A real M1
raises an SError there and fills the error status registers (W1). That
behaviour is N29 and is not in G1.

The addresses are those of W4. The mark is "E" for a part that the open guest
exercises (with the guest that does) and "D" for a part known from
documentation only.

| Code | Part | Address | Tier | Mark | Size | Note |
|---|---|---|---|---|---|---|
| H1 | RAM | `0x8_0000_0000` | T1 | E: all | S | 8 or 16 GiB, the sizes the machine has. |
| H2 | The boot stage | | T1 | E: m1n1 | M | B2 to B5, and the ADT (S3). |
| H3 | Serial port, Samsung type (`apple,s5l-uart`) | `0x2_3520_0000`, IRQ 605. The second port at `0x2_3520_8000`, IRQ 607 | T1 | E: m1n1 (polled), U-Boot, Linux (`samsung_tty`) | S | Nine registers by W2: line control, control, FIFO control, status, FIFO status, transmit, receive, two baud registers. A new model: the tree has PL011 and 16550 only. The second port is for the agent (N27). |
| H4 | AIC, version 1 | `0x2_3b10_0000` | T1 | E: m1n1 (IPI), Linux | M | 896 level IRQs, one mask bit and one target mask each, software set and clear, an event register per CPU that masks on read, two IPIs per CPU, the per-CPU view by "who am I". W1 "AIC" gives the registers and the two flows. A second interrupt controller model beside the GICv2, driving the IRQ line only. |
| H5 | The FIQ sources | in the CPU | T1 | E: m1n1, Linux | M | The four timers, the fast IPI and the PMU interrupt drive the FIQ line. They bypass the AIC (W1). The timers exist (`timer.rs`). The machine wires their outputs to FIQ, with the enable register of the guest timers that Linux writes at EL2. |
| H6 | Power manager | `0x2_3b70_0000` and `0x2_3d28_0000` | T2, with a T1 CPU start block | E: m1n1 (all states, CPU start), Linux (127 states) | M | A power state is one register: the driver writes a target and waits for the actual state to equal it. The model makes them equal at once. The CPU start block (M4) starts a vCPU at its reset address. |
| H7 | Watchdog | `0x2_3d2b_0000`, IRQ 338 | T1 | E: m1n1 (disable, reboot), Linux (`apple_wdt`) | S | A 24 MHz counter, a compare value and a control register (W1 "WDT"). On expiry: a reset of the machine. |
| H8 | CPU implementation registers | by the ADT | T1 for the reset address | E: m1n1 | S | One block per CPU. m1n1 writes the reset address at offset 0. Linux does not use it. |
| H9 | Cluster frequency control (`apple,cluster-cpufreq`) | `0x2_10e2_0000`, `0x2_11e2_0000` | T2 | E: m1n1, Linux | S | A request register and a busy bit that is clear. The frequency of the emulated CPU does not change. |
| H10 | Pin control (four blocks), the clock generator (`apple,nco`), fixed clocks | by W4 | T2 | E: Linux | S | Register files. No pin has a function in G1. |

Not in the minimum, and absent in G1: the memory controller (U1), the
DockChannel serial port, every
coprocessor, every DART, SPMI, I2C, SPI, PCIe, USB, audio, the GPU.

**The Linux tree in G1.** m1n1 picks the tree of the board, and that tree
names all 62 nodes of M1. A driver of an absent device would probe a T3
address. The test kernel of G1 is built with the drivers of H3 to H10 only
(P7), so nothing probes what is not there. Each later stage adds drivers to
that configuration as it adds devices. The kernel of a distribution, with
every driver, is the proof of the last stage, not of the first.

### The Apple registers and instructions (S1 and S5)

The target is the full documented set (D4), built in the order in which a
guest exercises it (D7).

- **A1. Every documented register exists.** The 364 rows of M3 become rows
  of the machine's system register table (`3d:G3e`), each with the access
  that the page gives and the value of the core type as its reset value. A
  row with no known behaviour is stored and read back. That makes the
  register set faithful as far as a guest can read it, and it costs a table,
  not code. Mark: D for the rows that no guest touches.
- **A2. Rows with behaviour, in G1**, each exercised by m1n1 or Linux:

  | Code | Registers | Behaviour | Mark |
  |---|---|---|---|
  | A2a | `IPI_RR_LOCAL`, `IPI_RR_GLOBAL`, `IPI_SR`, `IPI_CR` | The fast IPI: a write names a CPU, and for the global form a cluster, with a kind (now, retract, deferred, no wake). The target gets a FIQ until it clears the pending bit. The deferred kind counts down the value of `IPI_CR`. | E: m1n1, Linux |
  | A2b | `VM_TMR_FIQ_ENA_EL2`, `VM_TMR_LR_EL2`, bit 20 of `HACR_EL2` | Which guest timers raise a FIQ at EL2. | E: Linux at EL2. `VM_TMR_LR` and `HACR`: D |
  | A2c | `CYC_OVRD`, `ACC_CFG`, `ACC_OVRD` | The modes of WFI and the FIQ and IRQ disable modes. Stored. A WFI that loses state and comes back at the reset address is N28. | E: m1n1 writes them. The deep sleep: D |
  | A2d | `SIQ_CFG` | Stored. W1 says value 3 stops IRQ delivery to the core. That value is built. | E: m1n1 writes 2. Value 3: D |
  | A2e | HID and EHID 0 to 21 | Chicken bits. Stored. No bit changes the emulator, with two exceptions that W1 documents and that are cheap: the bit that makes `SMC` trap, and the bit that disables `DC` by address. | E: m1n1 writes HID4, HID11, HID13, HID14 and the per-core set. The two behaviours: D |
  | A2f | `AMX_CTL`, `AMX_CTX` | `AMX_CTL` and `AMX_STATE_T` control AMX (A5f). `AMX_CTX` is stored. | E: m1n1 writes them |
  | A2g | `PMCR0` (interrupt mode and active bit), `UPMCR0`, `UPMSR` | m1n1 and Linux clear the interrupt mode at start. Stored, and no PMU interrupt is raised before N13. | E: m1n1, Linux |
  | A2h | `MIDR_EL1`, `MPIDR_EL1`, `AIDR_EL1`, `ACTLR_EL1` | C1. | E: m1n1, Linux |

- **A3. Rows with behaviour, later**: the core PMU (N13), SPRR and GXF (the
  next section), the error status registers (N29), the TSO bit of
  `ACTLR_EL1` (C7).
- **A4. Rows that are stored and never get behaviour here**, because no open
  guest uses them and the documentation gives names without rules: the
  pointer authentication control (`APCTL`, `APSTS`, the kernel key), APRR,
  the configurable read-only region (CTRR), the lock of the translation
  registers (`VMSA_LOCK`), the uncore PMU counters. The first of these
  cannot be built at all (X1 below).
- **A5. The Apple instructions** (W1 "Apple Proprietary Instructions"), taken
  through the Undefined hook of `3d:A5`:

  | Code | Instruction | Plan | Mark |
  |---|---|---|---|
  | A5a | `genter`, `gexit` | With GXF (N22). | E: m1n1, when `AIDR_EL1` says GXF |
  | A5b | `at_as1elx` (translate an address) | With GXF: W1 says it gives what `PAR_EL1` gives. | D |
  | A5c | `sdsb` (four forms) | A barrier, as `SB`. W1 says iBoot uses one. | D |
  | A5d | `wkdmc`, `wkdmd` (page compression) | Built (card #3485, `vmlab-hv-tcg-aarch64/src/wkdm.rs`). `AIDR_EL1` says present. | D for the form of the data. TR for the size in the result of `wkdmc`. macOS uses it, Linux does not |
  | A5e | `MUL53` | Not built. `AIDR_EL1` says absent. | D, and no guest |
  | A5f | AMX (the matrix instructions) | Built as the M1 has it (card #2974, `vmlab-hv-tcg-aarch64/src/amx.rs`). `AIDR_EL1` says present. | E: the same results as an M1 for our own program. macOS uses it, Linux does not |

  A5e is a difference from the real chip that D7 asks for. `AIDR_EL1`
  tells the guest the truth about our model.

### SPRR and GXF

Listed apart, as the hand-off asks. Linux does not use either. m1n1 uses
both at boot when the CPU says it has them (M4), so they are not "from
documentation only": m1n1 is the exerciser, and the m1n1 proxy can drive them
further (P4).

- **SPRR** (N21). With the enable bit set, the four permission bits of a
  page are an index into a register of sixteen fields. Each field gives the
  rights at the normal level and at the guarded level. W1 has the table of
  the sixteen values. There is a register for EL0 and one for EL1, lock
  bits, and the EL2 forms. The work: the permission function of the walk
  takes the register in place of the fixed table, the TLBs hold the rights
  per guarded state or flush when it changes, and a write to a permission
  register ends the translations that used it. Size M. Mark: E by m1n1 (it
  writes the default permissions, and turns SPRR on around each guarded
  call), D for the lock bits and the EL2 forms.
- **GXF** (N22). Two lateral levels, GL1 and GL2, beside EL1 and EL2, with
  the same translation tables and other rights (through SPRR). `genter`
  enters at the address of a register, `gexit` returns. The guarded levels
  have their own stack pointer, vector base, saved status, syndrome, fault
  address and return address, an abort entry, and a status register that
  says where `gexit` returns. The work: a guarded flag in the level value of
  `state.rs`, the banks, the two instructions, exception entry while
  guarded, and the `_EL12` forms. Size M to L. It needs SPRR and EL2. Mark:
  E by m1n1 for enter, exit and the setup. D for exceptions taken while
  guarded.
- Until both are built, `AIDR_EL1` has no GXF bit. m1n1 then skips GXF and
  only writes the SPRR permissions once, which are stored. The boot is the
  same otherwise.

## S2. Exception levels

- **E1. The target is the real chip: EL2 with VHE, no EL3, no AArch32.**
  Linux says of these CPUs that `HCR_EL2.E2H` reads as one and ignores
  writes (a comment in `el2_setup.h` of W4). The model does the same. Linux
  then runs at EL2 as a VHE host, with its user programs at EL0.
- **E2. The bring-up starts at EL1.** m1n1 supports it (M4), and
  `ID_AA64PFR0_EL1` of the CPU that exists says EL2 is absent. Linux at EL1
  uses the guest timers and never writes the enable register of A2b. So the
  devices of S1 (cards Z1 and Z2) do not wait for EL2, and EL2 (card Z4)
  does not wait for a device. For Z2 the CPU gets the part number of an M1
  core and the registers of M2 as stored rows through the machine hook,
  because m1n1 reads Apple registers when it prepares the Linux tree (M4).
  What the shortcut costs to replace: nothing is thrown away. The entry
  level is one field of the machine. The EL1 path stays in the tests as
  "the CPU that a hypervisor shows its guest". Stage G1 is not done at EL1:
  its last card boots at EL2.
- **What EL2 for a host kernel needs** (N3). `3d:A3` kept the door open with
  four things: the level is data, the banks have a slot, every exception
  goes through `target_el`, translation takes a `Regime`. The work behind
  the door:

  | Code | Part | Work | Lines (*est.*) |
  |---|---|---|---|
  | E3 | Registers | About 60 rows of the EL2 set: `HCR_EL2`, the control, translation, vector, syndrome and thread registers of EL2, `CPTR_EL2`, `MDCR_EL2`, `CNTHCTL_EL2`, the two hypervisor timers, `CNTVOFF_EL2`, `VTTBR_EL2` and `VTCR_EL2` (stored until E9), `VPIDR_EL2`, `VMPIDR_EL2`, `HACR_EL2`, `HSTR_EL2`, `ICH_HCR_EL2` (reads 0: Linux's AIC driver reads it at EL2). The names and encodings are generated already (`v8x:E6`). | 700 |
  | E4 | E2H redirection | At EL2 with E2H set, an EL1 name reaches the EL2 register, and the `_EL12` and `_EL02` names reach the EL1 and EL0 ones. `CPTR_EL2` and `CNTHCTL_EL2` take their E2H layout. | 400 |
  | E5 | Exceptions | `target_el` with `HCR_EL2` (TGE, and the IMO, FMO and AMO routing), entry to and return from EL2, `HVC` from EL1 as an exception and not a machine exit, the traps of `CPTR_EL2`, the syndromes. PAN and UAO with E2H and TGE. | 500 |
  | E6 | The regime EL2&0 | A second value of `Regime`: two address ranges, an ASID, the rights of EL0 under TGE. The softmmu TLB, the fast TLB of the JIT and the jump cache get the regime in their key (`3e:H6`, `3e:H7`). The `TLBI` forms for EL2, and the EL1 forms acting on EL2&0 under E2H and TGE. `AT` for EL2. | 1,000 |
  | E7 | Timers | The two hypervisor timers. With E2H the names of the physical and virtual timers reach them at EL2. Four outputs to the machine. | 300 |
  | E8 | Lockstep | A group `el2` of `tcg-a64-lockstep` with the leader `-machine virt,virtualization=on -cpu max` under `v8x:T2` to `v8x:T5` (`3d:U6` says QEMU can lead for EL2). The image starts at EL2, sets E2H and TGE, and never clears E2H, because the leader allows that and our model does not. Streams: the redirected names, entries and returns between EL0 and EL2, the walks of EL2&0, the timers. | 1,100 |
  | | Total | | about 4,000, size L |

  The basis of the estimate is the size of the same parts for EL1 in the
  tree today: `exception.rs` 421 lines, `mmu.rs` 1,524, `sysreg.rs` 1,130,
  `timer.rs` 207 (*measured*).
- **E9. Stage 2 and the traps** (N4): `VTTBR_EL2` and the second walk, the
  regime EL1&0 under a hypervisor, the trap bits of `HCR_EL2`, the virtual
  interrupt bits, the timer offset. Only a hypervisor inside the guest uses
  them: KVM of the guest Linux, or the hypervisor of m1n1. Size L, about
  3,500 lines (*est.*, the size of E3 to E7 again with a second walk). Stage
  G4. QEMU leads here too.
- **E10. Against "a model that only fits Linux".** Linux and m1n1 both run
  at EL1. A model for Linux alone needs no EL2 at all: size 0 against L. The
  faithful model needs E3 to E8 for the level the real kernel runs at, and
  E9 only for a guest hypervisor.

## S3. The device tree that m1n1 expects

- **V1. The handover is two structures** (W1 "MachO Boot Protocol", "ADT").
  The boot arguments: a revision and a version, the virtual and physical
  base, the memory size, the top of the loaded data, a video record (base,
  stride, width, height, depth), a machine type, the address and size of the
  device tree, a command line, boot flags, and the true memory size. The
  device tree in Apple's format: a node is a count of properties and a count
  of children, then the properties, then the children. A property is a name
  of 32 bytes, a size of 32 bits, and the value padded to 4 bytes. Values
  are little-endian and have no type.
- **V2. We write a builder**, `adt.rs` in the firmware crate, beside the
  flattened-tree builder of `virt`, and a table of nodes in the machine
  module. A test reads every tree that the builder writes with a reader of
  our own and compares it with the table.
- **V3. Names are an interface, values are ours.** A node path such as
  `/arm-io/uart0` and a property name such as `reg` are what m1n1 asks for
  by name (M5). We use those names. Every value comes from one of four
  places, and the table in the code says which:
  1. the Linux tree of W4 (addresses, interrupt numbers, CPU numbers),
  2. the Asahi documentation,
  3. constants in m1n1 (the early serial address, the CPU start offset),
  4. vmlab-hv itself, for a value that no open text fixes and no guest
     software can tell from the real one (the address of the CPU
     implementation registers is one).

  No value is taken from an Apple device tree, from a dump of one, or from a
  real machine. A property whose content only Apple has is left out (V5).
- **V4. The tree of G1**: the root (`model`, `target-type`, `compatible`),
  `/chosen` (board and chip number, the firmware version string, the base
  and size of RAM, a random seed from the host, the memory map with the
  regions of B4), `/cpus` with one node per vCPU (number, `reg`, state, the
  implementation registers), `/arm-io` with its address ranges, and the
  nodes of H3, H4, H6 and H7. About 20 nodes (*est.*) against the hundreds
  of a real tree.
- **V5. Left out, with what follows.** No serial number of Apple's form: a
  value made from the machine's identity in the lab. MAC addresses from the
  lab. No calibration data for radios, keyboard or display: m1n1 then leaves
  those properties out of the Linux tree, and the machine has none of those
  devices. No SEP node and no SEP firmware region. No boot policy nodes.
- **V6. Three strings name Apple things**, because the open software selects
  by them: `target-type` `J274` and the `model` of the machine (m1n1 picks
  the Linux tree and tests for "Mac"), and the firmware version string in
  `/chosen`, which m1n1 parses and which the display driver of W5 uses to
  pick its protocol version (U5). They are identifiers. Q5 asks the operator
  to confirm their use.
- **V7. The tree grows with the stages.** A node is added with its device.
  m1n1 disables some nodes of the Linux tree whose ADT node is missing (USB
  and I2C among them, M4). For the others the kernel configuration of the
  stage decides (S1).

## S4. Disk and network

### The real paths

| Code | Part | Address | Mark | Size | Note |
|---|---|---|---|---|---|
| K1 | DART, the IOMMU (N8) | 9 instances (M1) | E: Linux (`apple-dart`), U-Boot | M | Translation tables in guest memory, per stream, with a TLB flush command, an error interrupt and bypass. A device model that does DMA reads and writes guest memory through its DART. The seam: a wrapper of `Memory` that a device gets in place of guest RAM. |
| K2 | ASC mailbox (N9) | 3 instances | E: Linux (`apple-mailbox`), U-Boot, m1n1 | S | Two queues of 128-bit messages, status bits, four interrupts (W1 "ASC"). |
| K3 | The RTKit protocol (N10) | on K2 | E: Linux (`rtkit.c`, 979 lines, *measured*), U-Boot, m1n1 | M | What every coprocessor firmware speaks first: the hello with a version range, the map of endpoints, the start of an endpoint, the power states of the two sides, and the service endpoints for the system log, the crash log and the I/O report, with the buffers that they ask the main CPU for. We model the conversation as the open driver holds it. No firmware runs (D1): a coprocessor is a Rust state machine behind its mailbox. |
| K4 | SART (N11) | `0x2_7bc5_0000` | E: Linux (`sart.c`), U-Boot | S | A list of memory ranges that the NVMe coprocessor may touch. The NVMe model refuses DMA outside it. |
| K5 | The NVMe controller ANS2 (N12) | `0x2_7bcc_0000`, IRQ 590 | E: Linux (`nvme/host/apple.c`, 1,761 lines, *measured*), U-Boot | L | A start bit for the coprocessor and a boot status. Then NVMe with differences that the driver documents in its header: one admin and one I/O queue, submission by writing a tag to a doorbell ("linear" queues), and a table of command blocks that names the buffers of each tag, which the driver must fill and invalidate. vmlab-hv has no NVMe model at all (M8), so the work is an NVMe core (identify, features, read, write, flush, on a `DiskImage`) and the Apple front. `DiskBus` gains a value. |
| K6 | USB (N16 to N19) | two controllers at `0x3_8228_0000` and `0x5_0228_0000` | E: Linux (`dwc3-apple`, `atc`, `tipd`, `i2c-pasemi`), U-Boot | L | Each port is four parts: the DWC3 controller in host mode, which is the xHCI core that exists behind an MMIO front (the same work as `raspi:RG4`), two DARTs, the type C PHY (T2: 2,339 driver lines for a PHY that has nothing to do here), and the port controller `cd321x` on an I2C bus, which tells Linux that a device is plugged in. So USB also needs the I2C controller and a small I2C device model. |
| K7 | Network over USB (N20) | on K6 | E: Linux | M | A USB network function. The real machine takes any USB adapter, so this is a real configuration of it. The function is the work of `raspi:RG5`, shared. |
| K8 | Network over PCIe (N24) | host at `0x6_9000_0000` | E: Linux (`pcie-apple`, 898 lines, and `tg3`, 18,516 lines for all chips of its family, *measured*) | L | The Apple PCIe host with its port registers and MSI handling, three DARTs, and a model of the one Broadcom function of the board. The largest network path, and the one the real board has. |

- **The disk does not need the DART** (M1). It needs K2, K3, K4 and K5.
- **The network needs it** on both real paths.
- **U-Boot** uses the same paths (M7). With K5 it finds the EFI system
  partition on the NVMe disk and starts GRUB or a kernel from it, as on a
  real machine.

### The shortcut: virtio beside the Apple devices

- **K9.** virtio-mmio block and network devices at addresses of ours, with
  IRQs of the AIC that the real machine does not use, named in our ADT as
  `/arm-io/virtio0` and so on (M6). Size S: the transport exists in `virt`.
- What it gives: a root disk and a network in the stage after G1, before
  K1 to K7 exist. The agent could use a virtio console.
- What it costs to replace: nothing is thrown away, because the Apple paths
  are added beside it and the virtio nodes are then left out of the ADT.
- What it is not: it is not the real machine. It needs a development build
  of m1n1. U-Boot does not see the disk (M7), so the kernel is an m1n1
  payload, or U-Boot is built with a changed configuration. The kernel needs
  the virtio-mmio driver, which a distribution kernel for these machines may
  not have (U6).
- **Against "a model that only fits Linux".** For Linux alone, K9 is the
  whole of disk and network: size S. The faithful paths are K1 to K5 for the
  disk (about L in sum) and K6 and K7 for the network (L and M). Q3 asks if
  K9 is built at all.

## S5. The CPU

- **C1. A CPU model `apple-m1` with two core types** (F1). Icestorm has part
  number 0x22 and Firestorm 0x23, with implementer 0x61 (W1). The eight
  `MPIDR_EL1` values are those of M1. Today a machine has one `CpuModel`
  (M8): the machine gets one per vCPU. The two types differ in `MIDR_EL1`,
  in which of the HID and EHID rows exist (M3), and in the cache registers.
  The decoder and the lifters are the same for both.
- **C2. The ID registers.** No open text lists the ID register values of an
  M1. The public fact is the feature line that Linux prints (`3d` "The M1
  machine"). The model's fields are set so that Linux on the model prints
  that line, less the differences of C8. A field that the line does not show
  (the address sizes, the ASID size, the debug counts, the cache geometry)
  is ours and is marked so in the model. This is a limit of D6.
- **C3. F2, the instruction sets.** The feature line names every set of
  `v8x:I1` to `v8x:I15` (`atomics`, `asimdrdm`, `fphp`, `asimdhp`,
  `asimddp`, `jscvt`, `fcma`, `lrcpc`, `ilrcpc`, `sha3`, `sha512`,
  `asimdfhm`, `flagm`, `flagm2`, `frint`, `sb`). Cards `v8x:Y1` to `v8x:Y9`
  give them. `apple-m1` has the `Features` of `vmlab-v8.5` (`v8x:B5`).
  Nothing more is needed for F2.
- **C4. F3, pointer authentication.** The line has `paca` and `pacg`. The
  instructions and keys are `v8x:Y13`, which waits for `v8x:Q2`. The
  algorithm of the real chip is Apple's and is not documented (X1). A guest
  cannot tell: it makes and checks its signatures at run time. So the model
  uses a function of ours. Linux boots without the feature when the ID field
  says so. Stage G1 does not wait for it.
- **C5. F4, the 16K granule.** The real chip has 16K and 4K. The kernels of
  Asahi are 16K builds, and m1n1 uses 16K when the CPU has it (M4).
  `v8x:Y7` gives it. The bring-up at EL1 runs on a 4K CPU with a 4K test
  kernel. G1 ends on 16K.
- **C6. F5, the system features.** `v8x:Y6` gives PAN (m1n1 tests for it and
  uses it), UAO, DIT, SSBS (`dit`, `ssbs`), the cache operations of `dcpop`
  and `dcpodp`, the unaligned rules of `uscat`, the TLBI range forms. Not
  given by #1235: VHE and all of EL2 (`v8x:N5` says no), which is S2 here.
  And the PMU: the real chip has Apple's, not the Arm one (N13).
- **C7. The TSO bit** of `ACTLR_EL1`. The Asahi kernel lets a program ask for
  the memory order of x86. On an x86_64 host the emulator's memory order is
  already that strong, so the bit is stored and true (*est.*, to be checked
  against the atomics of `v8x:L1` and the JIT). Mark: E by the Asahi kernel.
- **C8. Differences from the real CPU that stay**, each visible to a guest
  and each listed in the model: no `MUL53`, no page compression
  instructions (A5), pointer authentication with another function or absent
  (C4), no SPRR and GXF before N21 and N22, no stage 2 before N4, the
  counters of the PMU count instructions and not cycles and do not split
  their count by level (N13), and the two
  core types run at the same speed.
- **C9. What #1235 already gives**: F2 whole, F4 whole, F5 without EL2, the
  two lockstep leaders and the masked compare (`v8x:Y2`), which E8 reuses,
  and the first user of the machine register hook (`v8x:V3`). What it does
  not give: F1 (this model), F3 (waits for its Q2), EL2, the per-vCPU model.

## S6. Proof with no oracle

`3d:U6` says it: nothing leads for the Apple registers. No Mac is available
(D6). The plan uses three kinds of proof and says for each part which it
gets.

- **P1. Lockstep with QEMU** (`3d:O3`, `3d:O4`), for what is Arm
  architecture: the instruction sets, the granule and the system features
  (all in #1235), EL2 with VHE (E8), stage 2 (E9), pointer authentication
  with QARMA5 (`v8x:Y13`). The leader is `-cpu max`, on `virt`. None of it
  touches an Apple part.
- **P2. Test images without firmware**, for each Apple part of the CPU: flat
  images of our own, as the lockstep images are, that run with no leader and
  check a result that the documentation states. The sixteen SPRR values at
  both levels. `genter` and `gexit` with every bank. The fast IPI in its
  four kinds. Each documented register row read and written under its
  access. They run in `just ci::check`.
- **P3. Unit tests of each device against its document**: the two flows of
  the AIC as W1 writes them, the watchdog, the serial port, the mailbox, the
  RTKit conversation as a script, DART translations, the NVMe queues.
- **P4. The m1n1 proxy.** m1n1 without a payload waits on its serial port for
  a host program, and its Python client can then read and write memory and
  registers, start CPUs, and run code on the machine. That is a test harness
  for the whole model that needs no kernel. The tests are scripts of ours
  that use the client library (MIT at v1.9.9) on the socket of H3. The
  library is fetched with m1n1 and is not committed.
- **P5. What P2 to P4 prove, and what they do not.** They prove that the
  model does what we read in a document or in a driver. They cannot prove
  that a real M1 does the same (D6).
- **P6. "The guest boots", made stronger.** A boot is one bit. The tests
  read more from the guest: the kernel log has no probe error for a T1
  device (the method of `raspi:RO3`, with an allow-list). The counts in
  `/proc/interrupts` move for the IRQs, the FIQs and the IPIs. The feature
  line of `/proc/cpuinfo` is the public line less C8. `nproc` is 8. A file
  written to the NVMe disk has the right checksum after a reboot. `perf
  stat` counts. Snapshots restore under load.
- **P7. How the guest software runs in CI.** All of it is open, so CI builds
  it. Nothing built is committed.
  - m1n1, U-Boot and a Linux kernel are built from sources pinned by commit
    and sha256, with `clang` and `ld.lld` (helios has both and has no GNU
    cross compiler, M8), into the CI cache under a key of the pins. The
    kernel configuration is a text file of ours in the tests, and it grows
    with the stages (S1). The initramfs is a static busybox from the pinned
    Alpine that the guest assets use already, with an `init` of ours.
  - The boots run in `just ci::hv-gate`, not in `just ci::check`: a kernel
    build takes minutes and a boot on the emulator takes minutes
    (`raspi:RO4` decides the same). `just ci::check` holds P2, P3 and the
    recorded vectors.
  - The last stage also boots the kernel of a distribution for these
    machines, unchanged, fetched by URL and sha256 (U7).
- **P8. A second view of the same hardware**: W7. OpenBSD runs on these
  machines with drivers written by other people. Where its driver and the
  Linux driver expect the same of a device, the fact is firmer. Booting it
  on the model is a stage of its own (G4), because it finds what Linux never
  touches.

| Part | P1 lockstep | P2 to P4 against the documentation | P6 a guest | Mark |
|---|---|---|---|---|
| Instruction sets, 16K, PAN and the rest of #1235 | yes | | Linux | E |
| EL2 with VHE | yes | | m1n1, Linux | E |
| Stage 2 and traps | yes | | KVM, the m1n1 hypervisor | E |
| Pointer authentication, instructions and keys | yes, with QARMA5 | | Linux, OpenBSD | E. The function of `apple-m1`: ours (C4, X1; Z22 F3) |
| The boot stage and the ADT | | V2 | m1n1 | E |
| AIC, FIQ sources, fast IPI | | P2, P3, P4 | m1n1, Linux | E |
| Serial port, watchdog, power manager, CPU start | | P3, P4 | m1n1, U-Boot, Linux | E |
| The stored register rows (A1) | | P2 (access only) | none | D |
| HID behaviour bits, `SIQ_CFG` 3, deep WFI | | P2 | none | D |
| SPRR, GXF | | P2, P4 | m1n1 (start, enter, exit) | E in part |
| Core PMU | | P2 | Linux `perf` | E |
| Mailbox, RTKit, SART, NVMe | | P3 | U-Boot, Linux | E |
| SMC | | P3 | Linux | E for the keys Linux asks |
| DART | | P3 | U-Boot, Linux | E |
| USB path, network | | P3 | Linux | E |
| The display coprocessor | | P3 | the Asahi kernel | E for one protocol version |
| The SError of an unmapped access | | P2 | none | D |

## S7. Stages, features and cards

### Stages

Each ends in a guest that boots further (D7).

- **G1. Serial console.** m1n1 prints its banner, starts eight CPUs, and
  boots Linux with a 16K kernel at EL2 to a shell in an initramfs on the
  serial port. The same m1n1 with U-Boot as payload reaches the U-Boot
  prompt. The m1n1 proxy answers.
- **G2. Disk, then network.** U-Boot finds the NVMe disk and starts a
  distribution from it. Linux mounts its root there, reboots and powers off
  through the SMC, and reaches a lab network through a USB adapter. The
  vmlab agent answers.
- **G3. Display and input.** First the framebuffer that the boot stage hands
  over, with a USB keyboard and tablet. Then the display coprocessor.
- **G4. Depth.** What makes the model closer and what no stage above needs:
  stage 2 for a hypervisor in the guest, SPRR and GXF, the PMU, the PCIe
  network, deep sleep, the SError of an unmapped access, a second guest
  (OpenBSD).

### The feature list

"Linux only" is the size in a model that only has to boot Linux. "Faithful"
is the size in this design. A dash means the part is not needed.

| Code | Feature | Stage | Linux only | Faithful | Mark | Depends on |
|---|---|---|---|---|---|---|
| N1 | The machine `apple-m1` (J274): the map, the boot stage, the Mach-O loader, the ADT builder (H1, H2, B, V) | G1 | M | M | E | |
| N2 | The CPU model `apple-m1`, two core types, a model per vCPU, the 364 rows (C1, C2, A1, A2) | G1 | S (one type, the rows a boot touches) | M | E, and D for most rows | `v8x:Y9` |
| N3 | EL2 with VHE for a host kernel (E3 to E8) | G1 | - | L | E | `v8x:Y2`, `v8x:Y6` |
| N4 | Stage 2 and the traps (E9) | G4 | - | L | E | N3 |
| N5 | The serial port (H3) | G1 | S | S | E | |
| N6 | The AIC and the FIQ sources, with the fast IPI (H4, H5, A2a, A2b) | G1 | M | M | E | |
| N7 | Power manager, CPU start, watchdog, the register files (H6 to H10) | G1 | S | M | E | |
| N8 | DART (K1) | G2 | - | M | E | |
| N9 | ASC mailbox (K2) | G2 | - | S | E | |
| N10 | The RTKit protocol (K3) | G2 | - | M | E | N9 |
| N11 | SART (K4) | G2 | - | S | E | |
| N12 | NVMe: a core model and the ANS2 front (K5) | G2 | - | L | E | N10, N11 |
| N13 | The core PMU: ten counters, the control and event registers, the interrupt as FIQ. The cycle counter counts instructions. | G4 | - | M | E | N2 |
| N14 | SPMI and the PMIC memory cells (boot stage, RTC offset) | G2 | - | S | E | |
| N15 | The SMC: an RTKit endpoint with keys. Built: the keys that Linux reads and writes for reboot, power-off, the clock, its GPIOs and its sensors. | G2 | - | M | E for those keys | N10 |
| N16 | I2C controller (`apple,i2c`) and the `cd321x` port controller | G2 | - | M | E | N7 |
| N17 | The type C PHY as a register file | G2 | - | S | E | |
| N18 | The DWC3 host: the xHCI core behind an MMIO front, with its two DARTs | G2 | - | M | E | N8, `raspi:RG4` |
| N19 | USB keyboard and tablet on that host | G3 | - | S | E | N18 |
| N20 | A USB network function | G2 | - | M | E | N18, `raspi:RG5` |
| N21 | SPRR | G4 | - | M | E in part | N3 |
| N22 | GXF, with `genter`, `gexit` and `at_as1elx` | G4 | - | M to L | E in part | N21 |
| N23 | The boot framebuffer: a region of RAM named in the video record, which m1n1 turns into a `simple-framebuffer`. A frame source for the native frame protocol, as `raspi:RD7`. | G3 | S | S | E | N1 |
| N24 | The Apple PCIe host and the Broadcom network function (K8) | G4 | - | L | E | N8 |
| N25 | The display coprocessor DCP: RTKit, its transport endpoints, and the display protocol in one version, with mode setting and a swap of surfaces through its DART | G3 | - | XL | E for one version | N8, N10, N23 |
| N26 | virtio-mmio devices beside the Apple ones (K9) | after G1 | S | S, optional (Q3) | E | N1, N6 |
| N27 | The vmlab side: declare, describe, refusals, the agent on the second serial port (`raspi:RV3`), a profile, the manual and the PRD | G2 | M | M | E | N12 |
| N28 | Deep WFI: the state loss and the return at the reset address | G4 | - | S | D until a guest uses it | N2 |
| N29 | The SError of an unmapped access, with the error status registers | G4 | - | S | D | N2 |
| N30 | Pointer authentication on `apple-m1` (C4) | G4 | - | S | E | `v8x:Y13` |

In sum (*est.*), with S as one unit of work, M as 2.5 and L as 6: a model
that only boots Linux to a shell with a virtio disk is about 11 units (N1,
N2 small, N5, N6, N7, N26, N27). The faithful model to the end of G2 is
about 45 units, and N25 is a phase of its own after that. The cards below
cut that work into 16 cards to the end of G2, so several of them are large.
Z4, Z5, Z11 and Z14 are the first to split.

Not in the list: the GPU, which `GS1-GPU.md` designs with cards of its own
(GZ1 to GZ12). Not in the list, and not designed: audio, the radios, the SEP
(X3), the video codecs, the neural engine, Thunderbolt, the other boards of
T8103, the other SoCs.

### Where the open sources end

D2 asks that the design stops where only an Apple binary could answer.

- **X1. The pointer authentication function of the real chip.** Not
  documented by Asahi. Not built. C4 uses a function of ours.
- **X2. What a coprocessor does beyond what an open driver asks of it.** The
  firmware of the NVMe, SMC and display coprocessors is Apple's. The model
  answers the conversation of the open driver and nothing else. A message
  that no open driver sends gets the error answer of the protocol and a log
  line.
- **X3. The SEP.** No open driver needs it to boot. Its firmware is
  encrypted (W1). Absent: no node, no mailbox.
- **X4. The GPU.** The open driver gives the firmware of the GPU coprocessor
  work that only that firmware can do. A model would have to be that
  firmware. Not designed here. The desktop of G3 renders in software.
  Replaced by scope GS1 (card #1683, thread 2, posts 303 and 305): a model
  that answers the open driver's conversation and renders on host Vulkan is
  designed in `GS1-GPU.md`, with the lines where it stops (its GX1 to GX9).
- **X5. The display protocol in versions that the driver of W5 does not
  speak.** N25 builds one version that the driver speaks and no other.
- **X6. The boot ROM, iBoot, the boot policy, the trust cache.** Absent by
  D1. The model starts at m1n1.

### Risks

- **R1.** A register that m1n1 or Linux reads has a value on the real chip
  that the documentation does not give, and the code branches on it. The
  loud log of `3d:G3f` names every access to an unknown register. The first
  boot of each stage is read for it.
- **R2.** The model is self-consistent and wrong (P5). The mitigation is P8,
  a second guest, and Q4.
- **R3.** m1n1 changes. The pins of P7 fix a version. A card that moves a
  pin runs every stage again.
- **R4.** Eight vCPUs are eight host threads on the emulator, and the idle
  loops of m1n1 and Linux use WFI and WFE. The bring-up measures the host
  load of an idle guest.
- **R5.** The RTKit conversation has more states than the driver's happy
  path shows (crash log, power transitions). A model that answers only the
  happy path can hang a driver on resume or shutdown. The tests of N10
  include shutdown and restart of each coprocessor.
- **R6.** The speed of the emulator: an Asahi distribution boots a full
  desktop system. `3e` measures a Debian boot at 44 % of QEMU. Stage G2 sets
  its time limits from a measured boot, as `raspi:RU3`.

### Unknowns, and the card that settles each

- **U1.** Whether m1n1 reaches its proxy with the ADT of V4, and which
  missing node it stops at. Z1. Settled in `Z1-REPORT.md`: it reaches the
  proxy once the boot stage hands it a framebuffer in the video record and
  the ADT ends in a leaf of the root; every missing node is a message.
- **U2.** The exact Apple registers that a Linux boot at EL2 touches. Z3,
  from the loud log. Settled at EL1 in `Z3-REPORT.md`: 31 registers that m1n1
  and Linux touch, all of them rows of the table; the EL2 half waits for Z5.
  Settled at EL2 in `Z5-REPORT.md`: the same 31 and `VM_TMR_FIQ_ENA_EL2`,
  which Linux at EL2 reads and clears.
- **U3.** The ID register fields that C2 leaves open. Z3 lists each with its
  basis.
  Settled in `Z3-REPORT.md`, with the basis of each field.
- **U4.** Whether the kernel of a distribution probes cleanly with the
  absent devices of X2 to X4 (timeouts of the GPU, the SEP, the radios).
  Z14. Settled in part in `Z14-REPORT.md`: the tree of the J274 with the
  absent hardware does not stop a boot of Linux 6.18, and a distribution
  kernel reaches USB only through mainline's DWC3 glue and type C PHY,
  which the machine lacks; the boot of a distribution kernel waits for Z11
  and is read in Z16.
- **U5.** Which display protocol version to speak, and how large its part
  that a console and a desktop use is. Z19 is a paper spike before any DCP
  code. Settled by Z19: 13.5, 13 calls and 5 callbacks for a console (I6),
  and the cards Z23 to Z30 (section "G3 in detail").
- **U6.** Whether distribution kernels for these machines have the
  virtio-mmio driver. Z7. Settled in `Z7-REPORT.md` for one: the kernel of Asahi's
  Arch Linux ARM packages (Linux 7.2.12) has virtio-mmio and virtio-net as
  modules and virtio-blk built in. The same report has the findings of Z7:
  the virtio-mmio transport was new work (the slots of `virt` are empty),
  and m1n1 puts the `virtio@` nodes into the Linux tree in reverse order.
- **U7.** Which distribution image can be put on the disk without Apple's
  installer steps, and how. Z14. Settled in `Z14-REPORT.md`: a package of
  the Fedora Asahi Remix installer (ESP, `boot.img`, `root.img`) written to
  a GPT disk as it is, without the vendor firmware, booted by P7's m1n1
  and U-Boot; the packages rotate, so the pin is a copy in the CI cache:
  `hv/scripts/asahi-fedora.sh` pins the package by URL and sha256, and
  `ci::hv-gate` keeps it in `asahi-g1/fedora` of its cache directory, checks
  the sum at each run and downloads it only when no copy is there (card
  #1517). The gate builds the disk and runs the Z16 test since F9 and F10
  of `Z16-REPORT.md` are fixed (card #1519).
- **U8.** The instruction count of each boot and the host load of eight
  idle vCPUs. Z2 and Z5. Settled at EL1 in `Z2-REPORT.md`: Linux reaches
  its initramfs shell after 1.5 billion instructions at 1 vCPU and 15.5
  billion at 8 (most of them the WFE spin of m1n1's secondaries before
  Linux takes them), and an idle guest of 8 vCPUs takes about 1 % of one
  host CPU. The same report has the findings of Z2: m1n1 stops the Linux
  tree at its `gpu` alias without an ADT `/arm-io/sgx`, and needs a serial
  number, a manufacturer and a unique chip number in the ADT. At EL2 with
  16K pages (`Z5-REPORT.md`) Linux reaches its shell at 8 vCPUs after 12.6
  billion instructions.

### Cards

Every card ends with `just ci::check` at exit 0, lists the sources that it
read (W1 to W9), keeps D1 to D3 and `3d:X1` to `3d:X3`, and gives each part
it builds the mark E or D with the guest that exercises it. "Seam" is a test
at the control socket of `vmlab-hv`, which the hv specification calls seam
S1. "With" names the cards that can run at the same time. A card of #1235 is
named `v8x:Yn`.

| Card | Title | What to do | Proof | After | With |
|---|---|---|---|---|---|
| Z1 | asahi: the machine, the boot stage and the serial port, to the m1n1 banner | N1 and N5: `Machine` gains a value, the map, the Mach-O loader, the boot arguments, the ADT builder with the tree of V4, the serial port, the P7 build of m1n1. The CPU is `vmlab-v8.0` at EL1 (E2), where m1n1 writes no Apple register on its way to the proxy (M4). U1. | V2. Seam: m1n1 prints its banner and "Running proxy" on the serial socket. A P4 script reads and writes memory through the proxy. | none | Z4, `v8x:Y1` to `v8x:Y9` |
| Z2 | asahi: the AIC, the FIQ sources, the power manager and the watchdog, to a Linux shell at EL1 | N6 and N7. The CPU of E2: the M1 part number and the stored rows of M2. The P7 build of a 4K kernel and the initramfs. U8. | P3 for the AIC and the watchdog. P4: an IPI and a timer FIQ through the proxy. Seam: m1n1 starts the vCPUs, and Linux reaches the initramfs shell at 1, 2 and 8 vCPUs. P6 for `/proc/interrupts`. A watchdog reboot comes back to the shell. | Z1 | Z3, Z4 |
| Z3 | asahi: the CPU model `apple-m1` | N2: a model per vCPU, the two core types, `MIDR_EL1`, `MPIDR_EL1`, `AIDR_EL1`, the 364 rows from a table, A2, the Undefined hook with A5c. U2 and U3. | P2 for the rows and the fast IPI. Seam: m1n1 names both core types and writes its per-core setup with no unknown-register line in the log. Linux prints the feature line of C2. | Z1, `v8x:Y9` | Z2, Z4 |
| Z4 | EL2 with VHE in the aarch64 core | E3 to E8. No machine uses it yet. | E8: the group `el2`, 100,000 instructions per stream kind without a difference. `3e:K1` and `3e:K2` for the changed TLB keys. The rows of the bench do not move for `vmlab-v8.0`. | `v8x:Y2`, `v8x:Y6` | Z1 to Z3 |
| Z5 | asahi G1: m1n1, U-Boot and a 16K Linux at EL2 | The entry at EL2 with E2H fixed (E1), A2b, the 16K kernel, U-Boot as payload, snapshots and reset of the machine, the `ci::hv-gate` recipe of P7. | Seam: Linux at EL2 to the shell at 8 vCPUs, with `CurrentEL` and the page size read in the guest. The U-Boot prompt. The snapshot tests at the seam. P6. | Z2, Z3, Z4, `v8x:Y7` | Z6, Z7 |
| Z6 | asahi: the Apple PMU | N13. | P2. `perf stat` in the guest counts instructions and takes an overflow interrupt. | Z5 | Z7 to Z11 |
| Z7 | asahi: virtio-mmio beside the Apple devices | N26, only by the answer to Q3. U6. | Seam: Linux mounts a root from virtio-blk and gets a lease on virtio-net. | Z2 | Z3 to Z6 |
| Z8 | asahi: the ASC mailbox and the RTKit protocol | N9 and N10: the mailbox, and a coprocessor as a state machine with the service endpoints. One test coprocessor with no function. | P3 with the conversation as a script, with shutdown and restart (R5). Seam: the Linux RTKit driver boots the test coprocessor, named in a test tree. | Z5 | Z9, Z10 |
| Z9 | asahi: DART | N8 and the memory wrapper of K1. | P3. Seam: a virtio-mmio test device placed behind a DART in a test tree does DMA through it. | Z5 | Z8, Z10 |
| Z10 | An NVMe core model | The part of N12 that is standard NVMe, on `DiskImage`, as a PCI function on `virt` first, where QEMU's `nvme` device is the oracle through qtest. | The register oracle. Seam: Debian on `virt` boots from it. | none | any |
| Z11 | asahi: SART and the ANS2 front, to a root on NVMe | N11 and the Apple front of N12. `DiskBus` gains a value. | P3. Seam: U-Boot lists the disk, Linux mounts its root, a checksum survives a reboot, a snapshot under load restores. | Z8, Z10 | Z12, Z13 |
| Z12 | asahi: SPMI and the SMC | N14 and N15. | P3. Seam: `reboot` and `poweroff` in the guest do that to the machine, and the guest clock is the host clock. | Z8 | Z11, Z13 |
| Z13 | asahi: I2C, the port controller and the PHY | N16 and N17. | P3. Seam: Linux reports a device on each type C port. | Z5 | Z11, Z12 |
| Z14 | asahi: the DWC3 host and a USB network function | N18 and N20. U4 and U7. | Seam: a lease from the lab's DHCP and a 100 MiB transfer with a checksum in both directions. | Z9, Z13, the xHCI core split of `raspi:RC7` | Z12 |
| Z15 | vmlab: declare, describe and reach an Apple M1 machine | N27. | An e2e scenario: a lab with the machine reaches agent ready and `vmlab exec` runs. | Z11, Z12 | Z14 |
| Z16 | asahi G2: acceptance | What the boots still miss. A distribution from the NVMe disk through U-Boot (U7). | P6 in full. The manual checklist of `raspi:RO7`, without its line 6. `ci::hv-gate` green. | Z14, Z15 | Z17 |
| Z17 | asahi: the boot framebuffer, keyboard and tablet | N23 and N19. | Seam: a screenshot of the text console matches the text, and keys typed through the control socket arrive. | Z5 for N23, Z14 for N19 | Z16 |
| Z18 | asahi: SPRR and GXF | N21, then N22. `AIDR_EL1` gets the GXF bit. | P2. P4: guarded calls through the proxy. Seam: m1n1 starts GXF at boot, and the boots of G1 pass unchanged. | Z5 | any |
| Z19 | asahi: the display coprocessor, a paper spike | U5: read W5, choose the protocol version, list the endpoints and calls that a console and a desktop use, size N25 in cards. No feature code. The result is an addition to this document. | The addition, with its sources. | Z8, Q2 | any |
| Z20 | asahi: stage 2 and the traps | N4. | The lockstep of E9. Seam: KVM in the guest starts a small guest. | Z5 | any |
| Z21 | asahi: the PCIe host and the Broadcom network function | N24, only by the answer to Q6. | P3. Seam: the lease and the transfer of Z14 on the wired port. | Z9 | any |
| Z22 | asahi: a second guest, deep WFI, the SError | OpenBSD to a shell on the serial port (P8), N28, N29, N30 when `v8x:Y13` exists. Each difference that OpenBSD finds is a finding with its fix. | Seam: the OpenBSD boot. P2 for N28 and N29. | Z16 | any |

Z1 and Z4 have no dependency on each other, and Z4 waits only for cards of
#1235. So two agents start at once, beside the cards of #1235. Z10 can start
today. Z10 is built (card #1292): its proof is in
`verification-z10.md`. The cards of N25 are written by Z19: Z23 to Z30.

Z2 is built (card #1334): its proof is in `Z2-REPORT.md`.

Z3 is built (card #1439): its proof is in `Z3-REPORT.md`. A2d is not
built, because W1 gives the behaviour of `SIQ_CFG_EL1` for the AICv2 and
the M1's AIC is version 1 (its finding F1).

Z5 is built (card #1440): its proof is in `Z5-REPORT.md`. Stage G1 holds:
under `apple-m1` m1n1 and Linux with 16K pages run at EL2 to the shell at
8 vCPUs, U-Boot as payload reaches its prompt, and the machine takes
snapshots and resets. P7 differs in one place: U-Boot is built with Arm's
GNU toolchain that `scripts/guest-toolchains.sh` pins, because ld.lld
misplaces its `.bss` overlay (its finding F2). m1n1 and Linux stay on
clang and ld.lld.

Z6 is built (card #1464): its proof is in `Z6-REPORT.md`. N13 holds under
`apple-m1`: `perf stat` in Linux at EL2 counts instructions and cycles,
and `perf record` takes the PMU's overflow FIQ once for each sample. P7
adds a static `perf`, built with the same GNU toolchain as U-Boot, as
helios has no other C library for aarch64.

Z8 is built (card #1465): its proof is in `Z8-REPORT.md`. Linux's own
RTKit library boots the test coprocessor that a test tree names, through
the ASC mailbox, and brings it back from idle, shutdown, quiesce and a
restart of its CPU (R5). The coprocessor sees physical addresses until
Z9 gives it a DART.

Z9 is built (card #1466): its proof is in `Z9-REPORT.md`. The DART (N8)
and its memory wrapper exist, and a test DART with a virtio-blk device
behind it sits on every Apple machine outside the ADT, which a test tree
names. m1n1 cannot hand a virtio node with `iommus` to Linux, so the test
device is not a transport of Z7 (its "Why the test device is not in the
ADT").

Z12 is built (card #1481): its proof is in `Z12-REPORT.md`. Linux's
SMC drivers reboot and power off the machine through `MBSE`, and its RTC
reads the SMC's `CLKM` and the PMIC's offset over SPMI, so the guest's
clock is the host's. The proof runs on Linux 7.3.7, because 6.18 has no
driver of the SMC's RTC (its finding F1); 7.3 also reads `ICH_VTR_EL2` at
EL2, which `apple-m1` now has (F2).

Z13 is built (card #1467): its proof is in `Z13-REPORT.md`. Linux
reports a port and a partner device for each type C port: the I2C
controllers, the two `cd321x` port controllers on the first bus, and the
USB2 block and the pipe handler of each port's PHY, which only m1n1
writes, as Linux 6.18 has no driver of the PHY (its finding F2). The ADT
now carries power manager tables of our own, so m1n1's power manager is
initialised and Z2's F3 holds no more (its finding F1).

Z18 is built (card #1468): its proof is in `Z18-REPORT.md`. N21 and N22
hold under `apple-m1`, whose `AIDR_EL1` now has the GXF bit: m1n1 sets up
GXF at boot, guarded calls at GL2 and GL1 run through its proxy, and the
boots of G1 pass unchanged. SPRR and GXF live in the aarch64 core
(`gxf.rs`), as a struct of the state and not rows of the table, which has
no room for them (its finding F1).

Z14 is built (card #1482): its proof is in `Z14-REPORT.md`. Each type C
port has its DWC3 host, the xHCI core behind the DWC3 front end of
`raspi:RG4`, with its two DARTs, and a `lan7800` or `lan9514` NIC is a USB
adapter in a port. Linux 6.18 with a test tree that names the DWC3s
(6.18's tree has none) gets a lease from the test's DHCP server and moves
100 MiB each way with the same SHA-256 on both ends. The USB network
functions of `raspi:RG5` now take SET_ADDRESS, which an xHCI sends (its
finding F1).

Z20 is built (card #1469): its proof is in `Z20-REPORT.md`. N4 holds
under `apple-m1`: KVM of the 16K Linux at EL2 initialises in VHE mode and
runs a small guest at EL1 under stage 2, through its faults of stage 2,
two MMIO exits that ISV describes, and its PSCI call; the lockstep group
`el2-s2` runs the streams of `mmu` at EL1 under random tables of stage 2
and random traps of HCR_EL2 against QEMU's `max`. KVM needs the
registers of the GICv3 virtual CPU interface beside the AIC, which the
model stores (its finding F8). The stage of an alignment fault of Device
memory under stage 2 stays open (F3, F4).

Z11 is built (card #1480): its proof is in `Z11-REPORT.md`. U-Boot lists
the ANS2's disk and its partition, Linux mounts its root from it, a
checksum survives a reboot and a snapshot under load restores. The SART
guards the coprocessor's own DMA, its RTKit buffers, and not the I/O,
which the NVMMU's TCBs name (its finding F1, against K4's note). A disk
on `bus = "apple_nvme"` is the namespace.

Z19 is done (card #1483): its result is the section "G3 in detail: the
display coprocessor" below. It settles U5 and sizes N25 as the cards Z23
to Z30.

Z17 is built (card #1490): its proof is in `Z17-REPORT.md`. N23 and N19
hold under `apple-m1`: the boot framebuffer of the video record is a frame
source of the native frame protocol (the display `apple-boot-fb`), a
screenshot of Linux's text console on m1n1's `simple-framebuffer` holds
the text written to it, and keys and pointer input sent over the display
socket reach a USB keyboard and a tablet in type C port 0. They are in
two other USB 2 root ports of the xHCI core and not behind a hub, which
the core cannot reach (its finding F2).

Z15 is built (card #1510): its proof is in `Z15-REPORT.md`. A lab VM
with `board = "j274"` and `m1n1 = "<Mach-O>"` on the `asahi` profile is
the `apple` machine; the e2e scenario `asahi` brings it up on the Mach-O
of the stage `z15`, reaches agent ready on the second serial port, which
vmlab-hv now has as `com2`, and runs `vmlab exec`. The image names the
agent's port through m1n1's variable `chosen.vmlab,agent-uart` (its
finding F3), and the agent now announces itself on `ttySAC` (F1).

Z21 is built (card #1484): its proof is in `Z21-REPORT.md`. N24 holds
under `apple-m1`: the Apple PCIe host with its port registers, its
message interrupts and a DART per port, and a `bcm57762` NIC as the
BCM57762 behind port 2. Linux 6.18's `pcie-apple` brings port 2's link up
and tg3 binds the function with MSI, gets a lease from the test's DHCP
server and moves 100 MiB each way with the same SHA-256 on both ends. The
function's message block keeps its mode over a core reset, which the
driver relies on (its finding F1).

Z23 is built (card #1691): its proof is in `Z23-REPORT.md`. The ADT's
firmware version is `iBoot-8422.141.2`, which m1n1 reads as 13.5 (U5),
and the boots of G1 pass with it. P7 builds the Asahi fork at
`asahi-7.3.4-2` (I11, the stage `z23`), whose kernel reaches the shell at
EL2 with the DCP's node disabled. U10: m1n1 v1.9.9 stops at the GPU's
`uat-*` reserved memory of the fork's tree, and apple-dart at four DARTs
of absent devices, all disabled in the stage's tree (its F1, F2). U11:
the Asahi installer gives an M1 the 13.5 OS firmware (F4).

Z24 is built (card #1703): its proof is in `Z24-REPORT.md`. The boot
stage keeps four display carveouts and the tables of `dcp_dart` and
`disp0_dart` below the framebuffer, outside `mem_size`, and names them in
`/chosen/carveout-memory-map`, `/vram`, `dart-dcp` and `dart-disp0`;
m1n1 v1.9.9 locks `disp0_dart`, writes `/reserved-memory` and
`apple,firmware-compat = 13.5.0`, and the fork's Linux finds `disp0_dart`
locked, binds `apple-dcp` and boots its RTKit (the stage `z24`). The DCP
answers nothing on `0x20`, `0x28` and `0x37` yet, so the driver waits 7 s
for them (its F4).

Z25 is built (card #1712): its proof is in `Z25-REPORT.md`. The DCP
serves IOMFB on `0x37` (I5): the shared memory, the six contexts, nesting,
the table of 13.5, the boot of I6 step 1, and the modes of a display of ours
in the `0xd3` format (1024x768 preferred, 1280x720, 1920x1080). The fork's
Linux prints "DCP booted" and `is_main_display: 0`, and `HDMI-A-1` is
connected with the three modes. The DCP declines swaps until Z26.

Z26 is built (card #1719): its proof is in `Z26-REPORT.md`. The DCP sets
the mode of `A412`, answers swap IDs to `A407`, and keeps the scene of each
`A408`: a background colour and up to four surfaces in the formats of I7,
read through stream 0 of `disp0_dart`. The display shows the boot
framebuffer until the first swap and the composed scene from then on, in
the mode's size (I13). Each swap completes with `D589` on the asynchronous
context at a vertical blank of the mode, which the machine's clock drives.
The scene, the mode and the swaps owed are in the DCP's snapshot section.

Z28 is built (card #1720): its proof is in `Z28-REPORT.md`. The DCP
serves AFK on `0x20` and `0x28` (I7): the buffer of `GETBUF`, the two
rings, the queue entries and the EPIC headers, the system service, and the
DP-AV service matched by its `EPICName`, whose call of group 1 and command
7 hands the AP an EDID of ours: one base block with a detailed timing for
each of Z25's modes, the preferred first, and Z25's image size. Neither
endpoint times out in the fork's Linux, and the connector's `edid` in sysfs
is the model's.

Z27 is built (card #1739): its proof is in `Z27-REPORT.md`. The DCP
keeps the power of the last `A472` (I7): off, the display is black at the
mode's size, and on, the scene comes back. `A467` drops the swaps owed.
A wake that finds RTKit on, which a driver bound again sends, starts the
conversation again with `HELLO` (R5), and IOMFB's conversation ends with
it while the display keeps its power, mode and scene. AFK tears its
service down before `SHUTDOWN_ACK`. DPMS off and on, and an unbind and a
bind of `apple-drm`, each return the picture in the fork's Linux.

Z29 is built (card #1740): its proof is in `Z29-REPORT.md`. The ADT
names the DCP to m1n1 as a J274 does: `/arm-io/dcp` with its first child,
the stream of `dart-dcp` in `mapper-dcp`, and `/arm-io/disp0` with
`external`. m1n1 v1.9.9 boots the DCP's RTKit, starts `disp0-service` on
endpoint `0x23` over AFK, finds the display with Z25's modes and one
colour mode of 24 bits, sets 1024x768, puts its framebuffer on the display
in its 30-bit format and puts the DCP to sleep. The fork's Linux boots the
DCP again after it.

Z30 is built (card #1741): its proof is in `Z30-REPORT.md`. The DCP
applies the colour matrix of `A422` (DRM's CTM, S31.32 by rows) to the
blended frame and keeps it over a new conversation and in its snapshot.
The stage `z30` is the fork of z26 with AF_UNIX and a Wayland compositor
of ours with software rendering (`scripts/asahi-desktop/`), which flips
the primary and the overlay plane in each atomic commit with a CTM set.
240 page flips of the compositor are 240 swaps with both surfaces and 240
`D589`, one every 16.9 ms of the guest's clock, and the screenshot shows
the desktop and the overlay through the matrix. N25 is complete.

The GPU is designed in `GS1-GPU.md` (card #1683): the firmware interface of
G13 at 13.5, the command stream, the shader translator and the frame path,
as the cards GZ1 to GZ12. GZ2 waits for Z8 and Z23.

The lead files the cards. This document creates none.

## G3 in detail: the display coprocessor (Z19)

The paper spike of row Z19. It adds no feature code. The codes `I1` to
`I14` are new and stable. Cards Z23 to Z30 are new rows of the card list.

### What was read

- **W5 at tag `asahi-7.3.4-2`** (commit `201be96d`, 2026-11-16, Linux
  7.3.4): `drivers/gpu/drm/apple/` whole, 12,711 lines (*measured*:
  `dcp.c` 1,417, `iomfb_template.c` 1,495, `afk.c` 1,181, `parser.c`
  1,066, `apple_drv.c` 713, `plane.c` 670, `dptxep.c` 640, `iomfb.c` 570,
  the three version files about 115 each), `drivers/iommu/apple-dart.c`,
  `drivers/soc/apple/Kconfig`, and `arch/arm64/boot/dts/apple/t8103.dtsi`,
  `t8103-jxxx.dtsi` and `t8103-j274.dts` of the fork. The licence of the
  DRM files is `GPL-2.0-only OR MIT` (their SPDX lines). Read for facts
  under D3. Nothing is copied.
- **W2, m1n1 v1.9.9** (the pin of P7): `src/kboot.c`, `src/display.c`,
  `src/dcp.c`, `src/dcp_iboot.c`, `src/firmware.c`, `src/cpufreq.c`.
- **W3, m1n1 at `5d915bad`** (GPL-2.0-or-later, read for facts under Q2):
  the same files, for the differences from v1.9.9.
- **W4 at `7cd8495c`** has no `drivers/gpu/drm/apple` (the GitHub contents
  API answers 404 for that path, and 200 for `drivers/gpu/drm/adp`, the
  Touch Bar pipe). So the *from memory* line of the summary holds: only the
  fork has the DCP driver.

### The findings

- **I1. The protocol version is a property of the Linux tree, written by
  m1n1 from the ADT.** The driver reads `apple,firmware-compat` from its
  node and accepts `12.3.0`, `13.5.0`, `14.7.0`, and `13.3.0` when
  `apple,firmware-version` is `13.5.0` (`dcp_check_firmware_version`).
  Anything else is "not supported", and the driver does not bind. m1n1
  writes both properties (`dt_set_dcp_firmware`) from the OS firmware
  version, which it parses from the string `firmware-version` of the ADT's
  `/chosen` (`firmware_init`). m1n1 v1.9.9 maps 12.3.1 and 12.4 to 12.3,
  13.5 beta 4, 13.5 and 13.6.1 to 13.5, and every other version to itself.
  v1.9.9 has no 14.7 in its table. W3 adds 14.7.
- **I2. Today's ADT string makes the driver refuse.** `apple.rs` writes
  `iBoot-7429.61.2`, which m1n1's table names 12.1. m1n1 then writes
  `12.1.0` as the compatible version, and the driver does not bind. The
  first card of N25 changes the string ("U5 settled" below).
- **I3. Three versions, one transport.** The versions differ in the tags
  of the calls (13.5 names `start_signal` `A401` and `swap_submit` `A408`,
  14.7 names the latter `A407`), in the numbers of the callbacks (12.3
  `D116` is 13.5 `D120`), in one callback that 12.3 lacks (`D6`,
  `set_frame_sync_props`), and in the layout of the swap request (a second
  array of five surfaces from 13.2, six from 14.0, the backlight field
  from 14.7). The transport,
  the boot order and the meaning of each call are the same. A version is a
  table of tags and numbers and two struct layouts.
- **I4. The DCP is an ASC with four RTKit endpoints that Linux starts on
  J274.** The node is `apple,t8103-dcp` at `0x2_31c0_0000` (`CPU_CONTROL`
  at +0x44, `RUN` bit 4, as Z8's ASC), with its mailbox at `0x2_31c0_8000`
  and AIC IRQs 427 to 430. Linux sets `RUN`, boots RTKit (Z8's
  conversation), and starts these application endpoints (`dcp_start`):
  `0x20` system (AFK), `0x28` DP-AV service (AFK, only without a panel,
  which J274 has), and `0x37` IOMFB. `0x29` (audio) starts only with the
  module parameter `hdmi_audio`. `0x23` (the iBoot interface) and `0x2a`
  (DPTX) start only with a `dp-phy`, which J274 has not: its HDMI port has
  no Type-C PHY. `0x21`, `0x22`, `0x2b` and `0x2d` are never started.
- **I5. The IOMFB transport** (`iomfb.c`): the AP allocates 1 MiB of
  shared memory and sends `SET_SHMEM` with its DART address. The DCP
  answers `INITIALIZED`. Every later message names a context (callback 0,
  command 2, async 3, out-of-band callback 4, command 6, async 7), an
  offset and a length in the shared memory. A packet is a header (a
  reversed four-character tag, the input length, the output length), the
  input, then room for the output, aligned to 64 bytes. Calls nest up to
  depth 8, each answered by an ack on the same context. The AP's calls
  are tags `Annn`. The DCP's callbacks are tags `Dnnn`, and the AP has a
  handler for 64 of them in 13.5.
- **I6. What a console uses**, in 13.5 tags. The DCP model answers 13
  calls and makes 5 callbacks:
  1. Boot: the AP calls `A401` start_signal. Inside it the DCP calls
     back `D120` (boot_1), and inside that the AP calls `A373`
     set_create_dfb, `A445` create_default_fb, `A029`
     setup_video_limits, `A466` flush_supports_power, `A000`
     late_init_signal and `A463` set_display_refresh_properties, then
     acks `D120`.
  2. The modes: the DCP sends the dictionaries `TimingElements` (each mode
     with its `ColorModes`) and `DisplayAttributes` with `D126`, `D127`
     and `D128` (start, chunks of 4 KiB, end with the key). Their format
     is a header byte `0xd3` and tagged values of six types: dictionary,
     array, 64-bit integer, string, blob, bool (`parser.c`).
  3. Start: the AP calls `A426` get_color_remap_mode, `A449`
     enable_disable_video_power_savings, `A456` first_client_open and
     `A411` is_main_display. The answer 0 (an external display) makes
     the driver honour `D576` hotplug. The connector is connected when
     step 2 gave at least one mode.
  4. Mode set: `A412` set_digital_out_mode with a colour mode and a
     timing mode ID from step 2.
  5. Each frame: `A407` swap_start answers a swap ID, `A408` swap_submit
     names up to four surfaces (DART address, a DCP fourcc, stride,
     size, source and destination rectangles) and a background colour.
     The DCP later calls back `D589` swap_complete with that ID, and the
     driver sends the DRM page-flip event from it. A desktop's frame rate
     is therefore the rate of `D589`.
- **I7. What a desktop adds.** `A472` set_power_state, `A467`
  abort_swaps_dcp, `A457` last_client_close, `A441` set_parameter_dcp and
  `A410` set_display_device for DPMS off and on and for unbind, `A422`
  set_matrix when a compositor sets a colour matrix, the second surface
  (`apple,iomfb-surfaces = <1 1 0 0>` gives T8103 a primary and one
  overlay plane, and no cursor plane), the formats a compositor picks
  without a GPU (`XRGB8888`, `ARGB8888`, `XBGR8888`, `ABGR8888`,
  `XRGB2101010`, `ARGB2101010`), and the EDID from endpoint `0x28`.
  Without `0x28` the driver logs a timeout of 1 s and uses the modes of
  step 2 alone. Endpoint `0x20` gives nothing a desktop needs. Without it
  `afk_start` waits 1 s and Linux goes on.
- **I8. The callbacks that the model never makes** are a choice, not a
  gap. The driver answers them with fixed values (`true`, `false`, zero, a
  no-op), so they only matter to a firmware that asks: the services and
  properties of `D100` to `D115`, the buffer and mapping requests `D201`,
  `D202`, `D411`, `D451`, `D452`, `D454`, the bandwidth `D3` and `D129`,
  the time `D209`. A real DCP uses them for its own memory and registers.
  A Rust DCP has neither (X2). The model never asks, so the `disp-0` to
  `disp-4` regions and the bandwidth registers of `pmgr_dcp` that the node
  names stay T3. Linux maps none of them itself.
- **I9. Two DARTs and their memory.** The DCP reads the shared memory
  through `dcp_dart` (`0x2_3130_c000`, stream 0, the window `0` to
  `0xfc00_0000` of the five-cell `iommus`). It reads the surfaces through
  `disp0_dart` (`0x2_3130_4000`, stream 0 for the display subsystem,
  stream 4 for its PIO DMA). Both share AIC IRQ 445 and the power domain
  `disp0_cpu0`. They are Z9's DART twice. m1n1 locks `dart-disp0`
  (`dart_lock_adt` in `dt_set_display`, both versions), so Linux takes its
  locked path: it reads the TTBRs and writes into the tables that are
  already there. Z9 built the lock but no Linux has run that path on it.
- **I10. m1n1 needs iBoot's display memory in the ADT.** With a `dcp`
  alias in the Linux tree, which the fork's tree has, m1n1's
  `dt_set_display` reads `/chosen/carveout-memory-map` for `region-id-50`,
  `57`, `94` and `95`, and `/vram`, finds their DART addresses in the
  tables of `dart-dcp` and `dart-disp0`, and writes `/reserved-memory`
  nodes. A missing region is an error that stops the Linux tree. The
  driver needs the `framebuffer` region (`apple_get_fb_resource`). The
  boot stage (B2) plays iBoot here: it reserves the regions, maps them and
  the boot framebuffer in both DARTs, and names them in the ADT. The
  regions hold nothing for a Rust DCP. The values are ours (V3, place 4).
- **I11. The kernel of G3 comes from W5.** P7 builds mainline Linux, which
  has no DCP driver. G3 builds the fork at a pinned tag, 16K, with
  `DRM_APPLE`, `APPLE_RTKIT`, `APPLE_MAILBOX` and `APPLE_DART`, and the
  fork's J274 tree less its `gpu` alias (Z2's finding). `DRM_APPLE` needs
  no Rust. `APPLE_PMP_REPORT`, which it selects, is in the fork. Other
  nodes of the fork's tree that m1n1 v1.9.9 may stop at are U10.
- **I12. m1n1 also speaks to the DCP, on J274.** With `/arm-io/disp0` and
  its `external` property in the ADT, as a real J274 has, m1n1 reconfigures
  the display through endpoint `0x23` before Linux: the EPIC service
  `disp0-service` on AFK, with `SET_POWER`, `GET_HPD`,
  `GET_TIMING_MODES`, `GET_COLOR_MODES`, `SET_MODE`, `SWAP_BEGIN`,
  `SWAP_SET_LAYER` and `SWAP_END` (`dcp_iboot.c`). Without `disp0`, as
  today, m1n1 prints that the node is missing and keeps the video record
  of the boot stage. Linux needs neither.
- **I13. The boot framebuffer hands over in place.** The driver removes
  the `simple-framebuffer` device (N23) by its address, and the first swap
  clears the surfaces to black. Until then the DCP shows what the boot
  stage put in the video record. So the frame source of N23 becomes the
  DCP's composed frame at the first swap, not before.
- **I14. No Apple data is needed.** Every value the DCP model sends is a
  mode list, an EDID and swap IDs of ours. The firmware-version string is
  an identifier (V6, Q5). The driver never checks a value only a real
  DCP could give. So Q4 gets no new reason from the DCP.

### U5 settled: the version is 13.5

The model speaks 13.5, and the ADT's `/chosen` `firmware-version` and
`system-firmware-version` become `iBoot-8422.141.2`, the string that
m1n1's table names 13.5. The reasons:

- The pinned m1n1 v1.9.9 maps a version to 12.3 or 13.5 only (I1). 14.7
  needs a newer m1n1, and a pin moved for that alone runs every stage
  again (R3).
- 13.5 is the version that the driver treats as its main one: its DPTX
  support exists for 13.5 only, and m1n1 v1.9.9 refuses DPTX on any other.
- Of 12.3 and 13.5, the later is the one that newer Asahi installs use
  (*from memory*, U11).
- A second version later is a second table of tags and numbers (I3): size
  S, by X5 only on request.

What the change of string costs: m1n1 v1.9.9 branches on the version in
seven files. One branch is on the path of the G1 boots: `cpufreq_fixup_cluster`
sets a bit of the cluster state up to 13.3 and not at 13.5. The others
are the ISP, the GPU, the dcpext reservations of other chips, DPTX, the
iBoot interface and the display's power cycle, which the G1 trees do not
reach. Z23 runs the boots of G1 again after the change.

### N25 in cards

| Card | Title | What to do | Proof | After | With |
|---|---|---|---|---|---|
| Z23 | asahi: the fork kernel and the 13.5 identity | I11 and the string of U5. The P7 stage of the W5 kernel and tree, built in `ci::hv-gate`'s cache. U10, U11. | Seam: the boots of G1 pass unchanged with the new string. The fork kernel reaches the shell at EL2 with the DCP node disabled. | Z5 | Z28 |
| Z24 | asahi: the display DARTs, the display memory and the DCP's ASC | I9, I10: the two DART instances on the map, the boot stage's carveouts, `/vram` and their mappings, the ADT nodes. The DCP's ASC and mailbox with an RTKit coprocessor that announces `0x20`, `0x28`, `0x37` and the service endpoints, and answers nothing on them. | P3 for the boot stage's tables. Seam: m1n1 writes the `/reserved-memory` nodes and `apple,firmware-compat = 13.5.0`. Linux reports `disp0_dart` locked, binds `apple-dcp` and boots its RTKit. | Z8, Z9, Z23 | Z28 |
| Z25 | asahi: the IOMFB transport, the boot and the modes | I5, I6 steps 1 to 3: the shared memory, the six contexts, nesting, the 13.5 table, the serializer of the `0xd3` format, a mode list of ours. | P3 with the boot conversation as a script, its order taken from the driver. Seam: Linux prints "DCP booted" and `is_main_display: 0`, and `HDMI-A-1` is connected with the model's modes. | Z24 | Z28 |
| Z26 | asahi: mode set, swaps and the frame | I6 steps 4 and 5, I13: surfaces read through `disp0_dart`, composition of two surfaces with the background into the frame source of N23, the formats of I7, `D589` paced by the mode's refresh rate. The DCP's state in the snapshot. | Seam: a screenshot of fbcon on `appledrm` matches the text, keys of Z17 arrive, and the frame changes with a mode set. A snapshot restores the picture. | Z25, Z17 | Z27, Z28 |
| Z27 | asahi: DCP power and teardown | I7's power calls, DPMS, unbind and bind of the driver, the RTKit shutdown and restart of R5 with IOMFB state. | P3. Seam: DPMS off and on, and `appledrm` removed and loaded again, each return the picture. | Z26 | Z28 |
| Z28 | asahi: AFK and the DCP's EPIC services | The AFK ring buffers and EPIC (I7): the system service and the DP-AV service with an EDID of ours that agrees with the mode list. | P3. Seam: the EDID reads back from sysfs, and the two timeouts of I7 are gone from the log. | Z24 | Z25 to Z27 |
| Z29 | asahi: m1n1's display interface | I12: `disp0` with `external` in the ADT and the `disp0-service` calls on Z28's AFK. | Seam: m1n1 logs its mode set through the DCP, and the boots of G3 pass. | Z26, Z28 | Z30 |
| Z30 | asahi G3: a desktop on the DCP | A Wayland compositor with software rendering on the fork kernel: both planes, the colour matrix, page flips paced by `D589`. | Seam: a screenshot of the desktop, and one `D589` for each page flip the compositor counts. | Z26, Z27 | Z29 |

**The size.** Z24, Z25, Z26, Z28 and Z29 are M, Z23, Z27 and Z30 are S.
In the units of the feature list that is 15.5 units, more than all of G1.
N25 stays XL. A console needs Z23 to Z26 (8.5 units). A desktop needs Z27
and Z30 beside them. Z28 removes 2 s of boot and gives the EDID. Z29 is
the faithful J274 boot by D4, and no Linux needs it.

**New unknowns.** U10: which nodes of the fork's tree m1n1 v1.9.9 stops
at beyond `gpu`. Z23. U11: which OS firmware version the Asahi installer
puts on an M1 today. Z23 reads the installer and records it. If it is not
13.5, the version choice above still holds for the reasons of m1n1 and
the driver.

### How to read again

```sh
# Each into an empty directory. Nothing of them is committed.
git clone --filter=blob:none --sparse --depth 1 \
  https://github.com/AsahiLinux/linux.git linux   # tag asahi-7.3.4-2, 201be96d
git -C linux sparse-checkout set drivers/gpu/drm/apple drivers/iommu \
  drivers/soc/apple arch/arm64/boot/dts/apple
wc -l linux/drivers/gpu/drm/apple/*.[ch] linux/drivers/gpu/drm/apple/epic/*
grep -n firmware-compat linux/drivers/gpu/drm/apple/dcp.c
grep -n IOMFB_METHOD linux/drivers/gpu/drm/apple/iomfb_v13_3.c
grep -n -A25 dt_set_dcp_firmware m1n1-1.9.9/src/kboot.c
grep -n 'iBoot-7429.61.2\|iBoot-8422.141.2' m1n1-1.9.9/src/firmware.c
curl -s -o /dev/null -w '%{http_code}\n' \
  https://api.github.com/repos/torvalds/linux/contents/drivers/gpu/drm/apple?ref=7cd8495c
```

## S8. Questions for the operator

Each has a recommendation. The design follows the recommendation until the
operator answers.

- **Q1. What does the later thing need (D5)?** The order and the depth of
  G3 and G4 depend on it. If it is "other open systems on this model", P8
  moves forward. If it is "a guest hypervisor", N4 moves into G1. If it
  needs the display, N25 is the largest single cost of this design and Z19
  should start early. If the later thing needs an Apple binary to run, it is
  outside this design by D2, and nothing here is sized for it. Recommended:
  name the goal before Z16 is done.
- **Q2. May cards read m1n1 from v2.0.0 for facts?** It is GPL-2.0-or-later
  (W3). The card says "m1n1 (MIT)", which holds up to v1.9.9. D3 already
  allows GPL Linux drivers to be read for facts. Recommended: yes, under the
  same rule, because the newer m1n1 is what Asahi installs and what G2 runs.
  Without it, cards read v1.9.9 and learn the differences by running.
- **Q3. Build the virtio shortcut (N26, Z7)?** It gives a disk and a network
  one card after G1, and it is not the real machine. Recommended: no. The
  disk path (Z8, Z10, Z11) is the next work anyway and does not need the
  DART, and a second way to a disk would be tested and kept for no user. The
  option: yes, as a tool for the tests of later cards.
- **Q4. A Mac as reference, bought or rented, later?** Not sized here (D6).
  The parts where the documentation is thinnest are the first to ask for it:
  the display protocol (U5), the ID registers (U3), the rows marked D.
  Recommended: decide when Z19 reports, not before. Z19 reported: the
  display protocol needs no reference machine (I14).
- **Q5. The three identifying strings of V6** (`J274`, the model name, a
  firmware version string of the form that m1n1 parses). The open software
  selects by them. Recommended: accept. They are names, not Apple data.
- **Q6. The wired network port (N24, Z21)?** It is what the real board has,
  and it is size L for a second way to a network. Recommended: not before
  the goal of Q1 asks for it. The USB adapter is a real configuration too.
- **Q7. The machine: J274?** B1 gives the reasons. The option is the MacBook
  Air (J313): a simpler keyboard, a panel, and no wired network. Recommended:
  J274.
- **Q8. How many vCPUs?** The real machine has eight, and m1n1 removes from
  the Linux tree the CPUs that did not start. Recommended: 8 by default,
  fewer allowed by leaving CPUs out of the ADT, and no other topology.
- **Q9. Pointer authentication** is `v8x:Q2`. This design needs its answer
  for C4 and nothing more.

## How to measure again

```sh
# The sources, each into an empty directory. Nothing of them is committed.
#   AsahiLinux/docs      at 91f1406b   docs/hw/cpu/system-register-dumps.md
#   AsahiLinux/m1n1      tag v1.9.9    (MIT)
#   torvalds/linux       at 7cd8495c   arch/arm64/boot/dts/apple/t8103*.dts*
#   u-boot/u-boot        at ece349ad   configs/apple_m1_defconfig

# M1: the device tree sources
python3 -I measure/asahi.py dts t8103.dtsi t8103-jxxx.dtsi t8103-j274.dts
python3 -I measure/asahi.py dts t8103-pmgr.dtsi

# M2: the Apple register names
python3 -I measure/asahi.py sysregs m1n1/src
python3 -I measure/asahi.py sysregs m1n1/src --skip hv
python3 -I measure/asahi.py sysregs m1n1/src --skip hv --skip chickens
python3 -I measure/asahi.py sysregs linux    # the files listed below

# M3: the documented register set
python3 -I measure/asahi.py dump system-register-dumps.md

# M5: what m1n1 reads from the ADT
python3 -I measure/asahi.py adt m1n1/src

# M8: the tools of the build host
which clang ld.lld dtc qemu-system-aarch64 aarch64-linux-gnu-gcc
```

The Linux files of M2 and of the line counts in S4, all under the root of
W4: `drivers/irqchip/irq-apple-aic.c`,
`drivers/pmdomain/apple/pmgr-pwrstate.c`, `drivers/watchdog/apple_wdt.c`,
`drivers/iommu/apple-dart.c`, `drivers/nvme/host/apple.c`,
`drivers/soc/apple/rtkit.c`, `sart.c` and `mailbox.c` beside it,
`drivers/pinctrl/pinctrl-apple-gpio.c`,
`drivers/spmi/spmi-apple-controller.c`, `drivers/mfd/macsmc.c`,
`drivers/pci/controller/pcie-apple.c`,
`drivers/cpufreq/apple-soc-cpufreq.c`, `drivers/perf/apple_m1_cpu_pmu.c`,
`drivers/i2c/busses/i2c-pasemi-core.c`, `drivers/spi/spi-apple.c`,
`drivers/clk/clk-apple-nco.c`, `drivers/usb/dwc3/dwc3-apple.c`,
`drivers/phy/apple/atc.c`, `drivers/usb/typec/tipd/core.c`,
`drivers/power/reset/macsmc-reboot.c`, `drivers/rtc/rtc-macsmc.c`,
`drivers/gpu/drm/adp/adp_drv.c`, `arch/arm64/include/asm/apple_m1_pmu.h`,
`arch/arm64/kernel/hyp-stub.S`, `arch/arm64/include/asm/el2_setup.h`,
`drivers/tty/serial/samsung_tty.c`,
`drivers/net/ethernet/broadcom/tg3.c`.
