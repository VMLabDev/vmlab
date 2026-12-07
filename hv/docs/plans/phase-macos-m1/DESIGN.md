---
slug: phase-macos-m1
kind: design
created: 2026-12-07
card: 1692
---

# Phase macos-m1 of vmlab-hv: macOS 13.5 on the apple-m1 machine, to a headless guest with the agent

This document is the design of a macOS boot path on the Apple M1 machine
model of vmlab-hv (board J274, `../phase-asahi/DESIGN.md`). The goal line is
a headless macOS 13.5 that the vmlab agent answers from (MS5). It is a paper
design: it adds no feature code, creates no card, and no Apple file was
downloaded, opened or handled to write it.

The codes of this document (`T`, `M`, `L`, `V`, `P`, `H`, `K`, `E`, `B`,
`Y`, `A`, `F`, `MS`, `DP`, `ST`, `MN`, `MR`, `MU`, `MC`, `MQ`, `AM`) are
stable. `S1` to `S12` are the questions of the card, and each has a section.
`G1` to `G11` are the gaps of thread 2 as the card names them: G1 kernel
entry, G2 CPU, G3 platform devices, G4 coprocessors, G5 the SEP, G6 trust
caches, G7 the disk, G8 display and GPU, G9 the vmlab side, G10 speed, G11
the Apple assets rule (built, card #1682). A code with a prefix is a row of
another design: `asahi:` of `../phase-asahi/DESIGN.md`, `gs1:` of
`../phase-asahi/GS1-GPU.md`, `3d:` of `../phase-3d-aarch64/DESIGN.md`, `3e:`
of `../phase-3e-aarch64-jit/DESIGN.md`, `v8x:` of
`../phase-aarch64-v8x/DESIGN.md`, `raspi:` of `../phase-raspi/DESIGN.md`.

A fact marked *measured* was read in the sandbox of the card on 2026-12-07
in a public source, with the commands of "How to read again". A fact marked
*from memory* is what the author remembers of a public text, and the card
that builds the part checks it first. A number marked *est.* is an estimate.
Sizes: S is one card, M is two or three, L is four to eight, XL is a phase of
its own. In sums S is 1 unit of work, M is 2.5 and L is 6, as in
`asahi:` "The feature list".

**One limit of this document.** The card says to read S1 to S12 in thread 2,
post 321. The worker of the card could not read thread 2 (`threads get 2`
answered "no thread"). The questions and the decisions are taken from the
text of the card, which summarises each. The split of G3 and G4, and of G9
and G10, is assumed from the order in which the card names them.

## The decisions of the operator (thread 2, posts 302 and 320)

- **C1.** macOS on the apple-m1 machine is a goal.
- **C2.** No file licensed by Apple is in the repo, in a template in the
  registry, in a release or in CI. A hard rule.
- **C3.** The docs name each Apple file that a build or a boot needs, where
  the user gets it, and the path where the user puts it. The paths are
  ignored by git, and a check fails when such a file is tracked (card #1682:
  `hv/apple-assets/`, `just ci::apple-assets`).
- **MD1.** macOS 13.5 on apple-m1, board J274. A later version is a step of
  its own.
- **MD2.** The open XNU source may be read for facts. Nothing of it is
  copied. Traces of the unmodified guest on our model may be used. No
  disassembly of Apple binaries. A stage that is blocked on that goes back to
  the operator.
- **MD3.** RA1: Apple files run unmodified. RA2: vmlab-hv holds and applies
  no patch for an Apple binary. RA3: the model does not run iBoot and enters
  at the kernel, and the vmlab build needs no Apple file.
- **MD4.** A reference M1 Mac mini is wanted. Nothing depends on it until it
  exists.
- **MD5.** The first goal line is MS5, a headless macOS with the vmlab agent.
- **MD6.** The GPU: OpenGL is the first proof, a software Vulkan is the CI
  gate, a host GPU is the manual check, and a machine with this GPU takes no
  snapshot for now (`gs1:GQ1` to `gs1:GQ3`).
- **`asahi:D3` to `asahi:D7`** hold: open drivers may be read for facts, the
  faithful part is the goal, no part is built that no guest exercises.

**What MD2 and MD3 mean for this design, stated once.** The design names no
patch and no way to make the guest skip one of its checks. Where a stage
cannot pass with unmodified Apple files, or where only a disassembly could
answer a question, the design says so, stops, and puts the point in "Where
the design stops" (ST1 to ST6) and in the questions for the operator.

## Summary

- **S1.** The kernel is loaded by a boot stage of our own (L2), the
  extension of `asahi:B2`. The m1n1 hypervisor cannot replace it: its loader
  copies the SEP firmware and the trust cache out of what iBoot left in
  memory, and keeps iBoot's device tree and boot arguments (M8). Size M
  against S, and the S still needs most of the M.
- **S2.** The device tree is the user's own tree file of the J274, read at
  boot from the files of the template, with the properties that iBoot fills
  in filled by our stage (V1 to V5). A tree of our own is not possible:
  Apple's drivers read tables that only Apple's tree has. This needs two
  answers of the operator (MQ2, MQ3).
- **S3.** The published XNU source of 13.5 has no code for SPRR, GXF and
  Apple's pointer authentication control (M5). So the CPU work is led by the
  loud log of the unmodified kernel on our model, read at each stage, and it
  stops at the first register whose value the kernel branches on and no
  public text gives (ST1).
- **S4.** The devices are ordered by the boot, not by a list. The line of
  `asahi:X2` moves: the peer of a coprocessor is now Apple's driver, whose
  conversation no open text holds. The model answers what a public text
  explains and answers the rest with the error of the protocol (KX1). No
  Apple coprocessor firmware runs.
- **S5.** The SEP is where the design stops first with certainty. Its
  firmware is encrypted with a key of the chip (M10), so it cannot run. MS3
  measures what the kernel asks of it and how far a boot goes without it.
  The operator decides at DP2.
- **S6.** The static trust cache is a region that the boot stage fills from
  the user's file (M7). Two things may stop the root: a ticket signed by
  Apple for the identity of one machine (ST3), and a data volume whose keys
  the SEP holds (ST4). The disk has no cheap route (B6).
- **S7.** The display and the GPU are outside the first goal line. The
  desktop of macOS needs the GPU, and Apple's GPU driver sends what
  `gs1:` does not cover. Sized, not carded.
- **S8.** The vmlab side is the size of `asahi:Z15` plus a template that is
  built from the user's file and can never be pushed, and an agent for
  `aarch64-apple-darwin`. Speed is unknown until MS1 counts instructions
  (MU12).
- **S9.** CI proves the loader, the tree fills and every device with made-up
  bytes. A boot of macOS is a manual checklist on helios with the operator's
  file (F5), and never a CI step.
- **S10.** Seven stages (MS1 to MS7), two decision points (DP1 after MS1,
  DP2 after MS3), 24 features (MN1 to MN24), 17 cards (MC1 to MC17). To MS5
  the work is about 50 units (*est.*) if nothing stops it. Three things can
  stop it and no paper can rule them out: ST2, ST3 and ST4.
- **An assumption of the card that is not exact.** S1 compares "m1n1's
  hypervisor as loader" with our own stage as two loaders. They are not two
  of a kind: the first needs the output of iBoot (M8).

## Sources: what a card may read

| Code | Text | Licence | Use |
|---|---|---|---|
| T1 | The Asahi Linux documentation (`asahi:W1`, read at `91f1406b`): "MachO Boot Protocol", "ADT", "Apple Silicon Boot Flow", "m1n1 Hypervisor", "macOS Kernelcache", "SEP", the register pages | documentation | The boot protocol, the stages before the kernel, the supported guest versions of the m1n1 hypervisor, what is known of the SEP. |
| T2 | m1n1 v1.9.9 (`asahi:W2`), with its Python client under `proxyclient/` | MIT | The hypervisor's loader and tracers: what a loader of macOS has to hand over. |
| T3 | The XNU source of macOS 13.5 (`apple-oss-distributions/xnu`, tag `xnu-8796.141.3`) | APSL 2.0 | Facts only, by MD2: the entry state, the boot arguments, the names the kernel reads from the device tree, the trust cache region. Nothing is copied. Its facts go into factory memory, not into git. |
| T4 | `asahi:W4` and `asahi:W5`: the Linux drivers for the same hardware | GPL-2.0, facts by `asahi:D3` | What each device does, as far as an open driver uses it. |
| T5 | `asahi:W7`: OpenBSD's drivers | ISC | A second text for device behaviour. |
| T6 | Apple's published documents: "Apple File System Reference", the "Apple Platform Security" guide (*from memory*, MC10 checks that each is public and what it covers) | documents | The on-disk format of the root, and what Apple says of the boot chain, the SEP and sealed volumes. |
| T7 | The LZFSE reference implementation (`lzfse/lzfse`, BSD-3-Clause, *from memory*) | BSD-3 | The compression of the kernel file. The card that first reads it checks its `LICENSE`. |
| T8 | A trace of the unmodified guest on our model: the loud log, the serial output of the kernel, the messages on a mailbox | not a source text | By MD2. The record stays on helios (F4). |
| T9 | `3d:S1` to `3d:S7` | as 3d | The CPU core. |

Not a source: a disassembly of any Apple binary (MD2). The content of an
Apple file beyond what the questions MQ2 and MQ9 allow. QEMU source under
`target/arm`, `fpu`, `tcg` and `accel/tcg` (`3d:X1` stays). Open emulators of
Apple SoCs that are forks of QEMU: not read until MQ8 is answered.

## 1. What was read

Every row is *measured* in T2 or T3 unless it says otherwise.

- **M1. The entry.** `osfmk/arm64/start.s` (872 lines). `start_first_cpu`
  takes the address of the boot arguments in `x0`, masks the interrupts, and
  reads from the boot arguments the virtual base, the physical base, the
  memory size and the boot flags. It builds its own first page tables. The
  file writes EL1 register names only. It never reads `CurrentEL`, and
  `pexpert/pexpert/arm64/vhe_disable.h` is empty. So the published source
  does not say at which level the kernel of a Mac runs. With E2H set
  (`asahi:E1`) EL1 names at EL2 reach the EL2 registers, so both levels fit
  the text.
- **M2. The boot arguments.** `pexpert/pexpert/arm64/boot.h`: the structure
  of `asahi:V1`, at revision 2 and version 2, with a command line of 608
  bytes. Our boot stage already writes this structure for m1n1.
- **M3. The kernel fixes its own image.** `arm_init` calls
  `arm_slide_rebase_and_sign_image` (`osfmk/arm/arm_init.c`), which slides
  the kernel collection by the virtual base of the boot arguments and signs
  its pointers on the running CPU. T2's loader agrees: it lays the segments
  out and applies no fixup. So a loader copies segments and nothing more.
- **M4. What the kernel is built to expect of the chip.**
  `pexpert/pexpert/arm64/H13.h`, the configuration of the T8103's CPU: the
  configurable read-only region (CTRR), the fast IPI, the cluster topology,
  state retention, Apple's pointer authentication, a "guarded I/O filter",
  16K pages, a non-speculative counter read (`ACNTVCT`), 10 core counters
  and 16 uncore counters per cluster, and a word alignment for the page
  compression instructions. These are compile-time facts of the kernel, so
  it does not ask an ID register for most of them.
- **M5. The published tree has no SPRR, GXF or pointer authentication
  control code.** The directories `osfmk` and `pexpert` name 7 vendor
  encodings by number and about 30 registers by name (the two PMUs, the
  timers, the four keys, `AIDR_EL1`, `ACTLR_EL1`, `ACNTVCT_EL0`). The words
  SPRR and GXF occur as two symbol names (`gxf_enter`,
  `gxf_ppl_entry_handler`). `APCTL`, `APSTS` and the kernel key have no
  occurrence. The code that uses them is in the kernel a Mac runs and not in
  the text anyone may read.
- **M6. What the kernel reads from the device tree.** 57 distinct node and
  property names in `pexpert` and 28 in `osfmk` (129 across `pexpert`,
  `osfmk`, `bsd/kern` and `iokit/Kernel`). Among them: in `/chosen` the
  random seed, the two firmware version strings, `debug-enabled`,
  `dram-base`, `dram-size`, the production status, and the memory map with
  the entries `TrustCache`, `DeviceTree` and `AuxKC`. In `/chosen/iBoot` the
  start times. In `/cpus` per CPU `reg`, `state`, the cluster type and
  numbers, the cache sizes, and five register blocks (`cpu-impl-reg`,
  `acc-impl-reg`, `cpm-impl-reg`, `coresight-reg`, `cpu-uttdbg-reg`). A
  missing mandatory CPU property is a panic. `/arm-io/wdt`. The tables
  `pmap-io-ranges` and `pmap-io-filters`. `/machine-timeouts` with a
  `global-scale`. The serial console by `uart0`, `uart1`,
  `dockchannel-uart` and `boot-console`. Apple's drivers are not in this
  source and read far more.
- **M7. The static trust cache.** `load_static_trust_cache`
  (`bsd/kern/kern_trustcache.c`) takes an address and a length from the
  property `TrustCache` of `/chosen/memory-map`. The region starts with a
  count and a list of offsets. Module 0 is the static trust cache, and the
  code security driver, which is not in the source, loads it. A length of
  zero is a message and not a panic. Later trust caches come with a manifest
  that the same driver verifies.
- **M8. The m1n1 hypervisor as a loader.** `proxyclient/m1n1/hv/__init__.py`
  (2,009 lines) with `src/hv/` (4,589 lines of C and assembly).
  - `load_raw` reads `SEPFW` and `TrustCache` from the memory map of the
    tree that iBoot gave m1n1, and copies both regions into the guest. It
    keeps the size of iBoot's tree and the memory sizes of iBoot's boot
    arguments. It fails when the two entries are absent.
  - The layout it writes: the device tree, the trust cache, the kernel
    image, the boot arguments.
  - `setup_adt` changes iBoot's tree in memory: it points
    `/defaults` `serial-device` at `uart0`, and removes the nodes of the USB
    port that the proxy uses and the CPUs that are not started.
  - Before the entry it sets `SPRR_CONFIG_EL1` and `GXF_CONFIG_EL1` to 1.
  - The guest runs at EL1 under stage 2, with `HCR_EL2.E2H` forced.
  - One option (`-P`) rewrites instructions of the guest's text. MD3 rules
    it out. Without the option the loader changes no byte of the kernel on
    an M1.
- **M9. A property of Apple's tree can say that the loader fills it.**
  T2's reader keeps bit 31 of a property's size apart and names it
  `is_template`. So the tree file itself lists part of what iBoot fills.
- **M10. The Asahi pages.** "m1n1 Hypervisor" names macOS 13.5 as a
  supported guest on the M1 and gives its route: the stock kernel file of an
  installed macOS, unwrapped from its container with an open tool, started
  under m1n1 on a real Mac. "SEP" says that the SEP authenticates its own
  firmware, that the firmware is encrypted with a key apart from the one of
  the main processor, that the kernel starts it with two boot messages, and
  it lists 15 endpoints with a guess of what each is for. The page calls
  itself incomplete.
- **M11. What the model has** (`asahi:` "Cards", the rows marked built): the
  machine with eight vCPUs of two core types at EL2 with VHE, stage 2, the
  364 documented vendor registers, SPRR and GXF, the fast IPI, the core PMU,
  deep WFI, the SError of an unmapped access, pointer authentication with a
  function of ours, the AIC, the power manager as a register file, the
  watchdog, two serial ports, DART, the ASC mailbox and RTKit, SART and the
  ANS2 disk, the SMC and SPMI for the keys Linux uses, I2C and the port
  controllers, the type C PHY as a register file, the DWC3 hosts with USB
  network functions, keyboard and tablet, the boot framebuffer, the PCIe
  host with one network function. The display coprocessor is in work
  (`asahi:Z23` to `asahi:Z30`), the GPU is designed (`gs1:`).

## S1. The kernel entry (G1)

### What the last step of iBoot is

By T1 and M1 to M8: iBoot puts into RAM the kernel collection, the device
tree, the static trust cache and the SEP firmware. It fills the tree (S2),
writes the boot arguments, and enters the kernel at the entry point of the
Mach-O file with the MMU off and the boot arguments in `x0`. RA3 says the
model does this step itself and runs nothing of iBoot.

### L1. The m1n1 hypervisor as loader

The chain: our boot stage as today, m1n1 v1.9.9 at EL2, and T2's
`run_guest.py` on the host, speaking to m1n1's proxy over the serial port of
`asahi:H3`.

- What it gives: a loader for the Mach-O kernel collection, the boot
  arguments, a stage 2 with a tracer for each device node, breakpoints, and
  a debugger stub.
- What it does not give (M8): the device tree, the SEP firmware region and
  the trust cache. It takes all three from iBoot. On our model the boot
  stage would have to make them first, which is S2 and S6 in full.
- What it changes: the guest runs at EL1 under stage 2, and it sees m1n1's
  view of the power manager, the AIC and the serial port. That is not the
  machine of MD1.
- What it costs: Python and a client of m1n1 between the host and the guest,
  which can be a test tool and never a product path. A second translation
  stage on an emulator. And m1n1's hypervisor uses 39 Apple register names
  that the rest of m1n1 does not (`asahi:M2`: 109 against 70), which no
  guest has exercised on our model.
- Size: S for the glue, if every one of the 39 works. The kernel file must
  be unwrapped for it as well.

### L2. A boot stage of our own

The extension of `asahi:B2` to `asahi:B5`. The result stays a value
(ADR-0003): the bytes with their addresses, the entry state, a log.

| Code | Part | Work | Size |
|---|---|---|---|
| L2a | The container reader | The files of the restore image are wrapped in a container of ASN.1 DER: a tag, a type, a description, the payload (*from memory*). A reader for that subset. It verifies no signature: that was iBoot's step, and the model does not run iBoot. | S |
| L2b | The decompressor | The kernel payload is LZFSE (*from memory*, MC2 reads the tag). A decoder of our own, written from T7. | S to M |
| L2c | The kernel collection | The Mach-O loader of `asahi:B4` reads the segments and the thread command. A kernel collection is a Mach-O file set whose outer header names every segment (T2 loads it so). No fixup (M3). | S |
| L2d | The layout | The order of M8: the device tree, the trust cache, the image, the boot arguments, and a region for the SEP firmware. Each is named in the memory map of the tree (V3a). | S |
| L2e | The boot arguments | M2, as today. The command line comes from the lab file. The virtual base carries the slide: a random one from the host, a fixed one under test. | S |
| L2f | The entry state | LE1 to LE5 below. | S |

Sum: M, about 2.5 units.

**Where the unwrapping runs.** In vmlab-hv's firmware crate, at boot. The
files in the template stay as the restore image holds them (RA1), and the
description names their paths, as it names the m1n1 Mach-O today.

**The entry state.**

- **LE1.** The boot CPU of `asahi:B5`, PC at the entry point as a physical
  address, the MMU off, the interrupts masked, `x0` the physical address of
  the boot arguments.
- **LE2.** EL2 with E2H fixed (`asahi:E1`). M1 fits both levels. Which level
  the kernel of 13.5 expects on a J274 is MU1, and MS1 shows it at the first
  exception.
- **LE3.** SPRR and GXF enabled (`SPRR_CONFIG_EL1` and `GXF_CONFIG_EL1` at
  1). M8 shows that the one working loader sets them. That iBoot does so is
  an inference, MU2.
- **LE4.** The reset address of the boot CPU as `asahi:B5`. The lock state
  of the read-only region registers at entry is MU3: the kernel locks them
  itself (`rorgn_lockdown`, M4), and what it expects to find is in no text.
- **LE5.** Every other register at the reset value of the model. A register
  that iBoot leaves in another state, and the kernel reads before it
  writes, shows in the loud log as a read of a never-written row (P2).

### The comparison, and the choice

| | L1 the m1n1 hypervisor | L2 our boot stage |
|---|---|---|
| Loads the kernel collection | yes | L2a to L2c |
| Makes the tree, the trust cache, the SEP region | no, needs them | yes (S2, S6) |
| The level of the guest | EL1 under stage 2 | EL2, the machine of MD1 |
| In a product path | no | yes |
| New, unexercised paths of the model | 39 registers, stage 2 under load | the entry state |
| Tools for a bring-up | tracers, breakpoints | the loud log, the address names of HM2 |
| Size | S, on top of S2 and S6 | M, on top of S2 and S6 |

**The choice is L2.** L1 saves L2c and L2e, about one unit, and costs a
guest that is not the machine and a path that can never ship. L1 stays
named as a tool: if MS1 stalls on a fault that the loud log cannot place,
DP1 may start it for its breakpoints (MQ11).

## S2. The device tree (G1)

- **V1. The base is the user's tree file of the J274.** It is one of the
  files of the restore image (its name there is MU4). The boot stage unwraps
  it (L2a) and reads it with the reader of `adt.rs`. The reason: Apple's
  drivers read from the tree the tables of the power manager, the clocks,
  the I/O ranges of M6 and calibration values. Those exist in Apple's tree
  only, and no trace can tell which of them a driver needs, because the
  kernel copies the whole tree into its registry at start.
- **V2. This does not change `asahi:V3` for Linux.** The tree of the m1n1
  path stays our own, with no value from an Apple tree. On the macOS path
  the user's file is data at run time. No value of it is in git.
- **V3. What the boot stage fills in.** The classes, with the basis of each
  and the source of our value. MC2 turns the classes into the exact list,
  from three places: the properties of the user's tree with the template
  flag (M9), the 85 names of M6, and the 77 names that m1n1 reads from
  iBoot's tree (`asahi:M5`).

  | Code | What iBoot fills | Basis | The source of our value |
  |---|---|---|---|
  | V3a | `/chosen/memory-map`: the regions of the kernel image, the tree, the boot arguments, the trust cache, the SEP firmware | M6, M7, M8 | The layout of L2d. |
  | V3b | `/chosen`: the base and size of RAM, the random seed | M6 | The machine, and the host's random source. |
  | V3c | `/chosen`: the two firmware version strings | M6, `asahi:I1` | `iBoot-8422.141.2`, the string of `asahi:U5`. It names 13.5, the version of MD1. |
  | V3d | `/chosen`: the chip, the board and the unique chip number | `asahi:V4`, T1 | The chip and the board from the tree. The unique number from the machine's identity in the lab (`asahi:V5`). |
  | V3e | `/chosen`: the security state (the production status, the security mode, `debug-enabled`) | M6, T1 | The values of a production machine at full security (*from memory*, MU5). A value is never chosen to turn a check of the guest off (ST5, MQ5). |
  | V3f | `/chosen`: the boot volume, the boot manifest hash, the boot nonce | T1 (*from memory*) | The volume from the disk that the template built (B6). The hash and the nonce are B3 and ST3. |
  | V3g | `/chosen`: the content of the NVRAM | T1 "NVRAM" (*from memory*) | A variable store of the machine, empty at first, kept with the machine's state. |
  | V3h | `/chosen/iBoot`: the start times | M6 | Zero. |
  | V3i | `/cpus`: `state` of each CPU | M6 | `running` for the boot CPU and `waiting` for the others. |
  | V3j | Identity: the serial numbers, the region, the MAC addresses | `asahi:V5`, M9 | Made from the machine's identity in the lab, never Apple's form of a real number. |
  | V3k | Calibration of radios, audio and display | `asahi:V5`, M9 | Left empty. The devices are outside the goal line. |
  | V3l | The display memory and the video record | `asahi:I10`, M2 | The boot stage's carveouts and the framebuffer of `asahi:N23`. |
  | V3m | The memory regions of the coprocessor firmware | T1 (*from memory*) | Reserved and empty. No Apple firmware runs (KX2). |
  | V3n | `/defaults` `serial-device` | M8 | By the transport of the console (H1), MU6. |

- **V4. The tree must agree with the model.** At boot the stage compares
  `reg` and the interrupts of every node whose device the model has with the
  model's map, which comes from `asahi:W4`. A difference refuses the boot
  and names the node. The model's addresses never come from the user's
  file.
- **V5. Nodes of devices the model lacks.** A real tree names a few hundred
  nodes, and the model has the devices of M11. For each other node there are
  three ways: a register file (`asahi:` tier T2), no device (T3: reads 0 and
  logs), or the node removed from the tree in memory. The m1n1 hypervisor
  removes nodes for its own needs (M8). Whether a removal is inside RA2 is
  MQ4. Until the answer the design prefers T2 and T3, and removes nothing.
- **V6. What is written about the tree, and where.** Node and property names
  are an interface (`asahi:V3`) and may stand in code and reports. Counts
  may. A value of the user's tree may not be in git or in a report. A fact
  that a later card needs goes into factory memory.

## S3. The CPU (G2)

- **P1. The start.** The CPU of M11. Linux and m1n1 touch 31 of the 364
  rows (`asahi:U2`). SPRR and GXF are built and only m1n1 has exercised
  them. macOS is the first guest that needs them.
- **P2. The loud log beyond the 364 rows.** The method of `asahi:R1`, made
  stricter for a guest whose source is not open:
  1. A new mode stops the machine at the first access to a vendor encoding
     with no row, and at the first read of a row that nothing has written
     and whose reset value is marked D. The log line has the encoding, the
     PC, the level (with the guarded flag), the direction and the value.
  2. Each such encoding is looked up in this order: T1's register pages, the
     names of M5 in T3, the 198 names that m1n1 defines (`asahi:M2`), the
     Linux and OpenBSD drivers.
  3. With a public meaning it becomes a row with that behaviour and a P2
     test image (`asahi:P2`).
  4. With a name and no rule it becomes a stored row, marked T ("from a
     trace only"), and the boot goes on.
  5. If the boot then stops in a way that depends on the value read, that is
     ST1.
- **P3. What to expect beyond Linux's 31**, from M4 (*est.*, the log
  decides): the read-only region registers, the pointer authentication
  control and status registers and the kernel key (`asahi:A4` stored them
  "never to get behaviour here": macOS changes that), the SPRR and GXF set
  in full, `ACNTVCT_EL0`, the 16 uncore counters, the translation lock, the
  thermal and power estimation registers, and perhaps the page compression
  instructions and AMX (`asahi:A5d` and `asahi:A5f`, where `AIDR_EL1` says
  absent: whether the kernel of 13.5 asks `AIDR_EL1` or assumes them is
  MU7).
- **P4. SPRR and GXF under real kernel use.** By M4 and T1 the kernel keeps
  its page table code behind the guarded level, so each change of a mapping
  is an entry and an exit of GXF with a change of the SPRR permissions.
  What that needs beyond `asahi:Z18`:
  - Exceptions taken while guarded, the abort entry, and the lock bits:
    marked D in `asahi:` because m1n1 never used them.
  - The SPRR register of EL0, which a program writes to flip its JIT pages.
  - Speed. `asahi:` SPRR left open whether the TLBs hold the rights per
    guarded state or flush at each change. With a kernel that changes state
    at every mapping, a flush per change is a cost on every page fault. MC6
    measures the entries per second of a boot and makes the TLB hold both
    states if the count is high (MR5).
  - The guarded I/O filter and the tables `pmap-io-ranges` and
    `pmap-io-filters` (M6): data of the tree that the guarded code reads.
    They need no model, but an address the model lacks and the table names
    is a T3 access under P2.
- **P5. The pointer authentication check (`asahi:X1`).** `asahi:C4` holds:
  the function of the real chip is not documented and is not built, and the
  model uses a function of ours. What macOS adds:
  - The kernel signs its own image at boot on the running CPU (M3), and a
    program's pointers are signed when its pages are loaded (*from memory*).
    No pointer is signed outside our CPU and checked inside it, as far as a
    public text says. So a function of ours is consistent with itself, and
    that is all such a guest can see. MU8 is the case that would break it: a
    signed pointer at rest in a file.
  - Apple's control of the keys (the Apple mode, the kernel key, the
    per-level enables) has no published rule (M5, `asahi:A4`). The model
    stores the bits and treats the keys as the architecture does. If the
    kernel tests a property of that control, for example that a pointer
    signed at EL0 fails at EL1, and the test fails on our model, only a
    disassembly could give the rule. That is ST1.
  - How a failed authentication looks (which bits of the pointer change, or
    a fault at once) must match what the kernel's fault handler decodes.
    The architecture gives the choices, and `v8x:Y13` built one. Which one
    the M1 has is MU9.
  - `3d:X1` stays as it is: no QEMU source of the CPU is read for any of
    this.
- **P6. The rest of the CPU.** The ID registers of `asahi:C2` were set by
  the line that Linux prints. M4 says the kernel knows its chip at compile
  time, so it depends on them less. The deep WFI with state loss
  (`asahi:N28`), the four kinds of the fast IPI and the SError of an
  unmapped access (`asahi:N29`) become marked E: the kernel is built to use
  all three (M4).

## S4. Platform devices and coprocessors (G3, G4)

### The method

- **HM1. The inventory comes from the tree.** MC2 counts the nodes of the
  user's tree by `compatible` and sorts each into: a model exists (M11), a
  register file exists, or nothing. The result is a table of names and
  counts (V6).
- **HM2. The order comes from the boot.** A boot runs until it stops. Three
  traces say why: the kernel's serial output, the loud log, and a new line
  of the log that names the tree node of an address with no device. The
  next device to build is the one the boot stopped at. This is `asahi:D7`
  with a closed guest.
- **HM3. The behaviour comes from an open text for the same hardware.** T4
  and T5 give the registers. Apple's driver uses a device in another order
  and touches registers that no open driver does. Such an access stops the
  boot under the mode of P2, the register gets a row from T1 if there is
  one, and else it is stored and marked T.
- **HM4. Each device model keeps its mark.** E with the guest, D, or T. A
  part marked T is a guess that one trace supports, and it is the first
  place to look when a later stage fails.

### The expected order (*est.*, HM2 decides)

| Code | Part | State (M11) | What macOS adds | Size |
|---|---|---|---|---|
| H1 | The serial console | Built | The kernel's console is `uart0` or the DockChannel port (M6, M8). Which one the tree of the J274 selects, and what `serial=` on the command line needs, is MU6. | S |
| H2 | The AIC and the FIQ sources | Built | Apple's driver in place of Linux's, on the same registers. | S |
| H3 | The power manager | A register file with the CPU start block | Apple's driver works from the tables of the tree: every device, clock and performance state. The register file takes its shape from those tables at boot, under V4. | M |
| H4 | CPU start and idle | The reset address (`asahi:H8`) | The five register blocks of M6 per CPU, the cluster blocks, the frequency states (`asahi:H9`). | M |
| H5 | The watchdog | Built | The kernel arms it and a daemon feeds it. A boot slower than the period is a reset (A8). | S |
| H6 | Pins, clocks, SPMI, the PMIC, the real-time clock | Register files, SPMI built | More cells of the PMIC. | S |
| H7 | The NVRAM store | None | Apple keeps variables in a flash chip behind SPI (*from memory*). A SPI controller and a flash model, or the tree's copy alone (V3g) if the driver accepts that. MU10. | M |
| H8 | DART, all instances | Built | The locked path and the instances of every device above. | S |

### The coprocessors, and the line of `asahi:X2`

`asahi:X2` said that a coprocessor model answers the conversation of the
open driver and nothing else. That line had a readable side: the driver.
With macOS the other side is Apple's driver.

- **KX1. The new line.** A coprocessor model answers:
  1. What an open driver also sends, with the answer from that driver's
     source, as today.
  2. A message that a trace of Apple's driver on our model shows, when T1,
     T4 or T5 gives its meaning.
  3. Any other message with the error answer of the protocol and a log
     line. If the guest then stops, the model does not guess further. That
     is ST2.
- **KX2. No Apple coprocessor firmware runs.** RA1 would allow an unmodified
  firmware file to run. It would need a model of each coprocessor's own
  hardware: its core, and the flash, sensors or display pipe behind it.
  None of that is documented, and only a disassembly of the firmware could
  tell. So this route is not designed (MD2).
- **KX3. A reference machine would move the line** (MD4). The tracers of
  T2 record what a real coprocessor answers to a real macOS. Whether such a
  trace may be used is MQ9, asked now so that the answer is there when the
  machine is.

| Code | Coprocessor | State | What macOS adds | Size |
|---|---|---|---|---|
| K1 | The RTKit conversation | Built for Linux's library | Apple's own client: other orders of the same messages, the log and crash endpoints in use. | S to M |
| K2 | The SMC | The keys Linux uses | Every key Apple's drivers ask for. The log records each key name. A key with a public meaning (T1, T4) gets a value. Any other gets the "no such key" answer. | M |
| K3 | The disk, ANS2 | Built for Linux and U-Boot | Apple's NVMe driver: vendor commands, and the path by which the SEP keys the disk's encryption (B5). | M, without the keys |
| K4 | USB: the PHY and the port controllers | The PHY is a register file with "nothing to do" | Apple's driver brings the PHY up step by step and reads results. | M to L |
| K5 | The always-on processor, the power metrics processor, the audio, video, camera and neural coprocessors | None | Outside the goal line. A mailbox that answers the RTKit start and reports no endpoint, or T3. Whether the boot waits for one of them is MU11. | S each, if that is enough |

## S5. The SEP (G5)

- **E1. What is known** (M10, T1). The SEP is a processor of its own with
  its own system, behind a mailbox like the other coprocessors but not
  RTKit. iBoot puts its firmware into RAM and names the region in the
  memory map (M8). The kernel starts it with two boot messages and then
  talks to services on about a dozen endpoints: a key store, the store of
  the anti-replay state, the boot policy, credentials. The firmware is
  encrypted with a key that only the chip has.
- **E2. What MS3 measures.** Each on our model, with the unmodified kernel
  and tree:
  - **EM1.** Where in the boot the kernel first touches the SEP: before or
    after the root is mounted, by the serial output.
  - **EM2.** The first messages: endpoint, kind and count, set against the
    table of M10.
  - **EM3.** How far the boot goes in three cases: the mailbox present and
    silent, the mailbox answering the two boot messages and the endpoint
    discovery as M10 describes them and offering no service, and, only if
    MQ4 allows a removal, the node absent. For each: the last line of the
    serial output and the stage it reached.
  - **EM4.** Which later step asks which service: the mount of the data
    volume, the login keychain, the boot policy.
- **E3. The options that DP2 chooses from.** None is designed here.
  - **EO1. No SEP service.** The boot goes as far as EM3 shows. If that is
    past the first user process with a data volume that needs no key, MS4
    and MS5 are reachable.
  - **EO2. A SEP model with a secret of its own.** A device model that
    keeps keys under a key of the virtual machine, as `swtpm` keeps the
    state of a TPM. Its services are functions that a model can do
    honestly. Their protocols are the problem: M10 has guesses for 15
    endpoints and a format for none. Without a public text the only sources
    are a trace of a real SEP (MQ9, MD4) or a disassembly (no). Size XL,
    and it may not be possible.
  - **EO3. The real firmware.** Not possible: it is encrypted (E1). Finding
    the key is not something this project does.
  - **EO4. Stop.** The macOS path ends at the stage that EM3 reached.
- **E4. Where this design stops.** At the end of MS3, with the report of
  EM1 to EM4 (ST2 for the SEP). It designs neither EO1 nor EO2 further. It
  names no setting that makes the kernel or a daemon skip a check that the
  SEP would answer (ST5).

## S6. Trust caches (G6) and the disk (G7)

- **B1. The static trust cache.** The restore image has a trust cache file
  for each disk image in it (*from memory*, MU4). iBoot puts the one of the
  root into RAM and names it in the memory map. Our stage does the same:
  it unwraps the file (L2a) and writes the region in the form that M7
  reads, a count, the offsets and the module. The form is in T3 and goes
  into the code as our own writer. Whether the driver that loads module 0
  checks more than its format is MU13.
- **B2. The agent is not in a trust cache and needs none.** A program
  outside the system needs a signature of some kind, and a signature with
  no identity ("ad hoc") is enough for one that asks for no privilege of
  the platform (*from memory*). The Intel agent is signed that way today.
  No check of the guest is passed around.
- **B3. The sealed system volume.** The kernel checks the root volume
  against a hash that the boot chain hands it (T6, *from memory*). With an
  unmodified system image and the matching value of the restore image the
  check holds by itself. Where our stage gets the value is MU14.
- **B4. Signed for one machine: the likely hard stop.** From macOS 13 a part
  of the system that every program needs, the shared library cache, is in a
  separate image that is attached at boot with a manifest. On a real Mac
  that manifest is signed by Apple for the identity of the one machine,
  when macOS is installed (*from memory*: T6, MC10 checks). The model has
  an identity of its own (V3d, V3j), and no manifest for it exists. Whether
  13.5 refuses to attach the image without one, on the path that our stage
  takes, cannot be read anywhere. MS4 measures it. If it refuses, that is
  ST3: the design builds nothing that makes the guest accept it.
- **B5. The keys of the data volume.** On an internal disk the data volume
  is encrypted with keys that the SEP holds, even with no password set
  (T6, *from memory*). So a data volume as Apple's installer makes it needs
  the key store of the SEP (EM4). Whether the kernel mounts a data volume
  that was made without encryption on the internal disk is MU15. If not,
  that is ST4, and it is tied to DP2.
- **B6. The disk has three routes, and none is cheap.**

  | Code | Route | What it needs | Size | Stops at |
  |---|---|---|---|---|
  | B6a | A RAM disk as root | The restore image has a small system for the installer that boots from a RAM disk (*from memory*). The boot stage loads it as one more region (V3a). No disk format, no data volume. | S to M | It is not an installed macOS. It proves B1, B4 and the first user process early. |
  | B6b | Compose the disk on the host | A GPT disk with one APFS container: the system volume as the image holds it, a data volume, the boot volume. vmlab has no APFS code. A writer of our own from T6. The system volume is copied whole and stays sealed. | L to XL | MU15, and what a first boot expects on a data volume that no installer filled. |
  | B6c | Run Apple's installer system on the model | It expects a host on a USB cable that sends the images and asks Apple's server for the signatures of B4 (*from memory*). A USB device mode, the host side of that protocol. | XL | ST3 by construction: it asks Apple to sign for the machine. |

  **The plan:** MS4 runs on B6a. MC10 is a paper spike on B6b, started
  early, because B6b decides whether MS5 is reachable at all. B6c is not
  planned.
- **B7. The disk device under macOS** is K3.

## S7. Display and GPU (G8), beyond `asahi:Z23` to `asahi:Z30` and `gs1:`

Outside the first goal line (MD5). Sized, not carded.

- **Y1. The text of a verbose boot is free.** The kernel draws its console
  into the framebuffer of the video record (M2, M8), which is the frame
  source of `asahi:N23`. A screenshot of MS1 shows the boot text. It is a
  second proof beside the serial port, and it needs no new part.
- **Y2. The display coprocessor under Apple's driver.** `asahi:Z25` to
  `asahi:Z27` build the 13 calls and 5 callbacks that the Linux driver
  uses, in the tags of 13.5. Apple's driver is the other half of the same
  protocol at the same version, which is why MD1 and `asahi:U5` agree on
  13.5. Two things change. Apple's driver makes more calls: the trace gives
  their tags, T4 gives a name for most tags of 13.5 and a meaning for the
  ones Linux uses. And `asahi:I8` turns around: a real firmware asks the
  driver for properties, buffers and mappings, and Apple's driver may wait
  to be asked. A Rust model that "never asks" may leave it waiting. Size L
  to XL (*est.*), under KX1. A paper spike after MS5, as `asahi:Z19` was
  (MC16).
- **Y3. The desktop needs the GPU.** The window system of macOS on this
  chip draws through the GPU and has no software path (*from memory*). So
  "a screen with a desktop" is `gs1:` under Apple's driver, not Y2 alone.
  What Apple's driver adds to `gs1:`: the firmware interface in full
  (`gs1:` GP-a covers what the open driver sends), compute and every
  command stream feature that `gs1:` left for later, and shaders from
  Apple's compiler, for which the oracle of `gs1:GD5` (Mesa's compiler)
  makes no test input. Size: two phases (*est.*). MD6 holds for it when it
  is designed.
- **Y4. Headless.** MS5 has no display coprocessor and no GPU. What the
  window server does without them, and whether the rest of the system
  stays up while it fails, is MU16.
- **Y5. Input** is the USB keyboard and tablet of `asahi:N19` behind K4.

## S8. The vmlab side (G9) and speed (G10)

- **A1. Declare.** A VM or template with `board = "j274"` runs macOS when
  its template holds the macOS boot set (A2) and it names no `m1n1`. Both
  together are an error of validation. The profile is `macos-m1` (A5).
- **A2. The template.** `vmlab template build` reads the restore image at
  the path of `hv/apple-assets/MANIFEST.toml` and writes into the local
  store: the kernel file, the tree file, the trust cache and the SEP
  firmware file as the image holds them, beside the disk, as
  `store::M1N1_FILE` sits beside an Asahi disk today. The disk is the
  product of B6.
- **A3. The template never reaches the registry.** The refusal of #1682
  matches a file by the size and hash of a manifest entry and by an Apple
  container signature. A disk that was composed from Apple's images has
  neither. So the store record of such a template gets a mark,
  `apple-derived`, set by the build and inherited by every clone and
  snapshot, and `template push`, export and the release script refuse by
  the mark. A test proves that the mark cannot be cleared by a rebuild of
  the record.
- **A4. The agent.** The Rust agent for `aarch64-apple-darwin`, built with
  cargo-zigbuild and signed ad hoc, as the Intel one is (B2). Its features
  are those of the Intel macOS agent, less the pasteboard, which needs a
  console user. It is written into the data volume by the template build
  with its launch description and the one-shot first administrator of the
  Intel install script. That needs the writer of B6b. No Apple file is
  changed by it.
- **A5. The transport of the agent.** Three options:
  - **AT1.** The second serial port of `asahi:N27`. It needs a node for
    that port in the user's tree and a terminal device from Apple's driver.
    MU6.
  - **AT2.** The console port, shared: the kernel's console off, the agent
    on the terminal device of `uart0`.
  - **AT3.** A USB serial function on the model's xHCI. macOS has a class
    driver for it. No change of the tree, and it needs K4.

  Recommended: AT1 if the node exists, else AT2 for MS5 and AT3 after K4. A
  node of our own added to the user's tree is not planned (MQ10).
- **A6. The profile `macos-m1`:** eight vCPUs, the memory of a real J274,
  one disk on `apple_nvme`, no display, the transport of A5, and the boot
  budget of A8.
- **A7. Refusals:** `m1n1` with a macOS template, a `gpu {}`, a registry
  source, a push (A3), an online snapshot until the state of every
  coprocessor model is in the snapshot.
- **A8. Speed.** Three facts and one unknown.
  - The emulator ran a Debian boot at 279 million instructions per second
    (`3e:` J9), and Linux on this machine reached its shell after 12.6
    billion instructions at eight vCPUs (`asahi:U8`).
  - The guest's clock is the machine's clock, not the host's
    (`asahi:Z16` reports machine seconds apart from host seconds). So a
    time limit inside the guest, the watchdog of H5 among them, does not
    fire because the host is slow.
  - The kernel has its own scale for its time limits, a property of the
    tree (M6, `global-scale`). It stays absent. It is used only if a limit
    fires for speed alone, and the card that sets it says why.
  - How many instructions a boot of macOS takes is MU12. A real J274 boots
    in tens of seconds on eight cores, so the order is 10^11 to 10^12
    instructions (*est.*, a guess with a wide error), which is minutes to
    an hour of one host thread at the measured speed. MS1 counts the first
    part, and each stage reports its count.
  - **Time limits.** No test has a wall-clock limit. A stage's limit is an
    instruction budget, set to twice the first measured count
    (`raspi:RU3`).

## S9. Proof under C2

- **F1. In `just ci::check`, with made-up bytes only.** No test reads an
  Apple file, and no test file has an Apple container signature at rest:
  a test builds its container in memory.
  - The container reader and the decompressor: containers and streams that
    the test builds from made-up payloads, and fuzz targets for both
    readers, since they parse a file from outside.
  - The loader and the entry: a small kernel of our own, a flat image as
    the lockstep images are, packed by the test into a Mach-O file set. It
    prints on the serial port the fields of the boot arguments, the level,
    the state of LE3 and the memory map it found.
  - The tree: a made-up tree from `adt.rs` with template properties, a
    made-up trust cache and a made-up SEP region. The test compares the
    filled tree with the table of V3 and proves the refusal of V4.
  - The CPU: a test image for each register behaviour that P2 adds.
  - Each device: `asahi:P3`, the conversation as a script that the card
    writes from the meaning of the messages.
- **F2. In `just ci::hv-gate`.** The boots of `asahi:` stay, unchanged, as
  the proof that the macOS work breaks no open guest. No macOS boot is in
  the gate.
- **F3. A test that needs an asset skips.** It says the path of the
  manifest entry, by `apple_assets.require` of #1682. No asset is in a CI
  cache.
- **F4. Traces stay on helios.** The loud log, the serial output and the
  mailbox messages of a macOS boot are written under the work folder of
  the card (`b<card number>`), and are not copied out. A report holds
  counts, register and node names, and single lines of the kernel's output
  as evidence. It holds no dump.
- **F5. The manual boot checklist.** By hand, on helios, as the account
  vmlab, by MQ1. Each stage's report (`MSn-REPORT.md` beside this
  document) follows it:
  1. The operator's file is at the manifest path
     `hv/apple-assets/macos/13.5/restore.ipsw` of the checkout of the run.
     Its size and SHA-256 are recorded (facts, AM4).
  2. `git status --porcelain` is empty and `just ci::apple-assets` passes,
     before and after.
  3. The template is built into the lab's `.vmlab` cache under the work
     folder. Nothing is written into the checkout.
  4. The boot runs with the stop mode of P2 and the node names of HM2, to
     the pass line of the stage.
  5. The report gives: the commit, the command, the pass line as seen, the
     instruction count, the count of new rows with their marks, and each
     stop with its cause.
  6. Every VM and daemon of the run is stopped. The cache stays under the
     ignored work folder or is removed. The file is never copied off
     helios.
- **F6. What these proofs cannot show.** There is no reference machine
  (MD4), so "the unmodified guest runs" is the only oracle, and a part
  marked T rests on one trace. It is still the strictest guest the model
  has had: it uses what Linux never touched.

## S10. Stages, features, stops, risks, unknowns and cards

### Stages

Each ends in a guest that boots further (`asahi:D7`). The pass line is what
the manual checklist looks for.

- **MS1. The kernel runs.** The unmodified kernel of 13.5 is entered by L2,
  survives its own start (M1, M3), and prints its version line on the
  serial port. The boot text is on the screenshot (Y1).
- **DP1.** The operator reads `MS1-REPORT.md`: the count of unknown
  registers and how many got a public meaning, the instruction count, MU1
  to MU3. The choices: go on, start L1 as a tool (MQ11), or stop.
- **MS2. The kernel has its machine.** Eight CPUs are started, the
  interrupts, the timers and the power manager work under Apple's drivers,
  and the kernel waits for its root device.
- **MS3. The coprocessors, and the SEP measured.** The SMC answers, the
  disk is seen by Apple's driver, and EM1 to EM4 are recorded.
- **DP2.** The operator reads `MS3-REPORT.md` and chooses from EO1, EO2 and
  EO4, and answers MQ6, MQ7 and MQ9 with what was measured.
- **MS4. The first user process.** The root is mounted from the RAM disk
  of B6a under the static trust cache, and the first process starts.
- **MS5. Headless macOS with the agent.** The root is the disk of B6b.
  `vmlab exec` runs a command in the guest. The first goal line (MD5).
- **MS6. The display.** Y2: a picture from Apple's display driver.
- **MS7. The desktop.** Y3: the window system on the GPU model.

### The feature list

"Mark" is E for a part that macOS exercises, D for a part from
documentation only, T for a part that rests on a trace, and "?" where the
stage decides.

| Code | Feature | Stage | Size | Mark | Depends on |
|---|---|---|---|---|---|
| MN1 | The container reader and the decompressor (L2a, L2b) | MS1 | M | E | |
| MN2 | The kernel collection loader, the layout, the entry state (L2c to L2f) | MS1 | S | E | MN1 |
| MN3 | The tree: read the user's file, fill by V3, check by V4 | MS1 | M | E | |
| MN4 | The stop mode of the loud log and the node names (P2, HM2) | MS1 | S | E | |
| MN5 | The rows that the kernel's start touches (P3) | MS1 | M | E, T | MN4 |
| MN6 | Pointer authentication under Apple's control registers (P5) | MS2 | M | T | MN5 |
| MN7 | SPRR and GXF under the kernel: guarded exceptions, locks, the EL0 register, the TLB (P4) | MS2 | L | E, T | MN5 |
| MN8 | The read-only region, the translation lock, the counters (P3) | MS2 | M | T | MN5 |
| MN9 | The console and the AIC under Apple's drivers (H1, H2) | MS2 | S | E | |
| MN10 | The power manager from the tree's tables (H3) | MS2 | M | E, T | MN3 |
| MN11 | CPU start and idle with the five blocks (H4) | MS2 | M | E, T | MN10 |
| MN12 | Watchdog, pins, clocks, SPMI, the clock chip (H5, H6) | MS2 | S | E | |
| MN13 | The NVRAM store (H7) | MS3 | M | ? | |
| MN14 | RTKit under Apple's client (K1) | MS3 | S to M | E, T | |
| MN15 | The SMC's keys (K2) | MS3 | M | E, T | MN14 |
| MN16 | The disk under Apple's driver (K3) | MS3 | M | E, T | MN14 |
| MN17 | The quiet coprocessors (K5) | MS3 | S to M | T | MN14 |
| MN18 | The SEP mailbox for EM1 to EM4 (E2) | MS3 | S | T | |
| MN19 | The trust cache region and the RAM disk root (B1, B6a) | MS4 | M | E | MN2 |
| MN20 | The disk composer (B6b) | MS5 | L to XL | E | MC10 |
| MN21 | The agent for `aarch64-apple-darwin` and its transport (A4, A5) | MS5 | M | E | |
| MN22 | The vmlab side: declare, the template with its mark, the profile, the refusals, the manual and the PRD (A1 to A7) | MS5 | M | E | MN20 |
| MN23 | USB under Apple's driver (K4) | after MS5 | M to L | E, T | |
| MN24 | The display and the GPU (Y2, Y3) | MS6, MS7 | XL and two phases | E, T | `asahi:Z30`, `gs1:GZ11` |

In sum (*est.*), to MS5 and without MN23 and MN24: about 50 units, a little
more than `asahi:` to the end of its G2 (45). MN20 is the widest estimate
in it. The sum holds only if none of ST1 to ST4 stops the path.

### Where the design stops

- **ST1. A register value that only Apple's code explains.** The kernel
  branches on a read, or tests a property of pointer authentication, and
  no public text gives the answer (P2 step 5, P5). The stage reports the
  encoding and the PC and goes back to the operator. A reference machine
  can answer a value (MD4). Only a disassembly can answer a rule.
- **ST2. A message that only Apple's firmware explains.** A coprocessor or
  the SEP is asked something that KX1 cannot answer, and the guest does
  not go on with the error answer. For the SEP this is expected at MS3.
- **ST3. A signature for one machine.** The guest demands a manifest that
  Apple signs for the identity of a machine (B4). The design builds no
  answer. The options are for the operator (MQ7).
- **ST4. A key that the SEP holds.** The data volume cannot be mounted
  without the SEP's key store (B5). Tied to DP2.
- **ST5. A setting that turns a check off.** A value of the tree, a word of
  the command line or an NVRAM variable whose purpose is to disable a check
  of the guest is not used, and not proposed, without the operator (MQ5).
  Settings that only say what the machine is, or choose the console, are
  configuration and are used.
- **ST6. The coprocessor firmware.** Not run (KX2).

### Risks

- **MR1.** The path stops at ST2, ST3 or ST4 after the work of MS1 to MS3
  is spent. That work is about 30 units (*est.*). The mitigation is the
  order: MC9 and MC10 answer the three as early as a boot or a document
  can, and DP2 is before MN20.
- **MR2.** A part marked T is wrong in a way that shows much later, as a
  hang with no message. HM4 keeps the list of T parts, and each report
  carries it.
- **MR3.** The user's tree does not agree with the model's map (V4) at an
  address that `asahi:` took from Linux's tree. Then the model is wrong for
  Linux too, and the fix is a finding against `asahi:`.
- **MR4.** Speed (A8). A boot of an hour makes each try of HM2 slow, and
  the method is tries. Snapshots of the machine at the last good point cut
  the cost: MC5 proves that a snapshot of a running kernel of macOS
  restores.
- **MR5.** The guarded level changes at every mapping (P4), and the cost on
  the emulator is unknown until MC6 measures it.
- **MR6.** Apple's file is a moving thing only in name: 13.5 is fixed
  (MD1), but the restore image holds more than one build of some files.
  MC2 records which files the J274 identity selects, by name and hash.
- **MR7.** A worker handles the operator's file wrongly. F5 step 2 and the
  check of #1682 are the guard, and no card but the ones marked "manual"
  touches the file.

### Unknowns, and the card that settles each

- **MU1.** The level the kernel of 13.5 expects at entry. MC5.
- **MU2.** Whether iBoot enables SPRR and GXF before the entry. MC5.
- **MU3.** The lock state the kernel expects of the read-only region
  registers. MC5.
- **MU4.** The names of the files of the J274 in the restore image, their
  containers and compression, and the size and hash of the image. MC2.
- **MU5.** The values of the security state of a production machine. MC2
  reads the template properties, MC5 the kernel's reaction.
- **MU6.** Which serial ports the user's tree names, which one is the
  console, and what terminal devices Apple's driver makes. MC2, MC5.
- **MU7.** Whether the kernel uses the page compression instructions and
  AMX without asking `AIDR_EL1`. MC6.
- **MU8.** Whether any file holds a signed pointer at rest. MC6, by a boot:
  it would fail its check.
- **MU9.** How a failed authentication looks on the M1. MC6.
- **MU10.** Whether Apple's NVRAM driver works from the tree's copy alone.
  MC8.
- **MU11.** Whether the boot waits for a coprocessor outside the goal line.
  MC8.
- **MU12.** The instruction count of a boot, by stage. MC5 and every stage
  after it.
- **MU13.** What the code security driver checks of the static trust
  cache. MC11.
- **MU14.** Where the hash of the sealed volume comes from, and how the
  boot stage hands it over. MC10 on paper, MC11 by a boot.
- **MU15.** Whether macOS mounts a data volume on the internal disk that
  has no encryption. MC10 on paper, MC12 by a boot.
- **MU16.** What a headless system does without the window server. MC15.
- **MU17.** Whether 13.5 attaches the shared library image without a
  manifest for the machine (B4). MC10 on paper, MC11 by a boot.

### Cards

Every card ends with `just ci::check` at exit 0, lists the sources that it
read (T1 to T9), keeps C2, MD2, MD3 and `3d:X1`, and gives each part it
builds its mark. A card marked "manual" runs the checklist F5 with the
operator's file and writes the stage's report. "Seam" is a test at the
control socket of `vmlab-hv`. "With" names the cards that can run at the
same time.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| MC1 | macos-m1: the amendments | AM1 to AM6: the two decisions of `asahi:`, its source list, the manifest entry at 13.5, the README, the manual and PRD §22.9. | `just ci::apple-assets` passes with the path `macos/13.5/restore.ipsw` named in the manual and the PRD. | S | none | MC3, MC4, MC10, MC13 |
| MC2 | macos-m1: the inventory of the user's files (manual) | MU4 to MU6, HM1: the files that the J274 identity selects, their containers, the size and hash of the image into the manifest, the node counts of the tree by `compatible`, the template properties by name. No feature code. | `MC2-REPORT.md` with names and counts and no value (V6). | S | MQ1, MQ2 | MC3, MC4 |
| MC3 | macos-m1: the boot stage for a kernel collection | MN1, MN2: L2a to L2f, the description's paths for the boot set, the test kernel of F1. | F1 for the readers, with fuzz targets. Seam: the test kernel prints the boot arguments, the level and the memory map. The boots of `asahi:` G1 pass unchanged. | M | none | MC1, MC2, MC4 |
| MC4 | macos-m1: the user's tree, filled and checked | MN3, MN4: the reader for a foreign tree, the fills of V3 as a table, the refusal of V4, the stop mode of P2, the node names of HM2. | F1 for the tree. Seam: the test kernel of MC3 reads the filled properties, and a tree that disagrees with the map is refused by name. | M | none | MC1 to MC3 |
| MC5 | macos-m1 MS1: the kernel runs (manual) | MN5. The first boots of the unmodified kernel. Rows by P2. MU1 to MU3, MU12. A snapshot of the running kernel (MR4). | The pass line of MS1 and the screenshot of Y1. `MS1-REPORT.md` with the data of DP1. A P2 image for each new behaviour. | M | MC2, MC3, MC4 | MC10, MC13 |
| | **DP1** | | | | | |
| MC6 | macos-m1: the CPU under the kernel (manual) | MN6 to MN8. MU7 to MU9. The entries of GXF per second of a boot, and the TLB by that number (MR5). | P2 images. The boot goes past the kernel's memory setup with the stop mode on. The rows of the bench do not move for the open guests. | L | MC5 | MC7 |
| MC7 | macos-m1 MS2: the machine under Apple's drivers (manual) | MN9 to MN12. | `asahi:P3` tests for the power manager from made-up tables. The pass line of MS2: eight CPUs, and the kernel waits for its root. `MS2-REPORT.md`. | L | MC5 | MC6 |
| MC8 | macos-m1: the coprocessors under Apple's drivers (manual) | MN13 to MN17. MU10, MU11. KX1 for each message. | `asahi:P3` scripts. The serial output shows the SMC and the disk attached. The list of T parts. | L | MC7 | MC9 |
| MC9 | macos-m1 MS3: the SEP measured (manual) | MN18. EM1 to EM4. No SEP model beyond the mailbox. | `MS3-REPORT.md` with the four measurements and the data of DP2. | S to M | MC7 | MC8 |
| | **DP2** | | | | | |
| MC10 | macos-m1: the disk and the signatures, a paper spike | B3 to B6 from T6 and other public texts: MU14, MU15, MU17 as far as paper goes, the size of the APFS writer of B6b by its parts. No feature code and no Apple file. The result is an addition to this document. | The addition, with its sources. | S | none | any |
| MC11 | macos-m1 MS4: the first user process (manual) | MN19. MU13, MU14, MU17 by a boot. | F1 for the region writer. The pass line of MS4, or the stop with its cause (ST3). `MS4-REPORT.md`. | M | MC8, DP2 | MC12, MC13 |
| MC12 | macos-m1: the disk composer | MN20, by the addition of MC10. MU15. | Tests of the writer against a reader written apart, on made-up volumes. Manual: the kernel mounts the composed root. | L to XL, split by MC10 | MC10, DP2 | MC11, MC13 |
| MC13 | The agent for `aarch64-apple-darwin` | The build target with its signature in `build-agent.sh`, the bundle, the macOS policy for the new architecture. | The cross-build in `ci::check`. The policy tests of `darwin.rs`. | S | none | any |
| MC14 | vmlab: declare, build and refuse a macOS M1 machine | MN22, and the transport of MN21. The mark of A3. | Unit tests of validation, of the mark and of each refusal with made-up files. A test that skips by F3. | M | MC12 | MC13 |
| MC15 | macos-m1 MS5: acceptance (manual) | What the boots still miss. MU16. The instruction budgets of A8. | The checklist F5 to `vmlab exec`. `MS5-REPORT.md`. | M | MC11 to MC14 | MC16 |
| MC16 | macos-m1: the display under Apple's driver, a paper spike | Y2, from the trace of MS5 and T4. Sizes MS6 in cards. | The addition to this document. | S | MC15, `asahi:Z26` | MC17 |
| MC17 | macos-m1: the GPU under Apple's driver, a paper spike | Y3, against `gs1:`. Sizes MS7. | The addition to this document. | S | MC15, `gs1:GZ11` | MC16 |

MC1, MC3, MC4, MC10 and MC13 need no Apple file and no answer, and can
start today. MC2 waits for MQ1 and MQ2. Nothing here waits for
`asahi:Z23` (card #1691), which runs beside this card: it gives the 13.5
string that V3c uses.

The lead files the cards. This document creates none.

## S11. Questions for the operator

Each has a recommendation. The design follows the recommendation until the
operator answers, except where the question itself gates a card.

- **MQ1. Who runs a boot with the operator's file on helios?** Recommended:
  a card worker, by hand, by the checklist F5, outside CI, as the account
  vmlab under the work folder of the card. The file is never copied off
  helios. The option: the operator runs each manual step and hands the
  traces to the worker, which is slower by one round per boot.
- **MQ2. May agents read the user's device tree file on helios for facts?**
  The facts: node and property names, counts, `reg` and interrupt numbers
  for the check of V4, and which properties have the template flag. Not
  recorded anywhere: identity and calibration values. Recommended: yes.
  Without it V3 cannot be made exact and HM1 has no input.
- **MQ3. The tree that the kernel gets: the user's file with our fills
  (V1)?** The option is a tree of our own, as `asahi:V3` has for Linux. It
  is not possible in practice (V1). Recommended: the user's file.
- **MQ4. May the boot stage remove from the tree in memory a node whose
  device the model lacks?** The file on disk is not changed. RA2 speaks of
  patches for a binary, and the tree is data that iBoot itself rewrites.
  Still it is a change of what an Apple file says. Recommended: yes, for
  devices outside the goal line only, each named in a table in the code and
  in the boot log. Until the answer nothing is removed (V5).
- **MQ5. The rule of ST5.** The tree states the security of a production
  machine, and no value, command line word or variable is used to turn a
  check off. Recommended: confirm. One case to decide now: a command line
  that only makes the boot verbose and selects the serial console.
  Recommended: allowed, as configuration.
- **MQ6. Is a SEP model with a secret of its own (EO2) acceptable in
  principle?** It is a device model with an identity of its own, as
  `swtpm` is. It is also the part of the machine that the guest trusts to
  check things. Recommended: acceptable in principle, decided for real at
  DP2 with the measurement.
- **MQ7. If the guest demands a signature for one machine (ST3)?** Nothing
  is built for it. The options then: stop at the stage reached, or the
  operator supplies the identity and the signed files of a Mac the operator
  owns (MD4) as more entries of the manifest. Recommended: decide when MS4
  has measured it.
- **MQ8. May cards read open emulators of Apple SoCs that are forks of
  QEMU, for device facts?** They are GPL, which the device rule of
  `hv/AGENTS.md` allows to read and not to copy. Their facts come from
  their authors' reverse engineering, which MD2 does not speak of.
  Recommended: no, until the operator answers. The design does not depend
  on them.
- **MQ9. When the reference Mac exists (MD4): may traces of macOS on the
  real machine, taken with the tracers of T2, be used?** MD2 names traces
  on our model. A trace of the real machine shows what a real coprocessor
  and the real SEP answer, which is the one source that could move ST1 and
  ST2 without a disassembly. Recommended: yes, under the rule of F4.
- **MQ10. The agent's transport (A5).** Recommended: AT1 if the user's tree
  has the node, else AT2, and no node of our own in the user's tree.
- **MQ11. The m1n1 hypervisor as a tool (L1)?** Recommended: not built
  unless DP1 finds a fault that the loud log cannot place.
- **MQ12. Apple's own virtual Mac as another route.** T3 has a platform
  header for it (`VMAPPLE.h`, *measured*), and its kernel is built for a
  small set of virtual devices (*from memory*). It is another machine than
  MD1 names, with another kernel file and none of the model of `asahi:`.
  Recommended: stay with MD1. It is named because it is the route that
  remains if DP2 ends in EO4.

## S12. The amendments

Text for card MC1. This card changes no file but this one.

- **AM1. `asahi:D1`** gains: "For the macOS path of
  `../phase-macos-m1/DESIGN.md` (C1, MD3) Apple files of the user take part
  in the boot, at run time, from the paths of `hv/apple-assets/`. None is
  in the repo or in CI (C2). The path of m1n1 and Linux stays as this row
  says."
- **AM2. `asahi:D2`** gains: "Replaced by C1 (thread 2, post 302):
  `../phase-macos-m1/DESIGN.md` designs a macOS boot path. `X3` and `X6`
  hold for the path of m1n1 and Linux."
- **AM3. `asahi:` "Not a source"** gains: "For phase macos-m1 the XNU source
  may be read for facts (MD2), and the user's device tree is data at run
  time (its V1). `V3` holds for the tree that this design builds."
- **AM4. `hv/apple-assets/MANIFEST.toml`:** `version = "13.5"` in the entry
  `restore-image`, so that its path is `macos/13.5/restore.ipsw`. `size`
  and `sha256` are filled by MC2 from the operator's file. The paragraph of
  the README about QM1 becomes: "The version is 13.5 (MD1). A later version
  is a new entry." The manual and PRD §22.9 name the path with 13.5, which
  the check of #1682 then demands.
- **AM5. PRD §22.9** gains, after the sentence on the Apple files: "macOS
  13.5 on this machine is a goal (phase macos-m1) and is not built. A
  template made from a user's Apple file is local: it carries the mark
  `apple-derived`, and `template push` refuses it."
- **AM6. `hv/AGENTS.md`, "Sources and licence"** gains one sentence: "For
  phase macos-m1 the sources and the rules for Apple files are in
  `hv/docs/plans/phase-macos-m1/DESIGN.md`: no disassembly of an Apple
  binary, no patch for one, no Apple file in the repo or in CI."

## How to read again

```sh
# Each into an empty directory. Nothing of them is committed.
git clone --depth 1 --branch v1.9.9 https://github.com/AsahiLinux/m1n1.git m1n1
git clone --filter=blob:none --sparse --depth 1 --branch xnu-8796.141.3 \
  https://github.com/apple-oss-distributions/xnu.git xnu
git -C xnu sparse-checkout set pexpert osfmk/arm64 osfmk/arm osfmk/kern \
  bsd/kern iokit/Kernel
git clone --depth 1 https://github.com/AsahiLinux/docs.git docs   # 91f1406b

# M1, M3: the entry and the fixups
wc -l xnu/osfmk/arm64/start.s
grep -c CurrentEL xnu/osfmk/arm64/start.s
grep -n arm_slide_rebase_and_sign_image xnu/osfmk/arm/arm_init.c
# M2, M4
grep -n 'kBootArgs\|BOOT_LINE_LENGTH' xnu/pexpert/pexpert/arm64/boot.h
grep -n '#define' xnu/pexpert/pexpert/arm64/H13.h
# M5
grep -rhoE 'S3_[0-9]_[cC]1[15]_[cC][0-9]+_[0-9]' xnu/osfmk xnu/pexpert | tr C c | sort -u
grep -rhoiE '\b(gxf|sprr|genter|gexit)[a-z_0-9]*' xnu/osfmk xnu/pexpert xnu/bsd/kern | sort | uniq -c
grep -rc 'APCTL\|APSTS\|KERNKey' xnu/osfmk xnu/pexpert | grep -v ':0' | wc -l
# M6
for d in pexpert osfmk; do
  grep -rhoE 'SecureDT[A-Za-z]+\([^;]*"[^"]+"' xnu/$d | grep -oE '"[^"]+"' | sort -u | wc -l
done
# M7
grep -n 'TrustCache\|memory-map' xnu/bsd/kern/kern_trustcache.c
# M8, M9
wc -l m1n1/proxyclient/m1n1/hv/__init__.py; cat m1n1/src/hv/*.c m1n1/src/hv/*.S | wc -l
grep -n 'SEPFW\|TrustCache\|serial_device\|GXF_CONFIG\|SPRR_CONFIG' m1n1/proxyclient/m1n1/hv/__init__.py
grep -n HCR_E2H m1n1/src/hv/hv.c
grep -n is_template m1n1/proxyclient/m1n1/adt.py
# M10
grep -n 'macOS 13.5' docs/docs/sw/m1n1-hypervisor.md
grep -n 'encrypted\|Boot25' docs/docs/hw/soc/sep.md
```
