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
`Y`, `A`, `F`, `MS`, `DP`, `ST`, `MN`, `MR`, `MU`, `MC`, `MQ`, `AM`,
`TD`, `BD`, `AW`, `BR` of the addition of MC10, `YD`, `YA`, `YC`, `YU`,
`YR` of the addition of MC16, and `YT`, `YH`, `YA`, `YS`, `YC`, `YR`,
`YU`, `YP`, `YL`, `YQ` of the addition of MC17, and `TB`, `TS`, `TU`,
`TF` of the addition of card #3171) are stable. `YA`, `YC`,
`YU` and `YR` are used by both MC16 and MC17 with two meanings: each is
local to its section, and outside the two sections it is written with
the section's name. `S1` to `S12` are the questions of the card, and
each has a section.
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
  copied. Traces of the unmodified guest on our model may be used.
  A stage that is blocked goes back to the operator.
  **The operator's decisions of 2026-12-19 on the questions YQ1 and YQ2 of
  the section "MC17"** (recorded by card #2802, which needs neither):
  - **YQ1.** A card may read the decoded instructions of shaders that
    Apple's compiler made from Apple's shader source, only to find a fault
    of our translator. Nothing of it goes into
    any commit, into a log that leaves helios, or into a report beyond names
    and counts.
  - **YQ2.** The output of Apple's compiler for our own shaders may be read
    as text on helios. It is never committed.
- **MD3.** RA1: Apple files run unmodified. RA2: vmlab-hv holds and applies
  no patch for an Apple binary. RA3: the model does not run iBoot and enters
  at the kernel, and the vmlab build needs no Apple file.
- **MD4.** A reference M1 Mac mini is wanted. Nothing depends on it until it
  exists.
- **MD5.** The first goal line is MS5, a headless macOS with the vmlab agent.
  **The operator's answer of 2026-12-18, Q29 = O2** (the question of the
  overseer, mail 1894, not the Q29 of `MC6-REPORT.md` "MC6u"): the goal is
  the login window. The stages go in this order: MS4 (the first user process
  from the RAM disk), MS5 (headless with the vmlab agent on the disk of
  B6b), MS6 (the display coprocessor under Apple's driver, Y2), then MS7
  (the GPU phases, Y3) until the window server draws the login window. MS5
  stays a stage on the way and is no longer where the work ends. Work that
  does not depend on where the boot stops runs in parallel: the paper spikes
  MC16 (done, the section "MC16" below) and MC17, and the cards of MS6 that
  the section marks as free of the boot (YC1 to YC4).
- **MD6.** The GPU: OpenGL is the first proof, a software Vulkan is the CI
  gate, a host GPU is the manual check, and a machine with this GPU takes no
  snapshot for now (`gs1:GQ1` to `gs1:GQ3`).
- **`asahi:D3` to `asahi:D7`** hold: open drivers may be read for facts, the
  faithful part is the goal, no part is built that no guest exercises.

**What MD2 and MD3 mean for this design, stated once.** The design names no
patch and no way to make the guest skip one of its checks. Where a stage
cannot pass with unmodified Apple files, the design says so, stops, and
puts the point in "Where the design stops" (ST1 to ST6) and in the
questions for the operator.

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
  the SEP holds (ST4). The disk has no cheap route (B6). MC10 read the
  public texts for all three: the results are BD1 to BD9, and the writer
  of B6b is about 22 units (AW1 to AW12).
- **S7.** The display and the GPU are outside the first goal line. The
  desktop of macOS needs the GPU, and Apple's GPU driver sends what
  `gs1:` does not cover. Sized, not carded. Since the operator's answer
  Q29 = O2 both are inside the goal (MD5), and MC16 sizes the display in
  cards (YC1 to YC9, about 20 units) and MC17 the GPU (its own YC1 to
  YC11, about 27 units).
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
| T6 | Apple's published documents: "Apple File System Reference" (2020-06-22), the "Apple Platform Security" guide (August 2026, and its edition of May 2022). Both are public, *measured* by MC10 (TD1 to TD4) | documents | The on-disk format of the root, and what Apple says of the boot chain, the SEP and sealed volumes. What each covers and leaves out is in TD1 to TD4. |
| T7 | The LZFSE reference implementation (`lzfse/lzfse`, BSD-3-Clause, *from memory*) | BSD-3 | The compression of the kernel file. The card that first reads it checks its `LICENSE`. |
| T8 | A trace of the unmodified guest on our model: the loud log, the serial output of the kernel, the messages on a mailbox | not a source text | By MD2. The record stays on helios (F4). |
| T9 | `3d:S1` to `3d:S7` | as 3d | The CPU core. |

Not a source: the content of an Apple file beyond what the questions
MQ2 and MQ9 allow. QEMU source under
`target/arm`, `fpu`, `tcg` and `accel/tcg` (`3d:X1` stays). Open emulators of
Apple SoCs that are forks of QEMU: not read until MQ8 is answered.

## 1. What was read

M1 to M7 are conclusions from T3. By the rule of the card the facts under
them (file and symbol names, structure layouts, property names, counts) are
not in git: they are in factory memory, entries 641 and 644 (`memory search
macos-m1`). M8 to M11 are *measured* in T2 and T1, or read in the repo.

- **M1. The entry.** The published kernel start takes the address of the
  boot arguments in `x0` with the MMU off, as T1 says, and builds its own
  first page tables. It does not say at which exception level the kernel of
  a Mac runs: with E2H set (`asahi:E1`) its text fits EL1 and EL2 alike.
- **M2. The boot arguments** are the structure of `asahi:V1`, which our
  boot stage already writes for m1n1.
- **M3. The kernel fixes its own image.** It slides itself and signs its
  own pointers on the running CPU. T2's loader agrees: it lays the segments
  out and applies no fixup. So a loader copies segments and nothing more.
- **M4. The kernel knows its chip at compile time.** The published
  configuration of the T8103's CPU names the Apple features that the kernel
  is built to use. So it does not ask an ID register for most of them, and
  several parts that `asahi:` marks D become exercised (P3, P6).
- **M5. The published tree has no SPRR, GXF or pointer authentication
  control code.** The code that uses those registers is in the kernel a Mac
  runs and not in the text anyone may read. So the loud log leads (S3).
- **M6. The kernel reads the device tree by name**, and the published part
  of it alone reads several dozen names: values that the loader fills in,
  per-CPU properties whose absence stops the boot, tables of I/O ranges,
  and the choice of the serial console. Apple's drivers are not in this
  source and read far more. The names are the input of V3.
- **M7. The static trust cache** is a region of RAM that the loader names
  in the memory map of the tree. The published code that reads it shows its
  outer form and shows no signature check of its own. The driver that loads
  it is not published (MU13).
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
  itself (M4), and what it expects to find is in no text.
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
  the I/O ranges (M6) and calibration values. Those exist in Apple's tree
  only, and no trace can tell which of them a driver needs, because the
  kernel copies the whole tree into its registry at start.
- **V2. This does not change `asahi:V3` for Linux.** The tree of the m1n1
  path stays our own, with no value from an Apple tree. On the macOS path
  the user's file is data at run time. No value of it is in git.
- **V3. What the boot stage fills in.** The classes, with the basis of each
  and the source of our value. MC2 turns the classes into the exact list,
  from three places: the properties of the user's tree with the template
  flag (M9), the names of M6, and the 77 names that m1n1 reads from
  iBoot's tree (`asahi:M5`).

  | Code | What iBoot fills | Basis | The source of our value |
  |---|---|---|---|
  | V3a | `/chosen/memory-map`: the regions of the kernel image, the tree, the boot arguments, the trust cache, the SEP firmware | M6, M7, M8 | The layout of L2d. |
  | V3b | `/chosen`: the base and size of RAM, the random seed | M6 | The machine, and the host's random source. |
  | V3c | `/chosen`: the two firmware version strings | M6, `asahi:I1` | `iBoot-8422.141.2`, the string of `asahi:U5`. It names 13.5, the version of MD1. |
  | V3d | `/chosen`: the chip, the board and the unique chip number | `asahi:V4`, T1 | The chip and the board from the tree. A chip or a board of zeros is unfilled (the file of a restore image holds zeros there, MC2 D1), and the model's chip and board are written there (the board since card #3100, G640: the kernel compares it with the board of the cryptex ticket). The unique number from the machine's identity in the lab (`asahi:V5`). |
  | V3e | `/chosen`: the security state of the machine | M6, T1 | The values of a production machine at full security (*from memory*, MU5). The file lacks `security-domain`, so that row always writes it: the kernel needs it to check a cryptex ticket (card #3100, G641). A value is never chosen to turn a check of the guest off (ST5, MQ5). |
  | V3f | `/chosen`: the boot volume, the boot manifest hash, the boot nonce | T1 (*from memory*) | The volume from the disk that the template built (B6). The hash and the nonce are B3 and ST3. |
  | V3g | `/chosen`: the content of the NVRAM | T1 "NVRAM" (*from memory*) | A variable store of the machine, empty at first, kept with the machine's state. |
  | V3h | The loader's record of its own timing | M6 | Zero. |
  | V3i | `/cpus`: `state` of each CPU | M6 | `running` for the boot CPU and `waiting` for the others. |
  | V3j | Identity: the serial numbers, the region, the MAC addresses | `asahi:V5`, M9 | Made from the machine's identity in the lab, never Apple's form of a real number. |
  | V3k | Calibration of radios, audio and display | `asahi:V5`, M9 | Left empty. Radios are outside the goal line. Sound has its own design, [SOUND.md](SOUND.md), and its calibration stays empty too. |
  | V3l | The display memory and the video record | `asahi:I10`, M2 | The boot stage's carveouts and the framebuffer of `asahi:N23`. |
  | V3m | The memory regions of the coprocessor firmware | T1 (*from memory*) | Reserved and empty. No Apple firmware runs (KX2). |
  | V3n | `/defaults` `serial-device` | M8 | By the transport of the console (H1), MU6. |
  | V3o | The panic region: `/pram` `reg` and `/chosen` `embedded-panic-log-size` | T3 (`pexpert/arm/pe_init.c`: iBoot fills both; the size is a 32-bit integer, the most the kernel writes at the base of `reg`), MS1 | Ours: 64 KiB right below the framebuffer and outside `mem_size`, the size the region's own. Four of the kernel's pages hold the header, the panic string, the backtraces and the list of loaded extensions, and cost 64 KiB of RAM. A restore image's tree holds `reg` as zeros and lacks the size, so without the row a panic leaves no text (MS1, MD12). It turns no check off (ST5). |
  | V3p | The memory controller's lock block: the 11 properties of `/chosen/lock-regs/amcc` (`aperture-count`, `aperture-phys-addr`, `aperture-size`, `plane-count`, `plane-stride`, and the offset, mask and value of the broadcast register and of the cache status) and the 11 of its child `amcc-ctrr-a` (the offset and mask of the lower and upper limits, the offset, mask and value of the enable and of the lock, `page-size-shift`) | MS1 (the panic on `aperture-count`), Q1 answered O1 | The reading of a real M1 (MacBookPro17,1, board J293, macOS 26.6 25G72, read with `ioreg` on 2026-12-17, the `/chosen/lock-regs` subtree only): register offsets, masks and limits, no identity value (`vmlab_hv_devices::apple::amcc::M1`). The 13.5 file has both nodes with only `AAPL,phandle`; the 26.6 tree's empty `amcc-ctrr-b` to `-d` are not added. The machine places the block they describe at the aperture, with the behaviour the trace needs, marked TR (MN5, HM4; card #2684, MS1-REPORT.md "MS1b"). To be checked against a reading from a 13.7.8 boot. |
  | V3q | The boot nonce hash: `BNCH` in `/chosen/manifest-properties` | MC6c (a trace: the start of the 13.5 kernel's AppleImage4 panics without it, reads its 48 bytes whole when it is there and compares them with nothing before it goes on), Q8 answered O2 | Ours, marked TR: 48 bytes of zeros (`macos_tree::BOOT_NONCE_HASH`), taken from no Apple file and the hash of no nonce, because the boot stage verified no manifest and holds no boot nonce. The only property of a manifest node that the stage writes. No property of the local policy (`lp-smb0`, `lp-smb1`, `lp-spih`) and no other manifest property is written (ST3, ST5; card #2721, MC6-REPORT.md "MC6h"). It makes no later check pass: no manifest that Apple signed carries a nonce that hashes to it. |
  | V3r | The fixed clock: `fixed-frequency` on the node of the CPU that boots | MC6j (a trace: the 13.5 kernel's watchdog driver asks for the clock number 4 of its `clock-ids`, reads entry 4 of a table of six as 0 and panics, because the rate does not match the kernel's time); T3 (`pexpert/arm/pe_identify_machine.c`: the kernel reads six frequencies from the node of the running CPU; `pexpert/arm/pe_serial.c`: the UART's clock is the fixed one); T1 "Clocks" (a clock number below 0x100 is a clock of the CPU's node, not an entry of `/arm-io` `clock-frequencies`) | Ours, 24 MHz (`macos_tree::FIXED_FREQUENCY`), the value E: the reference clock that T4's `t8103.dtsi` gives the watchdog, the UART and the I2C buses, the rate of the watchdog's counter of T1 "Watchdog Timer (WDT)", and the rate of the model's own watchdog and counter. That the number 4 is this property is TR. The file of a restore image has none of the six frequencies. The five others have no row: no stop reads them (card #2726, MC6-REPORT.md "MC6j"). `/arm-io` `clock-frequencies` stays zeros: no guest was seen reading an entry, and no public text gives its values. |
  | V3s | The board and the chip revision for the kernel's register settings: `tunableh-board-id`, `tunableh-major-rev` and `tunableh-minor-rev` on `/arm-io/pmgr` | MC6q (a trace: the 13.5 kext of the power manager reads `/chosen` `chip-id`, asks its own node for `tunableh-board-id`, and panics in `AppleT8103PMGR::initDriver` when it is absent; the kernel holds the two other names of the same form) | Ours, marked TR: 4 bytes each, the board of `/chosen` `board-id` and the high and the low four bits of the low byte of `/arm-io` `chip-revision`, as the fills leave them (`macos_tree::TUNABLE_BOARD_NAME` and the two beside it). The file of a restore image has none of the three, and no public text names them. The file holds zeros in `/chosen` `board-id` and in `chip-revision`, so the three are zeros until a row fills those two (card #2739, MC6-REPORT.md "MC6q", Q24). |
  | V3t | Four tables of operating points on `/arm-io/pmgr`: `voltage-states1`, `voltage-states5`, `voltage-states8` and `voltage-states11` | MC6r (a trace: `ApplePMGR::initDriver` of the 13.5 kext panics with "voltage-states<n> not found" for each of the four in turn; it reads the second word of the first entry and the first word of every entry) | Written where the tree lacks the table (`macos_tree::VOLTAGE_STATES`). An entry is two 32-bit words, in the form **read on the J293** (card #2754: the tree of a MacBookPro17,1 after iBoot, by `ioreg -p IODeviceTree` under macOS; the form, the count of entries and the frequencies only). Tables 1 and 5: a period (65 536 000 divided by the MHz, rounded down) and a voltage in mV, for the 5 and the 15 operating points of the E and the P cluster of T4, `t8103.dtsi` (E for the frequencies; the periods read on the J293 are those of the same frequencies). Table 8: 12 frequencies in Hz from 432 MHz to 1464 MHz, each with a word of all ones (read on the J293). Table 11: 3 entries of the number 1 and a voltage. The voltages are ours (D): 500 mV and 1 mV for every 8 MHz, the value of no chip (V6, MD10); no voltage of the J293 is in the model. Card #2744 had written a frequency in Hz and a voltage for all four (T2's `struct perf_state`) and one entry of zeros for the tables 8 and 11; the kext accepts both. The file of a restore image has the tables 0, 2 and 9 only. Not written (D7): the tables `voltage-states1-sram` and `voltage-states5-sram` (a frequency in Hz and a voltage, 5 and 15 entries on the J293), which the kext asks for and does without (cards #2744 and #2754, MC6-REPORT.md "MC6r" and "MC6s"). |
  | V3u | What iBoot leaves for the display's four DARTs: `pt-region-<n>` and `l2-tt-<n>` on `dart-dcp`, `dart-disp0`, `dart-dcpext` and `dart-dispext0`, and `dart-id` on every DART node of `/arm-io` | MC6v (the 13.5 kernel checks the four DARTs against the tree and panics in t8020dart at "Can't ignore lock validation" without them) | Ours, in the form **read on the J293** (card #2757): a region of 10 pages for stream 0 and of 2 pages for stream 4, in RAM that the boot stage takes out of `mem_size` (`apple::IbootMemory`), TTBR 0 of the stream at the region's start (TR), `dart-id` the node's place among the DART nodes in tree order (MC6-REPORT.md "MC6v"). |
  | V3v | 28 more entries of `/defaults` `pmap-io-ranges` | MC6v (the kernel's pmap must know the regions of V3u as I/O ranges, T3 `pmap_compute_io_rgns`) | Ours, in the form and with the counts, sizes and flag words **read on the J293**: 8 `RVBR`, 8 `CPMU`, 1 `SMKD`, 6 `CARV` and 5 `GUAT`, appended only where the tree does not name the address (`macos_tree::IBOOT_IO_RANGES`; card #2757, MC6-REPORT.md "MC6v"). |
  | V3w | The GPU's regions on `/arm-io/sgx`: `-base` and `-size` of `gpu-region`, `gfx-shared-region`, `gfx-shared-l2-region`, `gfx-handoff` and `gfx-data`, of `gfx-data-shared-ro` and `gfx-data-shared-rw`, and of `rtkit-private-vm-region`, and `ttbat-phys-addr-base` | MC17's YA1 and YU2 (the 13.5 file has `sgx` with none of the 17 names), T2 (`hw/uat.py`, `agx/__init__.py`, `kboot_gpu.c`: what three of the regions and the firmware's address space are), T1 "AGX" | Ours, in the form **read on the J293** (card #2765): the five regions are the five `GUAT` entries of V3v in their order, 1, 16, 1, 1 and 69 pages, in RAM that the boot stage takes out of `mem_size`; the two `shared` regions a base and a size of 0; the firmware's address space T1's and T2's value (E), the same on the J293; `ttbat-phys-addr-base` the address of `gpu-region` in 16K pages. Not written: `gptbat-ready`, `perf-state-count`, `perf-state-table-count` and `perf-states` (MS7-REPORT.md "GPU YC2", G5). The GPU's model reads its three regions where the rows name them (`apple::IbootMemory::agx_regions`). |
  | V3x | The segments of the GPU coprocessor's firmware: `segment-names` and `segment-ranges` on `/arm-io/gfx-asc` | MC17's YA1 and YA2 (the 13.5 file has the node with neither), T2 (`src/adt.h`, `struct adt_segment_ranges`) | Ours, in the form **read on the J293** (card #2765): two segments of 19 and 69 pages, the second the region `gfx-data`, each at one physical and remapped address, one after the other from the start of the firmware's address space, the last word 1 and 0. The first is 19 pages of zeros that the boot stage takes out of `mem_size`, in no entry of `pmap-io-ranges`. No Apple firmware runs (KX2, ST6), so both name memory of ours (`macos_tree::segment_ranges`). |
  | V3y | The count and the list of stream ids of the DARTs of the two PCIe controllers that the machine does not have: `sid-count` and `sids` on `/arm-io/dart-apciec0` and `/arm-io/dart-apciec1` | MC6x's W3 and MC6y (a trace: the 13.5 kernel's DART driver compares the count of the node with a count that it takes from the DART and panics where they differ, and its panic names the hardware's count as 16; card #2775 found no register of the DART model that changes that count) | Ours, marked TR: 16 (`macos_tree::STREAM_ID_COUNT`), 4 bytes, written only where the node has the property. No reading of a real M1 stands behind it: the J293 reading (Q36) replaces or confirms it. `sids` of the two nodes becomes the node's own `sids-a0`, where the node has both: with the count alone the driver fails a check of its own on the list (stop Y5 of MC6y), and the file has the list in the form of this count there, beside a `sid-count-a0` that is this count. No byte of the list is in the repo. `sid-count-a0` and `sids-a0` stay as the file has them. It turns no check off (ST5): the kernel's comparison runs and passes. Not written under the monitors: the driver of the 27.3.1 kernel takes the 64 of the file and no other count (card #3258, G1461). There the two PCIe hosts of the type C ports and their DARTs go out of the tree in memory, `REMOVALS` with `When::Monitored` (G1463) |
  | V3ab | `pre-loaded` on `/arm-io/pmp/iop-pmp-nub`, the nub of the power manager's coprocessor (PMP) | GPU YC3 (card #2802, stop G1): a trace of blocked threads shows the GPU's driver, the JPEG and ANE drivers and the CLPC sleeping in the 13.5 power manager driver for the whole boot, and RTBuddy of the PMP started but never starting the coprocessor | Ours, marked TR: 1 as a 32-bit integer, where the tree has the nub; the file of the J274 has neither flag, and the J293 was not read. With it RTBuddy starts the PMP's CPU and boots RTKit; with `running` as well it waits for a message of the coprocessor that no text names and panics ("PMP not started"). The machine has the PMP under a kernel collection (`Asc::pmp`, `apple/pmp.rs`), at the first `reg` of the node on the AIC lines 511 to 514 in a row, which V4 checks; the tree lists them as 512, 511, 514, 513. No Apple firmware runs (KX2): the conversation on endpoint 0x20 is ours, from T2's `fw/pmp.py`. |
  | V3ac | `pre-loaded`, `running`, `segment-names` and `segment-ranges` on `/arm-io/dcp/iop-dcp-nub` and `/arm-io/dcpext/iop-dcpext-nub`, the nubs of the two display coprocessors | Display YC7 (card #2804, stop D1): RTBuddy of the 13.5 kernel starts the DCP's driver and never its mailbox without them, and with `pre-loaded` alone it panics where it takes the firmware over | Ours, marked TR: the names are those of V3z, which rest on the J293's nub of the ANS2; T2 m1n1 reserves the DCP's firmware from `segment-ranges` of the nub. 1 as a 32-bit integer for the two flags; the segments are 1 and 2 pages of zeros for each DCP that the boot stage keeps in IbootMemory (`DCP_FIRMWARE_PAGES`) and maps from bus address 0 of stream 0 of the DCP's DART. No Apple firmware runs (KX2). |
  | V3ad | The GPU's operating points on `/arm-io/sgx`: `perf-states`, `perf-state-count`, `perf-state-table-count` and `gpu-num-perf-states` | GPU YC4 (card #2806, stop G2): a trace of the 13.5 kernel shows Apple's GPU driver asking `sgx` for `gpu-num-perf-states`, `perf-state-table-count`, `perf-states` and `perf-states-sram`, loading one entry of the table more than that count, and panicking in its firmware's setup where its base state is past the count. The file of the J274 holds a table of zeros and a count below the base state, which is 3 where the tree has no `gpu-perf-base-pstate` (T2, `proxyclient/m1n1/agx/initdata.py`) | Ours, in the form **read on the J293** (card #2806, counts and sizes only): `perf-states` of 8 bytes for each point (T2's `struct perf_state`, a frequency in Hz and a voltage in mV), `perf-state-count` the count of points, `gpu-num-perf-states` one less (the first point is the GPU off), `perf-state-table-count` 1, and neither `perf-states-sram` nor `gpu-perf-base-pstate`. The points are the seven of the m1n1 path (`apple::GPU_PERF_STATES`), measured on no chip. Written where the machine has the GPU (`macos_tree::gpu_perf_states`). |
  | V3ae | The nub of the GPU's coprocessor as iBoot leaves it: `pre-loaded`, `segment-names` and `segment-ranges` on `/arm-io/gfx-asc/iop-gfx-nub` | GPU YC4 (card #2806, stop G3): the 13.5 firmware kext of the GPU panics at its start because the firmware "was not loaded by iBoot"; with `pre-loaded` alone RTBuddy fails a check in its load of the firmware; with the three it resumes the coprocessor | Ours, in the form **read on the J293** (card #2806, names and sizes only): `pre-loaded` of 4 bytes with the value 1, the names and the 64 bytes of ranges that V3x writes on `gfx-asc`, and no `running`. Written where the machine has the GPU and the tree has the nub. No Apple firmware runs (KX2, ST6): the CPU that RTBuddy starts is the model's. **Every machine under a kernel collection has the GPU's `sgx` and coprocessor** (GPU YC4b, card #2829, stop G7), with or without `gpu = "agx"`: the fills of V3w, V3x, V3ad and V3ae never looked at the description, so without the device RTBuddy started a coprocessor that was not there, waited 20 s and panicked. Without `gpu = "agx"` the firmware model has the renderer that draws nothing and opens no host device. |
  | V3af | Reduced Security with the board's cryptex ticket: `lp-smb0` and `lp-spih` in `/chosen/asmb` | Question 42 of card #3092, answered by the operator on 2026-12-24; T1 and the Apple Platform Security guide, pages 37 and 42 (a Mac in Reduced Security takes the ticket for a board, and the kernel compares the hash of the ticket); T3 (`bsd/kern/kern_csr.c`: a boolean of the node is a 32-bit integer) | Written only for a machine whose disk has the board's ticket of the user's 13.5 restore image (`macos_tree::Inputs::cryptex_ticket`): 1 as a 32-bit integer, and the SHA-384 of the ticket file, computed from the disk at each start. A disk without the ticket gets neither. See the decision below. |
  | V3ag | `running`, `segment-names` and `segment-ranges` on `/arm-io/pmp/iop-pmp-nub`, on a boot under the monitors (macOS 27) only | Card #3258, stop G1458: the 27.3.1 kernel refuses a coprocessor whose nub says `pre-loaded` and no more, with and without the segments; with the three it resumes the PMP. T2 (`kboot.c`, the list of the properties of this nub that Linux does not get, names the segments) | Ours, marked TR: the names of V3z, two segments of 1 and 2 pages below the regions of the boot stage, zeros (KX2). The 13.5 kernel gets none of the three |

- **V3q, the decision (Q8 of `MC6-REPORT.md`, answered O2).** On
  2026-12-17 the operator answered Q8 with O2, in the narrowed form that
  MC6c recommends (the answer came through the overseer, mail 1795; card
  #2721). The constraints of the answer:
  - The boot stage fills `BNCH` alone, in `/chosen/manifest-properties`
    of the tree that it hands the kernel, with 48 bytes.
  - The value is ours and is marked TR. It is not taken from any Apple
    file.
  - No other manifest property is written. No policy property was allowed
    by this decision. Since 2026-12-24, V3af below allows `lp-smb0` and
    `lp-spih`, and no other.
  - ST3 and ST5 stay as they are. The decision allows this one value and
    no setting whose purpose is to turn a check of the guest off. The
    check of B4 is ahead and is untouched, and MQ7 stays open.

  The row is `macos_tree::FILLS` V3q, and two tests hold the table and a
  filled made-up tree to the constraints.
- **V3af, the decision (question 42 of card #3092).** On 2026-12-24 the
  operator answered: "Yes, Reduced Security with the ticket from the
  restore image: nothing is asked of Apple and nothing leaves the host."
  This changes the constraint of V3q on policy properties for two names:
  - The boot stage writes `lp-smb0` and `lp-spih`, and only for a disk that
    has the board's ticket. The ticket is the one of the restore image,
    unchanged. `lp-spih` is the hash of the file on the disk.
  - Everything else stays forbidden (ST5): any other property of the boot
    policy, Permissive Security, authenticated root off, a changed or
    made-up ticket, a trust cache that goes to the kernel around the
    ticket, a patch of the guest, and a request to a server of Apple.
  - What the setting gives up is the binding of the ticket to one machine
    and one nonce. Apple's signature, the board, the digests, the seals and
    the trust caches are checked by the kernel as before.

  The rows are `macos_tree::FILLS` V3af (card #3100), and tests hold the
  table to these two names.
- **V4. The tree must agree with the model.** At boot the stage compares
  `reg` and the interrupts of every node whose device the model has with the
  model's map, which comes from `asahi:W4`. A difference refuses the boot
  and names the node. The model's addresses never come from the user's
  file. The check runs on the tree after the fills of V3, so a property
  that iBoot fills is checked as filled (MC2 D1). The map checks only the
  `reg` entries that the real tree's node has: the SMC's SRAM window is a
  region of the model's map and not a `reg` entry of the real `smc` node,
  so V4 checks the SMC's first entry only (MC2 D2).
- **V5. Nodes of devices the model lacks.** A real tree names a few hundred
  nodes, and the model has the devices of M11. For each other node there are
  three ways: a register file (tier `asahi:T2`), no device (`asahi:T3`: reads 0 and
  logs), or the node removed from the tree in memory. The m1n1 hypervisor
  removes nodes for its own needs (M8). Whether a removal is inside RA2 is
  MQ4. Until the answer the design prefers `asahi:T2` and `asahi:T3`, and
  removes nothing. Answered on 2026-12-19, MQ4 = O1: a node of a device
  outside the goal line may go, by the table `macos_tree::REMOVALS`. A
  row may also take only named properties of a node: `uart2` loses the
  three that link it to the SIO's DMA, which has no model (S29, card
  #2847, `MC6-REPORT.md` MC12n, its Q1).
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
  4. With a name and no rule it becomes a stored row, marked TR ("from a
     trace only"), and the boot goes on.
  5. If the boot then stops in a way that depends on the value read, that is
     ST1.
- **P3. What to expect beyond Linux's 31** (*est.*, the log decides). The
  rows that `asahi:A4` stored "never to get behaviour here": the pointer
  authentication control, the read-only region, the translation lock and
  the uncore counters. macOS changes that. The SPRR and GXF set in full.
  And what M4 adds, whose list is in factory memory. The page
  compression instructions (`asahi:A5d`) are built since card #3485, and AMX
  (`asahi:A5f`) since card #2974. `AIDR_EL1` names both.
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
  - The tables of I/O ranges in the tree that the guarded code reads (M6).
    They need no model, but an address the model lacks and a table names
    is an access with no device (`asahi:T3`) under P2.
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
    signed at EL0 fails at EL1, and the test fails on our model, ST1
    applies if no public text gives the rule.
    One rule of that control is built since card #2836 (MC12k, stop S27):
    under the Apple mode of `APCTL_EL1` SCTLR's EnIA, EnDA and EnDB
    enable their keys at EL0 alone. A published XNU text of an older
    version gives it, and the 13.5 kernel depends on it.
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
  one, and else it is stored and marked TR.
- **HM4. Each device model keeps its mark.** E with the guest, D, or TR. A
  part marked TR is a guess that one trace supports, and it is the first
  place to look when a later stage fails.

### The expected order (*est.*, HM2 decides)

| Code | Part | State (M11) | What macOS adds | Size |
|---|---|---|---|---|
| H1 | The serial console | Built | The kernel's console is `uart0` or the DockChannel port (M8). Which one the tree of the J274 selects, and what the command line must say, is MU6. The open texts for the DockChannel port and the parts of a model are in `DQ3-DOCKCHANNEL.md` (card #1762). The output side of the DockChannel port, DK1 to DK4 of DQ3 by DO1, is built (card #1774): output by polling, the interrupt block as stored registers with no line, snapshot and reset, the two ranges in the map and in our own tree, its bytes in a log of their own beside the serial log. Input and the interrupt line (DK5, DK6) wait by `asahi:D7`. | S, and 1 unit (S) for DK1 to DK4 |
| H2 | The AIC and the FIQ sources | Built | Apple's driver in place of Linux's, on the same registers. | S |
| H3 | The power manager | A register file with the CPU start block | Apple's driver works from the tables of the tree: every device, clock and performance state. The register file takes its shape from those tables at boot, under V4. | M |
| H4 | CPU start and idle | The reset address (`asahi:H8`) | The register blocks per CPU that the tree names (M6), the cluster blocks, the frequency states (`asahi:H9`). **The reset address of every CPU (card #2754):** the 13.5 kernel writes no reset address before it starts a CPU through the CPU start block, so under a kernel collection the first word of each CPU's implementation registers holds the page of the entry with the lock bit when the boot hands over and after a reset of the machine (`apple.rs`), marked TR and E: a trace (each CPU started at 0), and T2, m1n1 v1.9.9, `proxyclient/m1n1/hv/__init__.py`, which answers a guest's read of that word of every CPU with the page of the entry and bit 0 and starts a guest's secondary CPU there. Card #2755 gives it to every CPU under m1n1 too, which writes the word itself. **The word of the weights of a cluster (card #2754):** the 13.5 kext of the power manager searches the 16 fields of 4 bits of the word at +0x206a8 of the E cluster's block, and then of the word at +0x206e0, for the field that holds a number, for each number from 0 to 6, and calls a function that asserts on the T8103 when no field holds it (a trace). The word at +0x206a8 of both clusters holds a field for every number at reset, field n holding n (`vmlab_hv_devices::apple::regfile::CPUFREQ_WEIGHTS_RESET`), marked D: a value of ours and the value of no chip. No listed text names the word, and it is not read on the J293 (macOS gives no access to it). To be checked against a reading by m1n1 on the J293 (MC6-REPORT.md "MC6s"). | M |
| H5 | The watchdog | Built | The kernel arms it and a daemon feeds it. A boot slower than the period is a reset (A8). | S |
| H6 | Pins, clocks, SPMI, the PMIC, the real-time clock | Register files, SPMI built | More cells of the PMIC. The three `spmi,gen1` controllers of the tree with their interrupt areas and AIC lines (TR: T1, T2, T4; card #2738, MC6p); the kernel reads their status and sends no command yet. The PMU `spmi-pmu` at slave 0xf of `nub-spmi` gives the RTC counter at the registers of its `info-rtc` property and keeps the clock offset and the alarm's registers (the places read on the J293, the behaviour D: no public text of the RTC on the bus; card #2755, MC6t). | S |
| H7 | The NVRAM store | None | Apple keeps variables in a flash chip behind SPI (*from memory*). A SPI controller and a flash model, or the tree's copy alone (V3g) if the driver accepts that. MU10. | M |
| H8 | DART, all instances | Built | The locked path and the instances of every device above. | S |
| H9 | The memory controller (`/arm-io/mcc`) | The lock block of V3p (card #2684), and the two DRAM configuration registers of the DCS blocks (card #2736) | The 13.5 kext of the memory cache reads `DRAMCFG0` (+0xdc4) and `DRAMCFG1` (+0xdbc) of each of the 8 DCS blocks, 0x40000 apart from `reg` 2 of `/arm-io/mcc` (`0x2_0020_0000`) on: 16 reads of 4 bytes and no write (MC6k F6, a trace). The names, the offsets, the stride and the values are T2's (m1n1 v1.9.9, `src/mcc.c`, which gives each a default and a fast value). The base and the count of 8 are the trace's. T2 takes the count from the tree's `dcs_num_channels`. The model answers T2's default values in every block and drops a write (`vmlab_hv_devices::apple::amcc::M1_DCS`), marked TR: T2 defines the values and no code of the tag uses them, so no text says that a real M1 holds them after iBoot or that the registers are read-only. Every other address of the DCS blocks stays with no device (`asahi:T3`). To be checked against a reading of the J293 Mac (`M1N1-SETUP.md`, `mccplanes.py --dcs`). **The words of each plane from +0xa000 to +0xa0fc (card #2730):** the 13.5 kext asserts that the word at +0xa010 of plane 0 is not 0 (its DSID limits, MC6k, matched by address). The lock block answers the 64 words of the range in each of the four planes (`vmlab_hv_devices::apple::amcc::M1_PLANE_WORDS`) at reset, and a word keeps what is written, marked TR: past the assertion the kext reads 14 of the words of plane 0 and writes the same 14, 4 with another value than the one read (MC6l). Source: the reading of a real M1 (MacBookPro17,1, board J293) on 2026-12-18, by m1n1 v1.9.9 with the screen page of card #2737 (MC6o), right after iBoot (boot firmware 13.5 under the 26.6 system firmware, MR2 of `M1N1-SETUP.md`), from the operator's photo of the page: register values only, no identity value. All four planes read the same, and the words from +0xa080 on read 0. No public text names the registers or gives a value, or says what a real M1 answers after a write. Nothing outside the range is filled, and the CTRR limits stay 0 (Q5). The same reading gives `DRAMCFG0` and `DRAMCFG1` of all 8 DCS blocks as T2's default values, which confirms the values of card #2736 on that Mac (MC6-REPORT.md "MC6k", "MC6n", "MC6l"). **The enable of the memory cache and the broadcast (card #2739):** the 13.5 kext of the memory cache sets bit 0 of the broadcast register, writes 16 ways to the register of `cache-status-reg-offset` of plane 0 (+0x1c00), clears the bit, and reads the word after it (+0x1c04) of each plane until it holds the ways (a trace, MC6q). The enable keeps the ways written, the counts of data ways (bits 14 to 10) and tag ways (bits 9 to 5) at +0x1c04 follow it at once, and under the broadcast a write of plane 0 goes to every plane (`vmlab_hv_devices::apple::amcc`, `CacheCounts`), marked TR: the two registers and the fields are T2's (`src/mcc.c`, `mcc_enable_cache`), the broadcast is the trace's and the name of the tree's property. Without them the kext's start never ended, the power manager's driver waited for it, and no other CPU started (MC6-REPORT.md "MC6q"). | S |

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
  None of that is documented, so this route is not designed.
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
| K5 | The always-on processor, the power metrics processor, the audio, video, camera and neural coprocessors | None | Outside the goal line. The sound of the headphones needs none of them ([SOUND.md](SOUND.md)). A mailbox that answers the RTKit start and reports no endpoint, or `asahi:T3`. Whether the boot waits for one of them is MU11. | S each, if that is enough |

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
    endpoints and a format for none. A trace of a real SEP could show
    the formats (MQ9, MD4). Size XL, and it may not be possible.
  - **EO3. The real firmware.** Not possible: it is encrypted (E1). Finding
    the key is not something this project does.
  - **EO4. Stop.** The macOS path ends at the stage that EM3 reached.
- **E4. Where this design stops.** At the end of MS3, with the report of
  EM1 to EM4 (ST2 for the SEP). It designs neither EO1 nor EO2 further. It
  names no setting that makes the kernel or a daemon skip a check that the
  SEP would answer (ST5).
- **E5. The SEP device of ours, the decision (Q14 of `MC6-REPORT.md`,
  answered O1).** On 2026-12-17 the operator answered Q14 with O1 (the
  answer came through the overseer, mail 1800; card #2723). The model has
  a device of our own at the first range of `/arm-io/sep`
  (`vmlab_hv_devices::apple::sep`, `apple::map::SEP`, the part of MN18).
  The limits of the answer:
  - The device has the ASC's mailbox of the node, under the accesses of
    the 13.5 kernel: each register of 64 bits as two words of 32 bits, and
    bit 0 of the A2I control kept (MC6g F8).
  - Its boot ROM endpoint (0xff) answers one request, the type 0x1b that
    the kernel sends at its SIO HMAC invalidation, with the type 0x7f on
    the same endpoint with the same tag. The reply type is ours and is
    marked TR: an inference from the four request and reply pairs of T2
    and from the kernel's own check on our model (MC6g F6), in no text. It
    is true of our machine, which has no hibernation image and no key of
    one.
  - Every other message gets a log line with its endpoint, type and the
    other fields of the public header, and no reply.
  - Nothing else: no boot conversation (get status, boot TZ0, boot IMG4),
    no endpoint discovery, no reply that says the SEP accepted its
    firmware, no service. No SEP firmware runs (KX2). The node stays in
    the tree (not O3).
  - ST5 stays as it is: the device turns no check of the guest off. The
    kernel asks the ROM to invalidate a key and requires the ROM's answer.

  **How it relates to DP2.** The decision takes nothing from DP2. EO1, EO2
  and EO4 stay open, MQ6 stays unanswered, and E4 stays: this design
  still designs neither EO1 nor EO2. The device is the mailbox that MN18
  and EM1 to EM4 need, with one answer more than "present and silent"
  (EM3's first case), which the kernel needs to leave its lockdown. Its
  log of the unanswered messages is the measurement of EM2 and EM4. If
  DP2 ends in EO2, the device is the place where a model would be built.
  By KX1 the one answer is a case of its own: a message that a trace
  shows and no text explains (item 3), answered by the operator's
  decision and not by the model's guess.

- **E6. The SEP model, the decision (Q1 of MC12f in `MC6-REPORT.md`,
  answered O1).** On 2026-12-19 the operator answered Q1 of MC12f with O1
  (overseer mail 1998; card #2814, MC12g): build the SEP model, EO2. E5's
  device is the place. What card #2814 built, and its limits:
  - The boot conversation of the open drivers (T2 `hw/sep.py`, T4
    `sep.rs`): get status, boot TZ0, boot IMG4 with the shared memory
    message, each answered by KX1 item 1. Three parts are marked TR,
    from traces of the 13.5 kernel on the model and in no text: the
    status value in the answer to get status (1 in the boot ROM, 2 after
    boot TZ0), the type 0x14 that the kernel sends the shared memory
    endpoint where the open drivers send 0x18, and the fill of the
    mailbox's queues in its controls.
  - The answer to boot IMG4 is the "firmware accepted" reply. MQ6 = O1
    allows the model to give it: a SEP model with keys of its own per
    machine is its own authority for it. The model reads neither the
    firmware nor the shared memory, checks no manifest and runs no
    firmware (KX2).
  - The endpoint discovery on 0xfd for the seven endpoints that T1 names
    by four characters, and a table of T1's 15 endpoints with the
    messages the texts name. After the message that the system is up,
    one message of the type 1 for each of the seven, which says that
    the endpoint has started and gives its OOL buffer sizes (T1's
    values, the type and each endpoint's value TR, card #2852, stop
    S30). Without it the kernel publishes no endpoint service and
    kernelmanagerd never checks in. A message with no answer gets a log line
    that names it by the table. No service is built yet: no key store, no
    xART, no anti-replay state. By MQ6 = O1 the model may keep keys of
    its own per machine in the machine folder, like the swtpm state,
    and serve them. The formats of key store requests come from the
    trace of #2815, and the boot of card #2814 sent the key store no
    request, so no key and no file in the machine folder exists yet.
  - The SEP firmware of the boot set is on the `iSCPreboot` volume of a
    composed disk and in the `SEPFW` region as one whole Image4 with no
    manifest (`boot_set::sep_firmware`).
  - By MQ4 = O1 the boot stage takes the `xART` child of the SEP's nub
    out of the tree in memory (`macos_tree::REMOVALS`, one row with its
    reason, one line in the boot log, the file on disk unchanged). The
    model has no xART service, the anti-replay storage of the SEP is no
    part of a stage up to the goal line (MD5), and no open text gives
    the format of its requests. With the node the guest's boot task of
    data protection stopped at the gigalocker of the xART volume (S16),
    before it reached the mailbox. Without it the task boots the SEP on
    the model and ends without an error. `MC6-REPORT.md`, section
    MC12g.

## S6. Trust caches (G6) and the disk (G7)

- **B1. The static trust cache.** The restore image has a trust cache file
  for each disk image in it (*from memory*, MU4). iBoot puts the one of the
  root into RAM and names it in the memory map. Our stage does the same:
  it unwraps the file (L2a) and writes the region in the form that the
  kernel reads (M7). The form is in factory memory, and the writer is our
  own code. Whether the driver that loads module 0
  checks more than its format is MU13.
- **B2. The agent is not in a trust cache and needs none.** A program
  outside the system needs a signature of some kind, and a signature with
  no identity ("ad hoc") is enough for one that asks for no privilege of
  the platform (*from memory*). The Intel agent is signed that way today.
  No check of the guest is passed around.
- **B3. The sealed system volume.** The kernel checks the root volume
  against a hash that the boot chain hands it (T6: BD1, BD3). With an
  unmodified system image and the matching value of the restore image the
  check holds by itself. Where our stage gets the value is MU14.
- **B4. Signed for one machine: the likely hard stop.** From macOS 13 a part
  of the system that every program needs, the shared library cache, is in a
  separate image that is attached at boot with a manifest. On a real Mac
  that manifest is signed by Apple for the identity of the one machine,
  when macOS is installed (T6: BD7). The model has
  an identity of its own (V3d, V3j), and no manifest for it exists. Whether
  13.5 refuses to attach the image without one, on the path that our stage
  takes, cannot be read anywhere. MS4 measures it. If it refuses, that is
  ST3: the design builds nothing that makes the guest accept it.
- **B5. The keys of the data volume.** On an internal disk the data volume
  is encrypted with keys that the SEP holds, even with no password set
  (T6: BD5). So a data volume as Apple's installer makes it needs
  the key store of the SEP (EM4). Whether the kernel mounts a data volume
  that was made without encryption on the internal disk is MU15. If not,
  that is ST4, and it is tied to DP2.
- **B6. The disk has three routes, and none is cheap.**

  | Code | Route | What it needs | Size | Stops at |
  |---|---|---|---|---|
  | B6a | A RAM disk as root | The restore image has a small system for the installer that boots from a RAM disk (*from memory*). The boot stage loads it as one more region (V3a). No disk format, no data volume. | S to M | It is not an installed macOS. It proves B1 and the first user process early. It does not prove B3 (BD3), and whether it proves B4 is MU21. |
  | B6b | Compose the disk on the host | A GPT disk with one APFS container: the system volume as the image holds it, a data volume, the boot volume. vmlab has no APFS code. A writer of our own from T6. The system volume is copied whole and stays sealed. | XL, about 22 units (AW1 to AW12) | MU15, and what a first boot expects on a data volume that no installer filled. |
  | B6c | Run Apple's installer system on the model | It expects a host on a USB cable that sends the images and asks Apple's server for the signatures of B4 (*from memory*). A USB device mode, the host side of that protocol. | XL | ST3 by construction: it asks Apple to sign for the machine. |

  **The plan:** MS4 runs on B6a. MC10 is a paper spike on B6b, started
  early, because B6b decides whether MS5 is reachable at all. B6c is not
  planned. The spike is done: section "MC10" below. It asks three changes
  of the plan (BR1 to BR3).
- **B7. The disk device under macOS** is K3.

## S7. Display and GPU (G8), beyond `asahi:Z23` to `asahi:Z30` and `gs1:`

Outside the first goal line of the design, and inside the goal since the
operator's answer Q29 = O2 (MD5). Y2 is sized in cards by MC16 (the section
"MC16" below), and Y3 by MC17 (the section "MC17" below).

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
  is designed. MC17 sized it again against the model as built: about 27
  units in the cards YC1 to YC11 ("MC17. The GPU under Apple's driver and
  the window server, on paper").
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
  container signature. It already refuses the files that A2 keeps beside
  the disk, which are Apple containers. It does not see the disk: the check
  looks for the APFS signature at one offset of a file
  (`src/template/apple_assets.rs`), and in a GPT disk the container starts
  elsewhere. So the store record of such a template gets a mark,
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
  one disk on `apple_nvme`, no display device, the transport of A5, and the
  boot budget of A8. The VM's own `gpu { mode = "agx" }` adds the GPU, and
  vmlab then sets by itself what Apple's display driver needs: the 36
  callbacks and five of the eleven endpoints of the display coprocessor
  (card #3019; all eleven end each boot with S30, W1 of `MS7-REPORT.md`).
  Without the block the machine is as it was: the boot framebuffer with the
  kernel's console. The host then needs a GPU with Vulkan 1.3, and a start
  without one is refused before the guest runs.
- **A7. Refusals:** `m1n1` with a macOS template, a registry source, a push
  (A3), a `display` (the board has no display device to choose), a `gpu {}`
  of another mode than `agx`, and an online snapshot, until what the GPU's
  renderer holds between jobs is in it and a restore of a VM of vmlab is
  proven (`reports/card-3019.md`). A `gpu { mode = "agx" }` on a VM was
  refused until card #3019. On a template also: a `gpu {}` without a `login`
  or a `login` without a `gpu {}`, more than one `login`, a `login` that
  breaks TB9, a `provision`, a `playbook` or a `nic` without a `login`, a
  `variant`, a layered source, and a `version` that names no release that
  the build knows (card #3274). A clone inherits no `gpu {}`.
  A template with a `login` boots its build VM with the GPU (TS4 to TS7 of
  "The finished template", card #3275).
- **A8. Speed.** Three facts and one unknown.
  - The emulator ran a Debian boot at 279 million instructions per second
    (`3e:` J9), and Linux on this machine reached its shell after 12.6
    billion instructions at eight vCPUs (`asahi:U8`).
  - The guest's clock is the machine's clock, not the host's
    (`asahi:Z16` reports machine seconds apart from host seconds). So a
    time limit inside the guest, the watchdog of H5 among them, does not
    fire because the host is slow.
  - The kernel has its own scale for its time limits, a property of the
    tree (M6). It stays absent. It is used only if a limit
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
     On helios, with its several checkouts, the file is fetched once into
     the directory of `VMLAB_APPLE_ASSETS` and `just apple-assets::link`
     links the checkout's manifest path to it. Its size and SHA-256 are
     recorded (facts, AM4).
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

  A boot of a throwaway copy of a base disk gets the copy in the memory of
  helios (card #3053), because a slow sync in `/home` can end it with S40:

  ```
  python3 hv/scripts/macos-m1-disk.py --card <card> --boot <run> \
    --from <base>.img --work <run folder> -- <boot command> <arguments>
  ```

  - The boot command takes the path of the disk from the environment variable
    `DISK`, makes no copy itself, and stays until the boot is over. The
    script removes the copy then, and also when it is stopped. Stop a boot
    with SIGTERM to the script, not to vmlab-hv.
  - Logs, frames and base disks stay in the work folder under `/home`.
  - The script takes `/home` and says so when less than 90 GB of memory are
    available or two copies are there. Write into the report which place a
    boot had. Do not go around the limit: builds need the memory.
  - A script killed with SIGKILL leaves the copy. The next start removes it.
  - A disk that a later run needs is made in `/home`, never in memory.
- **F6. What these proofs cannot show.** There is no reference machine
  (MD4), so "the unmodified guest runs" is the only oracle, and a part
  marked TR rests on one trace. It is still the strictest guest the model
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

MS6 and MS7 are inside the goal (MD5, Q29 = O2): the goal is reached when
the window server draws the login window, which is the pass line of MS7.
MS6 is sized as the cards YC1 to YC9 of the section "MC16".

### The feature list

"Mark" is E for a part that macOS exercises, D for a part from
documentation only, TR for a part that rests on a trace, and "?" where the
stage decides.

| Code | Feature | Stage | Size | Mark | Depends on |
|---|---|---|---|---|---|
| MN1 | The container reader and the decompressor (L2a, L2b) | MS1 | M | E | |
| MN2 | The kernel collection loader, the layout, the entry state (L2c to L2f) | MS1 | S | E | MN1 |
| MN3 | The tree: read the user's file, fill by V3, check by V4 | MS1 | M | E | |
| MN4 | The stop mode of the loud log and the node names (P2, HM2) | MS1 | S | E | |
| MN5 | The rows that the kernel's start touches (P3) | MS1 | M | E, TR | MN4 |
| MN6 | Pointer authentication under Apple's control registers (P5) | MS2 | M | TR | MN5 |
| MN7 | SPRR and GXF under the kernel: guarded exceptions, locks, the EL0 register, the TLB (P4) | MS2 | L | E, TR | MN5 |
| MN8 | The read-only region, the translation lock, the counters (P3) | MS2 | M | TR | MN5 |
| MN9 | The console and the AIC under Apple's drivers (H1, H2). The DockChannel's output (DK1 to DK4) is out of it, built by card #1774 (DO1); its input and interrupt line (DK5, DK6) stay in it. | MS2 | S | E | |
| MN10 | The power manager from the tree's tables (H3) | MS2 | M | E, TR | MN3 |
| MN11 | CPU start and idle with the five blocks (H4) | MS2 | M | E, TR | MN10 |
| MN12 | Watchdog, pins, clocks, SPMI, the clock chip (H5, H6) | MS2 | S | E | |
| MN13 | The NVRAM store (H7) | MS3 | M | ? | |
| MN14 | RTKit under Apple's client (K1) | MS3 | S to M | E, TR | |
| MN15 | The SMC's keys (K2) | MS3 | M | E, TR | MN14 |
| MN16 | The disk under Apple's driver (K3) | MS3 | M | E, TR | MN14 |
| MN17 | The quiet coprocessors (K5) | MS3 | S to M | TR | MN14 |
| MN18 | The SEP mailbox for EM1 to EM4 (E2). The mailbox and the one answer of E5 are built (card #2723), and the boot conversation and the discovery of E6 (card #2814) | MS3 | S | TR | |
| MN19 | The trust cache region and the RAM disk root (B1, B6a) | MS4 | M | E | MN2 |
| MN20 | The disk composer (B6b) | MS5 | L to XL | E | MC10 |
| MN21 | The agent for `aarch64-apple-darwin` and its transport (A4, A5) | MS5 | M | E | |
| MN22 | The vmlab side: declare, the template with its mark, the profile, the refusals, the manual and the PRD (A1 to A7) | MS5 | M | E | MN20 |
| MN23 | USB under Apple's driver (K4) | after MS5 | M to L | E, TR | |
| MN24 | The display and the GPU (Y2, Y3). Inside the goal by MD5 (Q29 = O2). Y2 is about 20 units in the cards YC1 to YC9 of the section "MC16"; Y3 is about 27 units in the cards YC1 to YC11 of the section "MC17" | MS6, MS7 | XL (about 20 units, *est.*) and two phases | E, TR | `asahi:Z30`, `gs1:GZ11` |

In sum (*est.*), to MS5 and without MN23 and MN24: about 50 units, a little
more than `asahi:` to the end of its G2 (45). MN20 is the widest estimate
in it. The sum holds only if none of ST1 to ST4 stops the path. MC10 sized
MN20 by its parts at about 22 units (AW1 to AW12). If the 50 counted MN20
as one L, the sum to MS5 is about 66.

### Where the design stops

- **ST1. A register value that only Apple's code explains.** The kernel
  branches on a read, or tests a property of pointer authentication, and
  no public text gives the answer (P2 step 5, P5). The stage reports the
  encoding and the PC and goes back to the operator. A reference machine
  can answer a value (MD4).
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
  Answered for one setting: Reduced Security with the board's ticket
  (V3af, 2026-12-24).
  Settings that only say what the machine is, or choose the console, are
  configuration and are used.
- **ST6. The coprocessor firmware.** Not run (KX2).

### Risks

- **MR1.** The path stops at ST2, ST3 or ST4 after the work of MS1 to MS3
  is spent. That work is about 30 units (*est.*). The mitigation is the
  order: MC9 and MC10 answer the three as early as a boot or a document
  can, and DP2 is before MN20.
- **MR2.** A part marked TR is wrong in a way that shows much later, as a
  hang with no message. HM4 keeps the list of TR parts, and each report
  carries it.
- **MR3.** The user's tree does not agree with the model's map (V4) at an
  address that `asahi:` took from Linux's tree. Then the model is wrong for
  Linux too, and the fix is a finding against `asahi:`.
- **MR4.** Speed (A8). A boot of an hour makes each try of HM2 slow, and
  the method is tries. Snapshots of the machine at the last good point cut
  the cost: MC5 proves that a snapshot of a running kernel of macOS
  restores.
- **MR5.** The guarded level changes at every mapping (P4), and the cost on
  the emulator is unknown until MC6 measures it. *Measured by MS5k (card
  #2916): about 1.5 million entries in the first two minutes of a boot. The
  TLB holds the entries of both guarded states since then.*
- **MR6.** Apple's file is a moving thing only in name: 13.5 is fixed
  (MD1), but the restore image holds more than one build of some files.
  MC2 records which files the J274 identity selects, by name and hash.
- **MR7.** A worker handles the operator's file wrongly. F5 step 2 and the
  check of #1682 are the guard, and no card but the ones marked "manual"
  touches the file.
- **MR8.** The disk composer is built and its first full boot stops at
  ST3. MC10 found that on paper ST3 is expected (BD9), and that the boot
  which measures it comes after about 19 of the 22 units (BR3). The
  mitigation is BR3: only the reader is built before the operator
  decides.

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
- **MU7.** Whether the kernel uses the page compression instructions
  without asking `AIDR_EL1`. MC6. Answered for AMX: programs of 13.5 ran it
  while `AIDR_EL1` said absent (`reports/card-2974.md`). The kernel of
  27.3.1 ran `wkdmc` while it said absent (card #3444, G1980). 13.5 was not
  short of memory in a boot where it said so (`reports/card-3485.md`).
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
  boot stage hands it over. MC10 on paper, MC11 by a boot. On paper: BD1
  to BD4. Where it comes from is answered. How the driver gets it on this
  chip is in no public text, and a boot from the RAM disk does not ask
  (BD3), so the boot that answers is one of MC12 (BR1, BR2).
- **MU15.** Whether macOS mounts a data volume on the internal disk that
  has no encryption. MC10 on paper, MC12 by a boot. On paper: BD5 and
  BD6. Not answered: the format allows it, and no text says what Apple's
  driver does with it on internal storage.
  Answered by boots (card MC12j, #2831, stop S23): the 13.5 driver
  mounts it in a container that says it uses software cryptography
  (`NX_CRYPTO_SW`), and refuses it in a container without the flag
  (FB15 of `content::FIRST_BOOT`, section MC12j of `MC6-REPORT.md`).
- **MU16.** What a headless system does without the window server. MC15.
- **MU17.** Whether 13.5 attaches the shared library image without a
  manifest for the machine (B4). MC10 on paper, MC11 by a boot. On paper:
  BD7 to BD9. Every public text says the manifest is signed for one
  machine, and none describes an attach without it. ST3 is expected, not
  proven.
- **MU18.** The form in which the restore image holds the system volume:
  the kind of disk image, whether the volume in it is sealed and has its
  snapshot, and whether the image gives content for a data volume. MC2.
- **MU19.** Whether the seal depends on where the blocks of the volume
  lie (BD2). MC12c, and AW7 is planned so that the answer does not matter.
- **MU20.** How strictly Apple's driver checks the space manager and the
  reaper of a container that another writer made (AW2, AW9). MC12c by a
  boot. MC12a (card #1714) found more places where the reference gives a
  layout and no rule, or contradicts itself: the form of the checksum,
  which directory entry key a volume uses, what the root hash and the file
  data hashes cover, the alignment of extended fields, among them. Each is
  a line O1 to O20 of `OPEN` in
  `hv/crates/vmlab-hv-firmware/src/apple/apfs/mod.rs`; the reader takes no
  rule from them and the checker checks nothing there. The four containers
  of the restore image, read on helios by card #1755 (MC2-REPORT.md,
  addendum), settle them: O1 and O8 are confirmed, O7 is corrected
  (`xf_used_data` counts the padded data without the `x_field_t` array),
  and O4 is confirmed for case-insensitive volumes, which use the hashed
  key only (no case-sensitive volume of Apple's was read). The same
  containers broke four statements of the reference, now O21 to O24: a
  sealed parent names its child as an offset from the root's identifier,
  a group's system volume keeps the reserved inode numbers 2 and 3 with
  entries in `ROOT_DIR_PARENT`, the group flag stands without a group, and
  a cryptex volume is sealed with no role. The checker accepts all four.
  MU20 itself, what Apple's driver refuses of a container that another
  writer made, stays for MC12c.
- **MU21.** Whether the installer system of B6a attaches a shared library
  image of its own, which decides whether MS4 measures MU17 at all. MC11.
- **MU22.** Whether a boot needs the volumes of the second container of a
  real disk: the firmware's boot data, the store of the SEP, the hardware
  volume (BD6). MC12d by a boot, with EM4.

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
| MC8 | macos-m1: the coprocessors under Apple's drivers (manual) | MN13 to MN17. MU10, MU11. KX1 for each message. | `asahi:P3` scripts. The serial output shows the SMC and the disk attached. The list of TR parts. | L | MC7 | MC9 |
| MC9 | macos-m1 MS3: the SEP measured (manual) | MN18. EM1 to EM4. No SEP model beyond the mailbox. | `MS3-REPORT.md` with the four measurements and the data of DP2. | S to M | MC7 | MC8 |
| | **DP2** | | | | | |
| MC10 | macos-m1: the disk and the signatures, a paper spike | B3 to B6 from T6 and other public texts: MU14, MU15, MU17 as far as paper goes, the size of the APFS writer of B6b by its parts. No feature code and no Apple file. The result is an addition to this document. | The addition, with its sources. | S | none | any |
| MC11 | macos-m1 MS4: the first user process (manual) | MN19. MU13, MU14, MU17 by a boot. | F1 for the region writer. The pass line of MS4, or the stop with its cause (ST3). `MS4-REPORT.md`. | M | MC8, DP2 | MC12, MC13 |
| MC12 | macos-m1: the disk composer | MN20, by the addition of MC10. MU15. | Tests of the writer against a reader written apart, on made-up volumes. Manual: the kernel mounts the composed root. | XL, about 22 units (*est.*): MC12a to MC12d of the addition of MC10 | MC10, DP2 | MC11, MC13 |
| MC13 | The agent for `aarch64-apple-darwin` | The build target with its signature in `build-agent.sh`, the bundle, the macOS policy for the new architecture. | The cross-build in `ci::check`. The policy tests of `darwin.rs`. | S | none | any |
| MC14 | vmlab: declare, build and refuse a macOS M1 machine | MN22, and the transport of MN21. The mark of A3. | Unit tests of validation, of the mark and of each refusal with made-up files. A test that skips by F3. | M | MC12 | MC13 |
| MC15 | macos-m1 MS5: acceptance (manual) | What the boots still miss. MU16. The instruction budgets of A8. | The checklist F5 to `vmlab exec`. `MS5-REPORT.md`. | M | MC11 to MC14 | MC16 |
| MC16 | macos-m1: the display under Apple's driver, a paper spike | Y2, from the trace of MS5 and T4. Sizes MS6 in cards. Done ahead of MC15 by MD5 (Q29 = O2, card #2759), from the texts and the traces of MC6: the section "MC16" below, which names what only a trace of MS5 settles (YU1 to YU10). | The addition to this document. | S | `asahi:Z26` | MC17 |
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
  **The operator's answer of 2026-12-19, MQ4 = O1** (overseer mail 2001,
  card #2814): the boot stage may remove from the tree in memory a node
  whose device is outside the goal line. Each one is named in a table in
  the code and in the boot log. The file on disk is not changed. Form F-e
  of MC12f (the SEP node without its xART child) may be built this way, if
  xART is outside the goal line, and the table says why. The table is
  `macos_tree::REMOVALS` (E6).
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
  **The operator's answer of 2026-12-19, MQ6 = O1** (overseer mail 2001,
  card #2814): the SEP model keeps its own keys per machine in the machine
  folder, like the swtpm state. So the model may give the "firmware
  accepted" reply and serve keys of its own. The formats of key store
  requests still come from the trace of #2815. A card builds what the open
  texts name, and stops at the first request whose format no open text
  gives.
- **MQ7. If the guest demands a signature for one machine (ST3)?** Nothing
  is built for it. The options then: stop at the stage reached, or the
  operator supplies the identity and the signed files of a Mac the operator
  owns (MD4) as more entries of the manifest. Recommended: decide when MS4
  has measured it.
- **MQ8. May cards read open emulators of Apple SoCs that are forks of
  QEMU, for device facts?** They are GPL, which the device rule of
  `hv/AGENTS.md` allows to read and not to copy.
  Recommended: no, until the operator answers. The design does not depend
  on them.
- **MQ8a. May cards read the SEP driver of `omacom/linux-aurora`
  (`drivers/soc/apple`, GPL-2.0-only OR MIT by its headers) for facts?**
  Q3 of MC12j. **Answered by the operator (2026-12-19, overseer mail
  2046): O1.** It may be read for facts as Asahi Linux is: nothing
  copied (no code, no tables), each fact checked by a boot, the source
  named in the card and here. The guard: before a card uses it, it
  writes down in its worklog and its report what the repository says of
  how its author learned the protocol (notes, traces, commits). Where it
  shows signs of leaked Apple material (Apple source, symbols, internal
  names that no public text has, firmware dumps), the card stops using
  it, logs why, and says so in its result. Card #2837 did not use it.
- **MQ9. When the reference Mac exists (MD4): may traces of macOS on the
  real machine, taken with the tracers of T2, be used?** MD2 names traces
  on our model. A trace of the real machine shows what a real coprocessor
  and the real SEP answer, which is the one source that could move ST1 and
  ST2. Recommended: yes, under the rule of F4.
  **Answered by the operator (2026-12-19): yes.** It is the operator's O1
  to Q1 of MC12f.
- **MQ10. The agent's transport (A5).** Recommended: AT1 if the user's tree
  has the node, else AT2, and no node of our own in the user's tree.
- **MQ11. The m1n1 hypervisor as a tool (L1)?** Recommended: not built
  unless DP1 finds a fault that the loud log cannot place.
  **Answered by the operator (2026-12-19): yes.** It is the operator's O1
  to Q1 of MC12f.
- **MQ-T. Which macOS does the trace of MQ9 and MQ11 run, and where is
  it installed?** **Answered by the operator (2026-12-19): O2.** macOS
  13.7.8 is installed on a new APFS volume of the Mac `m1`, at the same
  Recovery visit as the m1n1 install, from a USB stick made with
  `createinstallmedia` (16 GB or more). The installer is in
  `/Applications` on m1, and it refuses to run on macOS 26.6 itself.
  Apple no longer signs 13.5. The SEP trace of card #2815 runs 13.7.8
  under the m1n1 hypervisor. The steps are in `M1N1-SETUP.md`, "The
  install of macOS 13.7.8 (I)".
- **MQ12. Apple's own virtual Mac as another route.** T3 has a platform
  configuration for it (factory memory, entry 644), and its kernel is built for a
  small set of virtual devices (*from memory*). It is another machine than
  MD1 names, with another kernel file and none of the model of `asahi:`.
  Recommended: stay with MD1. It is named because it is the route that
  remains if DP2 ends in EO4.
- **MQ13. May MC12 read the open implementations of APFS for facts?** The
  Linux driver `linux-apfs-rw` and the tools `apfsprogs` (both GPL-2.0,
  *from memory*, the card checks). T6 gives the layouts of the space
  manager and the reaper with no description (TD2), and these are the
  only second texts for them. Recommended: yes, read and not copied, as
  `asahi:D3` allows for drivers. MC10 did not read them.
- **MQ14. Is a writer made from the "Apple File System Reference"
  acceptable?** Its notice says that the document grants no licence to
  the technology it describes and that it is meant to help developers of
  applications for Apple's products. Its first page of text names "an
  implementation of Apple File System on another platform" among its
  readers (TD1). MC10 cannot judge this. Recommended: the operator
  decides before MC12b starts.
- **MQ13a. Is `NX_CRYPTO_SW` on the composed container a description of
  our machine, or a setting of kind ST5?** Q1 of MC12j (S23, fix
  `4565f8627`). **Answered by the operator (2026-12-19, overseer mail
  2046): O1.** It describes our machine, a container of software
  cryptography with no SEP key store (BD5), and it stays.
- **MQ15. Build the disk composer with ST3 expected on paper (BR3)?** The
  composer is about 22 units, and the boot that measures the ticket of
  B4 comes after about 19 of them. Recommended: file MC12a now, and hold
  MC12b to MC12d until MS4 has reported MU21 and MQ7 is answered.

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
  `hv/docs/plans/phase-macos-m1/DESIGN.md`: no patch for an Apple binary,
  no Apple file in the repo or in CI."

## MC10. The disk and the signatures, on paper (card #1700)

The addition of card MC10 to S6. It is a paper spike: no feature code, and
no Apple file was downloaded, opened or handled. The two documents of T6
are published texts and not files of a restore image. They were read in
the sandbox of the card on 2026-12-07 and are not in the repo. Nothing of
them is copied here: a statement gives the document and its page.

The codes: `TD` is a check of a T6 document, `BD` a result for B3 to B6,
`AW` a part of the APFS writer, `BR` a change that the result asks of the
plan. The texts, short: "the reference" is the "Apple File System
Reference", "the guide" is "Apple Platform Security" of August 2026, "the
old guide" is its edition of May 2022.

### The documents of T6

- **TD1. The "Apple File System Reference" is public** (*measured*).
  Apple's developer site serves it as a PDF without a login: 181 pages,
  dated 2020-06-22, SHA-256 `74c3db58...`. Its last revision added the
  chapter on sealed volumes. Page 7 names its readers, among them the
  author of "an implementation of Apple File System on another platform".
  Its notice on page 181 grants no licence to the technology and says the
  document is meant for developers of applications for Apple's products.
  That is MQ14.
- **TD2. What the reference covers** (*measured*, by chapter). In full:
  objects and their checksum, the container superblock and its
  checkpoints, object maps, the volume superblock with roles and volume
  groups, the records of the file system, data streams, B-trees, sealed
  volumes (9 pages), and software encryption. As layouts with no
  description ("No overview available", 47 times): the space manager (15
  of them in 5 pages), the reaper (7), encryption rolling (9), Fusion (8),
  snapshot metadata (5).
- **TD3. What the reference leaves out.** Hardware encryption: page 135
  says the document describes software encryption only, and that internal
  storage of a device with hardware encryption is used by the kernel
  alone. It is older than macOS 13, so it has no word on the separate
  image of B4. It does not say how a boot loader hands a root hash to the
  driver. It describes the format and not what Apple's driver refuses.
- **TD4. The "Apple Platform Security" guide is public** (*measured*).
  Apple's help site serves it as a PDF without a login: 266 pages, August
  2026, SHA-256 `b52f6882...`. It describes the present systems and not
  13.5. So the edition of May 2022 was read beside it, from the Internet
  Archive (219 pages, SHA-256 `0e5352e4...`). No edition of 2023 was
  found. The guide covers the boot chain of a Mac with Apple silicon
  (pages 30 to 47), the signed system volume (53, 54), the separate images
  of B4 (57), trust caches (69, 70), and the keys of the volumes (86 to
  106). It gives no format and no protocol, and it describes a real Mac
  that runs iBoot. What our stage must do in place of iBoot is an
  inference from it at every point.

Other public texts that this addition uses: T1 at `91f1406`, the pages
"Stock SSD Partition Layout" and "Security". T3, for what the published
kernel does at the root mount: by the rule of T3 the names are in factory
memory, entry 648.

### B3 on paper: the sealed system volume (MU14)

- **BD1. Where the hash is.** Three places.
  - In the volume. A sealed volume has the role of a system volume, a
    hashed file system tree and an integrity object that holds the root
    hash (the reference, pages 150 and 151). SHA-256 is the default (153).
  - In the manifest of the system. The guide (page 42) says the manifest
    of a macOS holds the measurements of the boot objects, and names the
    root hash of the system volume among them.
  - In a file of its own. T1 lists two root hash files, in Apple's
    container, among the boot objects on the Preboot volume of an
    installed Mac. That the restore image carries the same files is *from
    memory* (MU4, MC2).
- **BD2. What the seal covers.** The hash of a tree node is taken over the
  whole node, and a parent holds the hash and the identifier of each child
  (the reference, page 127). File data is hashed in records of the tree
  (156, 157). The tree that maps a file to its blocks is a second tree
  with physical block numbers (154, 155), and the reference does not say
  that the seal covers it. If the identifiers in the hashed tree are
  virtual, a sealed volume can lie at other block addresses and keep its
  seal. The reference does not settle this. It is MU19, and AW7 does not
  depend on it.
- **BD3. Who checks, and when.**
  - The guide, page 54, and the old guide, page 52, in the same words: on
    a Mac with Apple silicon the boot loader verifies the seal before the
    kernel runs. On an Intel Mac with a T2 chip the boot loader hands the
    measurement and the signature to the kernel, and the kernel verifies.
    At run time the driver hashes what it reads and compares it with the
    tree (page 53).
  - T3 agrees for Intel: the published hand-over of a root hash is in the
    Intel boot arguments only. For Apple silicon the published kernel has
    one step: after the root mount it asks the file system of the root to
    authenticate it, and it stops the boot when that fails. What the
    driver compares against is in the driver, which is not published.
  - **The published kernel does not take that step when the root is a RAM
    disk** (T3, *measured*). So a boot on B6a does not ask about the seal.
- **BD4. What this means for our stage.** By RA3 nobody runs the check of
  the boot loader. The template build can make the same comparison itself,
  with the reader of AW7: the root hash in the volume against the payload
  of the root hash file. Size S, inside MC12a. It verifies no signature of
  Apple, as L2a does not. What stays open of MU14 is the second half: how
  Apple's driver gets the value on this chip. Three candidates: it reads
  the file from the Preboot volume, under the folder that the tree names
  for the boot objects (T3 shows that the kernel reads such a path). It
  reads a property that iBoot fills, which MC2 would see among the
  template properties (M9). Or it trusts the volume and the boot loader.
  The first boot from a disk decides (BR2).

### B5 on paper: the keys of the data volume (MU15)

- **BD5. A data volume as Apple's installer makes it needs the SEP.**
  Certain, from three texts.
  - The guide, page 105, and the old guide, pages 91 and 92: every volume
    is made with a volume key. With FileVault off the volume is still
    encrypted, and its key is protected by the hardware key of the Secure
    Enclave alone.
  - The guide, page 92: the kernel never gets the key of the metadata of
    the data volume. The Secure Enclave gives the disk hardware a key for
    one boot. A Mac with Apple silicon has no class without protection.
  - T1, the stock layout: on a real M1 the data volume, and the system
    volume too, show "FileVault: No (Encrypted at rest)".

  So B6b cannot copy such a volume and cannot make one: its key is in a
  SEP. That form is ST4 with no measurement needed.
- **BD6. A data volume without encryption: the format has it, and no text
  says what Apple's driver does with it.**
  - For: the volume superblock has a flag for "not encrypted" (the
    reference, page 62). Software encryption, and so also no encryption,
    is the rule for external storage (135), and a Mac with Apple silicon
    starts macOS from an external disk (T1 "Introduction").
  - Against: the guide's "every volume" and "no class without
    protection". Both describe what Apple's tools make, not what the
    driver accepts.
  - So MU15 is not answered on paper. MC12d answers it by a boot.
  - A variant, named and not planned: the same composed volumes on a USB
    disk, where no hardware encryption is expected. It needs K4 before
    MS5, and the root device is then not the ANS2.
  - A mounted data volume is not a login. The keys of a user's keychain
    and the unlock of an account are services of the SEP (EM4). And a real
    disk has a second container with the firmware's boot data, the store
    of the SEP and a hardware volume (T1). Whether a boot looks for them
    is MU22.

- **BD10. A compressed file on the sealed system volume** (card MC12m,
  *measured* by boots). The composer keeps each compressed file of the
  user's system volume as the image holds it: the inode with its flags,
  the attribute `com.apple.decmpfs`, and the resource fork's stream at
  the blocks the image has it. The file data hashes of that stream are of
  the **decoded** data, in pieces of 16 KiB from the decoded offset 0, the
  last padded with zeros, under the stream's identifier. The reason is
  open XNU's `decmpfs.c` (T3, MD2): decmpfs hands the decoded pages at the
  decoded offset to `VNOP_VERIFY`. With the hashes of the stored bytes
  the boot ended in the driver's hash mismatch for the first 16 KiB of a
  compressed file and a failed verification (MC12m, run n1). With the
  hashes of the decoded data it reaches the stop that the boots with D2
  reach. The checker of MC12a judges the stream so (rule
  `file-data-hash`). This replaces D2 of MC12d, which wrote each
  compressed file as plain data: 9.56 GB more on the system volume and a
  decode at each write of the disk. A compressed file with its data in
  the attribute (kind 9, 17,112 files) has no stream and no hash record:
  the boots met no complaint about one. D3 of MC12e (the dyld cache of
  the OS cryptex as plain data) is used only for a user's image without
  the ticket of the board, where the guest attaches no cryptex (card
  #3100).

### B4 on paper: the image that is signed for one machine (MU17)

- **BD7. What the guide says** (pages 42 and 57).
  - The images are sealed disk images on the Preboot volume. They are
    attached after the kernel has started.
  - Their measurements, their seals and their trust caches are in a
    ticket of their own. The ticket is bound to the one device, and the
    device asks Apple's signing service for it.
  - At start the kernel and its protected layer check that the hash of
    that ticket equals the value that iBoot published from the local boot
    policy (the field `spih`).
  - A signature for one device demands the unique chip number in the
    signed data (page 39).
- **BD8. What T3 adds** (*measured*, memory entry 648). The published
  kernel of 13.5 has kinds of trust cache for these images. Their comments
  call each one personalized, with a nonce that the ticket carries, and
  say of one that macOS needs it to load the shared library cache. Kinds
  with a signature for all devices exist too, for other uses.
- **BD9. The conclusion, and its limits.**
  - Every public text says the ticket is signed for one machine. None
    describes an attach without a ticket, or with a ticket for all
    machines. The model's identity is its own (V3d), so no ticket for it
    exists. On paper the installed system stops at ST3.
  - It is expected and not proven. The text on `spih` came into the guide
    in its revision of May 2024, and the old guide does not have it. That
    the kernel of 13.5 makes this check is an inference, which BD8
    supports: the kinds are in its source. What the kernel does when the
    ticket is absent, a stop or a boot without the image, is in no text.
    Without the shared library cache no program starts (*from memory*).
  - One part our stage can do honestly: publish the hash of the ticket
    that is on the disk, as iBoot does. That is a measurement and turns no
    check off. It does not make a ticket.
  - The guide names fields of the boot policy that lower what the boot
    chain demands. They are settings of the kind ST5 speaks of. This
    addition proposes none.
  - The options at ST3 stay those of MQ7. With the ticket of a Mac that
    the operator owns, the model would have to carry that Mac's chip
    number, and the nonce of BD8 may be held by the SEP. That is not
    designed.

- **BD9a. Corrected by cards #3092 and #3100.** A ticket for all machines
  of a board exists: the 13.5 restore image has one for each board, and it
  covers the OS and the App cryptex. A Mac takes it in Reduced Security. The
  operator allowed that setting, with the hash of the ticket on the disk
  (V3af), so MQ7 is not needed for the cryptexes. BD7 and BD9 describe Full
  Security.
  The loader also asks for the second copy of the OS image that an install
  has, `os.clone.dmg`, attached at `Cryptexes/Incoming/OS`. Without it the
  loader ends with an error and dyld takes no cache from the OS cryptex
  (G642).

### B6 on paper: the routes

- **B6a, the RAM disk.** The published kernel makes a root device from a
  region that the memory map names, when the command line asks for it
  (T3, memory 648). That fits L2d. Two limits: it does not measure the
  seal (BD3), and whether the installer system attaches a shared library
  image of its own is MU21. So MS4 on B6a proves the static trust cache
  and the first process, and may prove nothing of B3 and B4.
- **B6b, the composed disk.** Sized below. Its data volume cannot have the
  installer's form (BD5).
- **B6c, Apple's installer.** The guide, page 56: an install always asks
  Apple's server, which signs the measurements with the chip number. ST3
  by construction, as B6 said. Still not planned.
- **A fourth route was looked at and is not possible:** let the installer
  system format the disk inside the guest. It runs only what its image
  holds, and a program of ours in it is a change of an Apple file (RA1).

### The APFS writer of B6b, by its parts

S is 1 unit, M is 2.5, L is 6 (*est.* for each). "Text" is what the
reference gives for the part (TD2).

| Code | Part | Text | Size |
|---|---|---|---|
| AW1 | The GPT, the container superblock with its copy at block 0, the checkpoint areas and maps, the object checksum | Full (18 pages) | S |
| AW2 | The space manager: the bitmaps, the chunk tables, the internal pool, the free queues | Layouts only | M |
| AW3 | The object maps of the container and of each volume | Full | S |
| AW4 | The B-tree writer: fixed and variable records, several levels, the info block. Every other part uses it | Full (13 pages) | M |
| AW5 | The volume superblock: roles, the volume group of system and data, the feature flags | Full | S |
| AW6 | The records of a writable volume: inodes, directory entries with their name hash (Unicode normalisation and case folding), attributes, data streams, extents and the extent reference tree | Full (about 45 pages) | L, counted as 4 |
| AW7 | The reader, and the sealed system volume in place. The reader walks the user's container to find the blocks of the system volume. The writer puts them at the same block addresses and builds its own space manager and object map around them, so that MU19 does not matter | Full for the reader | M |
| AW8 | The snapshot that the system boots from (the guide, page 101), if the image does not bring it (MU18) | Partly, 5 layouts with no description | S to M, 1.5 |
| AW9 | The reaper and the other objects that a valid checkpoint must hold, empty | Layouts only | S |
| AW10 | Encryption | Not built. A volume is written without encryption or not at all (BD5, BD6) | none |
| AW11 | The content: the Preboot volume with the boot objects as the image holds them (RA1), the data volume with the folders that the system volume links to, the agent with its launch description, an empty VM volume | Format full. What a first boot expects is in no text (B6b) | M |
| AW12 | Proof: the reader written apart from the writer, a checker of every invariant the reference states, made-up volumes, a fuzz target for the reader, which parses a file from outside | | M |

Sum: about 22 units (*est.*), which is XL, a phase of its own. The widest
parts are AW6 and AW11. The risk is not in the sizes: it is in AW2 and
AW9, where the reference has layouts and no rules (MU20, MQ13), and in
what Apple's driver refuses of a container that Apple's code did not make
(TD3).

The cards of MC12, for the lead to file:

| Card | Parts | Proof | Size |
|---|---|---|---|
| MC12a | The reader and the checker (AW7 reader, AW12), the comparison of BD4 | The checker on made-up containers that the test builds by hand. Fuzz. | about 5 |
| MC12b | The container writer (AW1 to AW5, AW9) | Reader and checker accept what the writer makes. No file content yet. | about 8.5 |
| MC12c | The sealed volume in place, the snapshot, the Preboot volume (AW7, AW8, the file records of AW6) (manual) | The first boot from a composed disk: MU14, MU17, MU19, MU20. | about 5 |
| MC12d | The data volume and its content (the rest of AW6, AW11) (manual) | MU15, MU22. The kernel mounts the composed root with its data volume. | about 3.5 |

MC12b is split in two cards. MC12b1 (card #2166) built AW1 and AW3 to
AW5 in `hv/crates/vmlab-hv-firmware/src/apple/apfs/write/`: the GPT, the
container superblock and its copy at block zero, one checkpoint, the object
maps, the B-tree writer of one or several levels, and the volume
superblock with roles and the volume group of a system and a data volume.
The space manager and the reaper are placeholders there: each an ephemeral
object with its header (and, in the space manager, `sm_block_size` and the
main free queue's node limit that `nx_ephemeral_info` repeats). The checker
accepts them because it checks those headers only (O2, O3); Apple's driver
is expected to refuse them (MU20). MC12b2 writes them (AW2, AW9). The
places where the reference gives a field and no value for the writer are
O25 to O29 of `OPEN`. No open implementation was read for MC12b1.

MC12b2 (card #2167) wrote them, in `write/spaceman.rs`, with the
layouts and the facts in `apfs/spaceman.rs` and the checks in
`check/space.rs`. By MQ13 the rules come from apfsprogs (`mkapfs`,
`apfsck`, `lib/parameters.c`, `include/apfs/raw.h`), read for facts and
not copied; each fact is a line S1 to S18 of `spaceman::FACTS`, and each
new rule of the checker names its facts. The writer makes a space manager
of one device without SM_FLAG_VERSIONED, the internal pool and its ring
of 16 bitmap copies after the checkpoint areas, a bitmap for each chunk
that holds a block in use and the chunk-info blocks (and, past one CAB's
worth, the CIB address blocks) in the pool, empty free queues for the
pool and the main device, and an empty reaper. Blocks that a caller's
file extents name are skipped and marked in use. The checker now finds
every block in use (O35) and refuses a block in use that the bitmap marks
free, a free count that does not match the bitmaps, and, where it reaches
every user, a block marked in use that nothing uses. The proof is a
container of eight volumes, a full one (1 MiB, no free block) and a
nearly empty one (10 TiB, CIB address blocks), each accepted with its
free counts matching, and 30 broken forms refused by name. What no text
gives is O30 to O36 of `OPEN`; what Apple's driver asks of these
structures stays MU20, for MC12c by a boot.

The writer part of AW6 is split in two. MC12c-w1 (card #2176) wrote its
first half in `write/files.rs`: the inodes of directories and empty
files, their directory entries with the name hash, the sibling links and
sibling maps of hard links, and the directory stats of a directory that
keeps them, with the root and the private directory named `root` and
`private-dir` in ROOT_DIR_PARENT. By MQ13 the rules come from apfsprogs
(b9c4cb4) and linux-apfs-rw (756ccb7), read for facts and not copied. A
volume's directory entry keys are hashed when it is case-insensitive or
normalization-insensitive and plain otherwise (O4), and the reader, the
checker and the writer key the form and the order on that, not on the
length of a key (N4 of #2166). The name hash is U1 to U4 of
`apfs/unicode::FACTS`: NFD, and full case folding on a case-insensitive
volume, from the tables of Unicode 9.0 (`hv/scripts/apfs-unicode-tables.py`),
the null character not hashed. The reference's steps on page 79 hash
it, and the hash of MC12a did; apfsck does not, and apfsck reads Apple's
volumes. A normaliser of apfsprogs, run on helios, gives the same result
for every code point below U+100000 in both modes, but for 57 Greek
letters on which apfsprogs does not end when it folds (U3): the writer
refuses those names on a case-insensitive volume and the checker does not
judge their hash. The checker has nine new rules (`dir-entry-form`,
`name-length`, `name-unique`, `dir-links`, `primary-link`,
`sibling-link`, `sibling-map`, `dir-stats`, and `name-hash` on every
hashed key). The proof is a tree with combining marks, case variants and
long names, written on a volume of plain keys, one of hashed keys and one
that folds case, accepted and read back record for record, and each
broken form refused by its rule. The places with a layout and no rule are
O37 to O40 of `OPEN`. Data streams, extents, extended attributes and the
extent reference tree are the second half.

MC12c-w2 (card #2177) wrote the second half. `files::layout` gives the
records of a tree and the data streams of its files and of the extended
attributes that do not stay embedded; `write/volume.rs` places each
stream in blocks of the allocator, so the space manager of MC12b2 marks
them in use and the volume counts them, writes the data there and its
file extents from logical address zero, each at most the file's
`extent_blocks`, and derives the extent reference tree from every file
extent, its own or a caller's: one physical extent of kind
APFS_KIND_NEW for each physically contiguous run of one stream, owned by
the stream and referenced once. By MQ13 the rules come from apfsprogs
(b9c4cb4: `apfsck` `extents.c`, `xattr.c`, `inode.c`, `key.c`) and
linux-apfs-rw (756ccb7: `inode.c`, `xattr.c`, `extents.c`), read for
facts and not copied, each named where it is used: a file's stream is
named by its inode number and has a dstream-id record of reference count
1, an attribute's stream takes the next identifier and has no such
record, INO_EXT_TYPE_DSTREAM is flagged XF_SYSTEM_FIELD, an attribute
name is at most 256 bytes with its null character, and a physical
extent's reference count counts the streams whose extents lie in it. The
reader reads an attribute embedded or from its stream
(`Volume::xattrs`) and the extent reference tree (`Volume::phys_extents`).
The checker has four new rules (`dstream-id`, `file-extents`,
`phys-extent`, `extent-refs`) and wider `xattr` and `dstream` rules. The
proof is a tree of files of no data, of one byte, of one block, of eleven
blocks in four extents, of 300 KiB, a hard link and directory stats over
files with data, and attributes embedded, empty, at
XATTR_MAX_EMBEDDED_SIZE and in streams, on each kind of volume, accepted
and read back byte for byte; each broken form is refused by its rule. The
made-up container of MC12a now holds the dstream-id record and the extent
reference tree of its Preboot file. The places with a layout and no rule
are O45 to O51 of `OPEN`. The writer makes no clone, no sparse file and
none of the attributes apfsck gives a meaning (O47). What Apple's driver
asks of all this stays MU20, for MC12c by a boot.

MC12c-w3 (card #2178) wrote AW8, the snapshot, in `write/volume.rs`
(`VolumeSpec::snapshot`), with the layouts, the reader and the facts in
`apfs/snapshot.rs` and the checks in `check/snapshot.rs`. The reference
gives the snapshot metadata as layouts (pages 117 to 121) and says one
rule, that a snapshot takes the volume's extent-reference tree and the
volume a new empty one (page 55). By MQ13 the other rules come from
apfsprogs (`apfsck/snapshot.c`, `key.c`, `super.c`, `btree.c`) and
linux-apfs-rw (`snapshot.c`), read for facts and not copied; each fact is a
line N1 to N8 of `snapshot::FACTS`, and each new rule of the checker
(`snap-meta-tree`, `snap-metadata`, `snap-name`, `snap-superblock`,
`snap-extentref`, `snap-count`, `omap-snapshot`) names its facts. A volume
with a snapshot has it in the writer's one transaction: its metadata and
name records, a physical copy of the volume superblock, the
extent-reference tree the volume had, and a record in the snapshot tree of
the volume's object map. The reader opens a volume as of a snapshot, its
virtual objects looked up as of the snapshot's transaction. The proof is a
system and data group with one snapshot and with none, accepted with every
block in use reached, a file that reads the same through the snapshot, and
37 broken forms refused by name. What no text gives is O41 to O44 of
`OPEN`. Whether the system volume of a real image brings its own snapshot
(MU18), and whether Apple's driver boots from one that this writer makes
(MU20), stay for MC12c with the image and a boot.

MC12d-w (card #2181) wrote the parts of AW11 that need no Apple file, in
`write/content.rs`. The data volume of the group gets every target of
the system volume's firmlinks as a directory, with the directories above
it; the composer reads that list at build time from
`usr/share/firmlinks` of the user's system volume (one `system
path<TAB>data path` a line, *from memory*: no text of T6 or the guide
gives it, and neither open implementation reads it), and the tests use a
made-up list. The agent of MC13 and its launch description go where the
Intel installer puts them (`/Library/vmlab/vmlab-agent`,
`/Library/LaunchDaemons/dev.vmlab.agent.plist`, the same text byte for
byte, which a test compares with `macos-install.sh`), on the data volume
under the firmlink that covers each path; a list with none is refused.
The VM volume is empty. What a first boot expects of a data volume no
installer filled stays open: each choice made is a line FB1 to FB6 of
`content::FIRST_BOOT`. The proof is a container of a made-up system
volume, the composed data volume and the VM volume, accepted with every
block in use reached, the list read back from the system volume and the
agent and its description read back byte for byte. The Preboot volume
with the boot objects (RA1) needs the user's image and is not written.

MC12d-w2 (card #2214) wrote the Preboot volume, in `write/content.rs`
(`preboot_volume`). It takes the boot objects as a list at build time:
each a path on the volume and the name of the file of the user's image it
is, which the composer reads through a reader the caller gives and writes
unchanged (RA1); an object the image lacks is refused by its name, every
missing one in one refusal. The volume has APFS_VOL_ROLE_PREBOOT and no
volume group, since a group is one system and one data volume (page 59);
its place for the group is a directory named by the group's UUID. Where
the objects go and which a first boot needs is in no text (B6b): each
choice is a line FB7 to FB10 of `content::FIRST_BOOT`, *from memory* and
open until a boot answers MU17. The objects of the restore image go under
`restore/` at their paths in the image, and the personalised `boot/`
tree and the `.img4` files signed for one machine are not written (ST3).
The composer's list is the four files of MC14's boot set. No open
implementation was read for this card. The reader read an extent of
more than `MAX_OBJECT` bytes as one piece and refused a kernel file of
24 MiB; it now reads such an extent in pieces. The proof is a container
of a made-up system volume, the data volume, the Preboot volume and the
VM volume, accepted with every block in use reached, each made-up boot
object (the restore image's four names, of their sizes' classes) read
back byte for byte at its path, and a list whose objects the image lacks
refused naming them. With it the seal step of a macOS build keeps the
four boot files of MC14 beside the disk (F4 of the review of #2179): it
copies them into the staging directory, and the store refuses a macOS
version whose staging lacks one, by its name. The composer's table in
`src/template/macos.rs` marks AW11 built.

MC12c-w4 (card #2213) wrote the writer part of AW7, in `write/inplace.rs`.
`inplace::find` takes every block of the user's system volume from the
reader's walk of that one volume, the same walk by which the checker counts
blocks in use (`check::volume_blocks`, S8, O35): the superblock, the object
map and every block its entries name, the physical trees, the file data
of the file-system tree and the file extent tree, the snapshots. A volume
whose blocks the walk does not all reach, or that breaks a rule, is
refused. `inplace::compose` writes the new container around those blocks:
they stay at the same addresses with the same bytes, read from the source
when the container is written (`Composed::write_to`), and no kept block is
changed, so MU19 does not matter and nothing of the seal is read or made.
The space manager marks them in use, the ring and the internal pool go
after the checkpoint areas or past the kept blocks there, the container's
object map names the volume by its own identifier at its own block, and
the volume keeps its index in `nx_fs_oid`. A kept block in block zero, in
a checkpoint area, under a caller's file extent or past the container's
end is refused by the name `in-place`. The writer's identifiers start at
the source's `nx_next_oid`, and the checkpoint is of the source
checkpoint's transaction (O52). The data volume of #2181 joins the system
volume's group only by the group the kept superblock names (O53). The
proof is the made-up sealed container of MC12a (the writer of MC12b makes
no sealed volume) composed with the data volume and the VM volume beside
its system volume, and with its Preboot volume kept at index 1: accepted
with every block in use reached, every kept block the same at the same
address, the sealed file and the root hash read back, the agent read back
from the data volume; and each overlap refused by name. Whether Apple's
driver boots such a container (MU19 by a boot, MU20) stays for MC12c.

MC12c-c (card #2218) wrote the composer of MN20, in `write/disk.rs`: one
call from the user's container, its firmlinks (given, or read from the
system volume, FB1), the boot objects of the Preboot volume, the agent of
MC13 and the disk's size to the whole disk: a GPT of 4096-byte sectors
with one APFS partition the container fills, the system volume kept in
place (AW7) with this writer's space manager, object maps and reaper
around it, the data volume, the Preboot volume and the empty VM volume.
`disk::user_container` finds the user's container in a raw container or
in a GPT disk with one APFS partition, the form of the restore image's
`OS` image inside its UDIF wrapping (MU18); a UDIF image is refused by
name, since no part of vmlab reads one. The build of MC14 calls it: the
Preboot volume's list is the four files of the boot set
(`macos::boot_objects`, FB9, N1 of #2214), read from the files the build
took out of the image, the composed raw disk is sealed as the template's
disk with the boot set beside it (F4), and the `COMPOSER` table marks AW6,
AW7, AW8, AW11 and MN20 built, so no built part is refused (N2 of #2214).
The real restore image's build stops at the UDIF refusal, after the boot
set. The choices with no text behind them are FB11 to FB13 of
`content::FIRST_BOOT`: the system volume is kept as the image holds it,
not sealed and with no snapshot added, since either changes a kept block
(MU14, MU19, AW8); a system volume in no group leaves the data volume in
none (O53) and names the Preboot directory by a group of the composer's
own (MU17); the volumes' names and order and the one partition with no
second container (MU22). Card MC12i (#2825, stop S22) reversed the group
choice: the composer puts the system and the data volume into one group,
named by the system volume's identifier where the user's volume names
none (FB12, MC12i of `MC6-REPORT.md`). No open implementation was read for this card.
The proof is a disk composed from a made-up `OS` image (a GPT disk of a
lone, unsealed system volume with its firmlink list) and from the sealed
made-up container of MC12a in a group, each accepted by the checker with
every block in use reached, every kept block the same at its address, and
the system file, the firmlink targets, the agent and its description, the
four boot objects and the empty VM volume read back; and the MC14 build of
a made-up machine, from a made-up restore image with a stored and with a
deflated `OS` member, through the composer to a disk the checker accepts,
with the four boot files on the Preboot volume and beside the disk.

MC12-u (card #2223) wrote the reader of UDIF disk images, in
`hv/crates/vmlab-hv-firmware/src/apple/udif.rs`, and `disk::user_container`
takes the GPT disk inside a UDIF image through it, so the real build no
longer stops at a UDIF refusal. Apple publishes no text of UDIF: the
layout of the trailer (`koly`), the XML property list with its `blkx`
tables, the block tables (`mish`) and the chunk kinds are the facts F1 to
F7 of `udif::FACTS`, *from memory* of public descriptions; no open
implementation was read. The reader reads zero fill, raw, ignored, zlib and
LZFSE chunks (the decoder of MC3), refuses ADC, bzip2 and LZMA by name and
any other kind by number, and decodes a chunk only when a read reaches it,
keeping at most 64 MiB of decoded chunks, so the 7 GB image is never in
memory. Every length and offset is checked: the trailer, the property list
and the data fork inside the file, the chunks of each table one after
another from its first sector, the tables covering the disk once with no
gap, a raw chunk's length its sectors', every chunk's bytes inside the data
fork, a compressed chunk at most 32 MiB and decoding to exactly its
sectors. The fuzz target `apple_udif` (T17 of
`docs/reviews/fuzz-coverage.md`) runs `udif::fuzzing::one`, which the tests
also run for a fixed number of iterations. The real image settled what the
descriptions left open: a chunk's first sector counts from its table's, its
offset from the data fork's start plus the table's data offset (0 on all
seven tables).

The real `OS` member, read on helios (F5, MD9): a UDIF image of version 4,
one segment, its data fork at 0 and a property list of 501,228 bytes; a
disk of 19,050,563 sectors in seven tables (the MBR, the primary GPT header
and table, the EFI system partition of 409,600 sectors in 200 chunks, the
`Apple_APFS` partition of 18,640,896 sectors in 8,079 chunks, the backup
table and header); 8,113 LZFSE chunks, 167 raw and 4 ignored, no zlib and
no zero fill. The next refusal was the firmlink list: `usr/share/firmlinks`
of the system volume is compressed (decmpfs, FB1). It is of kind 8, LZVN in
the resource fork, one chunk that decodes to 680 bytes with 44 bytes after
its end opcode. The composer now reads a compressed file of kinds 1, 3, 7,
8, 11 and 12 (FB14 of `content::FIRST_BOOT`, *from memory* of public
descriptions of decmpfs), and the LZVN decoder of MC3 reads a bare stream
(`lzfse::lzvn`). With that, the build's steps up to the seal ran on the
user's restore image (the test
`the_users_restore_image_composes_a_disk_the_checker_accepts`, run in
release on request with `VMLAB_MACOS_COMPOSE_WORK`): the boot set taken
out, the disk of 21,474,836,480 bytes (9,172,525,056 bytes allocated)
composed in 77 seconds, and the checker of MC12a accepted its container
with no violation and no note. Its volumes are `Macintosh HD` (system),
`Macintosh HD - Data` (data), `Preboot` and `VM`. The agent was a made-up
file, since helios holds no agent built for `aarch64-apple-darwin`. The
image, the boot set and the composed disk stay in the ignored work folder
`b2223` on helios (F4); nothing was booted. F3 of the review of #2218 is a
test that runs `run_build` through `seal_base` on a made-up restore image
whose `OS` member is a made-up UDIF image of a made-up GPT disk with one
APFS partition (`template::build`,
`a_macos_build_runs_through_the_seal_on_made_up_inputs`).

### What the result asks of the plan

- **BR1. MS4 does not measure what MR1 hoped.** A RAM disk root is not
  asked for its seal (BD3), and perhaps not for a ticket (MU21). MC11
  stays as it is and reports MU21. MU14 and MU17 by a boot move to MC12c.
- **BR2. One cheap boot before MC12b.** If the restore image holds the
  system volume as an APFS container in a form that needs no writer
  (MU18), that container behind a GPT of ours is a disk. The kernel can
  take its root from it, and the step of BD3 runs. It measures MU14, and
  it shows what the boot looks for next. It is one S card after MC12a and
  writes no APFS structure. It does not measure MU17: the ticket and its
  images are on a Preboot volume, which needs the writer.
- **BR3. The 22 units are a decision for the operator, with BD9 known.**
  MU17 is measured after MC12a to MC12c, about 19 of the 22 units, unless
  MU21 says yes and MS4 measures it first. On paper the answer is ST3.
  Recommended: file MC12a now, since the reader serves BR2 and the
  comparison of BD4. Hold MC12b to MC12d until MS4 has reported MU21 and
  the operator has answered MQ7, MQ14 and MQ15.

## MC16. The display coprocessor under Apple's driver, on paper (card #2759)

The addition of card MC16 to S7 (Y2). It is a paper spike: no model code,
and no Apple file was opened. The design planned it after MC15, from the
trace of MS5. The operator's answer Q29 = O2 (MD5) moved it forward, so it
works from the open texts and from the traces of MC6, and it names what
only a trace of the booted kernel can settle (YU1 to YU10).

The codes: `YD` is a finding, `YA` a step of the start, `YC` a card of
MS6, `YU` an unknown, `YR` a change that the result asks of the plan.
`YA`, `YC`, `YU` and `YR` are local to this section: the section "MC17"
uses the same codes for other things.

### What was read

- **T2, m1n1 v1.9.9**, the Python client (MIT): `proxyclient/m1n1/fw/dcp/`
  (`ipc.py` 1,070 lines, `manager.py` 319, `dcpep.py` 167),
  `proxyclient/hv/trace_dcp.py` (1,439) and
  `proxyclient/experiments/dcp.py` (355). `asahi:Z19` read the C side of
  m1n1 and not these. Their default version is 13.5 (*measured*: the
  version key of `constructutils.py`).
- **T4, `asahi:W5` at `asahi-7.3.4-2`:** `iomfb_v13_3.c` and
  `iomfb_template.c` again, this time for the callbacks that the driver
  answers and the model never makes (`asahi:I8`).
- **T1 at `91f1406`:** "Display Controllers", the one page on the DCP. It
  gives the routing and the mode limits and nothing of the protocol.
- **`asahi:` I1 to I14** and the model: `apple/iomfb.rs`, `afk.rs`,
  `afk/disp0.rs`, `rtkit.rs` of `vmlab-hv-devices`.
- **The traces of MC6** as `MC6-REPORT.md` holds them (the scratch runs of
  "MC6u"), and the inventory of `MC2-REPORT.md`.
- **The tree of the J293** (the Mac `m1`, running macOS over ssh): the
  nodes `dcp`, `disp0`, `dart-dcp`, `dart-disp0` and the four of the
  second display, by property names. That tree is the one of the Mac's
  current system firmware and of a board with a panel. The user's J274
  tree of 13.5 can differ in both. MC2's inventory on helios is the
  authority for the J274, and YC6 checks the names there first.

No other text was needed. Nothing is copied: a call is named by its tag
and by the name T2 gives it.

### The findings

- **YD1. Every text has one side of the conversation, and none has
  Apple's driver.** T4 and T2's `manager.py` are two clients that satisfy
  a real firmware. T2's `ipc.py` is a table: the name, the tag at 13.5
  and the argument layout of 53 calls and 74 callbacks (*measured*, by
  loading the module), in the seven objects of the firmware that own
  them (`UPPipeAP_H13P`, `UnifiedPipeline2`, `UPPipe2`,
  `IOMobileFramebufferAP`, `ServiceRelay`, `PropRelay`, `MemDescRelay`).
  T2's tracer was written to record Apple's driver against the real
  firmware, and the text holds its tables and no record. So what Apple's
  driver sends, and in which order, is in no text (Y2 said so, and it
  holds after the reading). What the texts give is the full vocabulary,
  and what a real firmware asks of a client.
- **YD2. The endpoints.** T2's tracer names 15 application endpoints of a
  DCP: `0x20` system, `0x21` test, `0x22` dcpexpert, `0x23` disp0,
  `0x24` dpavctrl, `0x25` dcpav-power, `0x26` dpsac, `0x27` dpdev, `0x28`
  dpavserv, `0x29` av, `0x2a` dptxport, `0x2b` hdcp, `0x2c`
  cb-ap-to-dcp-service, `0x2d` remotealloc, `0x37` iomfb. All but `0x37`
  are EPIC services on AFK. Linux starts three on a J274 (`asahi:I4`) and
  m1n1 a fourth (`asahi:I12`). The model serves these four: `0x20`,
  `0x23`, `0x28`, `0x37`. Which of the 15 Apple's driver starts, and
  whether it goes on when one is not announced, is YU1.
- **YD3. The calls.** Of T2's 53 calls the model has a handler for 23,
  and all 23 are in T2's table under the same tag. The other 30 have a
  name and a layout in T2 and no meaning in T4. The model answers a call
  outside its table with zeros and a warning. For most of the 30 that is
  an answer a driver can live with (the debug calls `A446`, `A458`,
  `A459`, the test call `A102`). For the getters it is a wrong fact:
  `A442` display_width, `A443` display_height, `A444` get_display_size,
  `A414` get_display_area, `A413` get_digital_out_state, `A353`
  get_system_type, `A473` isKeepOnScreen, `A037` get_dfb_info and `A038`
  get_dfb_compression_info would say that the display has no size and no
  default framebuffer. T2's experiment, a client that drives a real
  firmware to a picture, uses seven calls that Linux does not: `A034`
  update_notify_clients_dcp, `A473`, `A419` get_gamma_table, `A423`
  set_contrast, `A427` setBrightnessCorrection, `A442` and `A443`. It
  also checks return codes: `A419` answers 2, and `A410`
  set_display_device answers 2 for a panel and 0 for an external
  display.
- **YD4. The callbacks: `asahi:I8` turned around.** Linux has a handler
  for 64 of the 74 callbacks at 13.5 (*measured*, the 13.5 table of T4)
  and answers most with a fixed value. The model makes 5. Under Linux
  that is free, because Linux waits for none of the others. Apple's
  driver is the half that the firmware was written with, so each callback
  the model omits is a step that Apple's driver may wait for. By what the
  names say, in groups:
  - **a. The services.** `D108` to `D113` create the provider, product,
    PMU, framebuffer, backlight and NVRAM services, and `D100`, `D206`,
    `D207` match the PMU and backlight services, which the AP answers
    with `A131` and `A132` (the model has both). By its name `D111` is
    the firmware telling the AP to create the framebuffer service, the
    object that a window server opens. A firmware that never sends it may
    leave Apple's driver with no display object at all. This is the most
    likely first stop, and it is an inference from names (YU2).
  - **b. The boot and the power.** `D000` did_boot_signal, `D001`
    did_power_on_signal, `D002` will_power_off_signal, `D120`
    start_hardware_boot (the model makes it), `D121` is_dark_boot, `D122`
    is_waking_from_hibernate, `D574` powerUpDART, `D577`
    powerstate_notify.
  - **c. What the firmware publishes.** Properties of the framebuffer
    object (`D552`, `D561`, `D563`, `D565`, `D567`, and `D102`, `D104`,
    `D107`), properties of a service named by a four-character code
    (`D413` to `D415`, `D404`, `D406`), `D300` pr_publish, and the mode
    dictionaries `D126` to `D128` (the model makes these three). A client
    can depend on such a property: T2's experiment repeats its mode set
    until the property that carries the timing mode, published by
    callback, equals the mode it asked for. The model publishes nothing
    after a mode set.
  - **d. What the firmware asks for.** `D124` read_edt_data (a key of the
    tree), `D400` get_property, `D401` sr_get_uint_prop, `D408`
    sr_getClockFrequency, `D575` get_dot_pitch, `D209`
    get_calendar_time_ms, `D101`, `D114` get_tiling_state, and the
    bandwidth: `D3` rt_bandwidth_setup_ap, `D129` allocate_bandwidth,
    `D6` set_frame_sync_props. T4 notes that the firmware of the T8103
    crashes at the mode set when one field of the answer to `D3` is not
    set. That is the firmware's need. A Rust DCP needs no answer, so
    asking is only worth it if Apple's driver keeps state from having
    been asked (YU3).
  - **e. The memory.** `D451` allocate_buffer, `D452` map_physical,
    `D453` to `D456`, `D201` and `D202` (a mapping in stream 4 of
    `disp0_dart`), `D411` sr_mapDeviceMemoryWithIndex (a `reg` range of
    `disp0`, which the 13.5 client also maps for the DCP's DART). As d.
  - **f. The end of a swap.** `D589` (the model makes it), `D591`
    swap_complete_intent_gated, `D581` swap_complete_head_of_line, `D592`
    abort_swap_ap_gated, `D598` find_swap_function_gated, and the idle
    fence `D578`, `D579`, `D116`. Linux needs `D589` alone. Which ones
    Apple's swap path waits for is YU7.
  - **g. The default framebuffer.** `D582` create_default_fb_surface,
    `D584`, `D588`, `D596` isDFBAllocated, `D597` preserveContents,
    `D594` setSystemConsoleMode, with the calls `A445`, `A037`, `A038`
    and `A470` update_dfb. This is by its names the path on which the
    kernel's console stays on the screen after the driver has taken the
    display, before any window server (YU8).
  - **h. Hotplug.** `D576`, which at 13.5 carries a block of 0x4c bytes
    that no text describes. The model does not send it: Linux counts the
    display connected from the modes. Apple's driver for a display that
    is not a panel may need it (YU7).
- **YD5. Surfaces from the GPU are compressed.** T2's experiment holds a
  second surface description beside the plain one: two planes, tiled,
  with compression records, in a format outside the six of `asahi:I7`.
  The swap layout of 13.5 has the fields for it (`asahi:I3`). The window
  server's surfaces come from the GPU, so the formats it submits are a
  matter of MS7 and MC17, not of MS6 (YU9). MS6 therefore needs a pass
  line that needs no GPU: YR3.
- **YD6. The tree asks before any message does.** On the J293 the node
  `dcp` has 22 properties: a `reg` of two ranges, four interrupts,
  `iommu-parent`, `power-gates`, `clock-gates`, `hdcp-parent`,
  `hdcp-channels`, `audio`, `iop-version`, `truncate-dvas`, and one
  child, `iop-dcp-nub`. `disp0` has a `reg` of seven ranges, nine
  interrupts, two cells of `iommu-parent`, and four references to
  functions of other nodes: `function-bw_req_interrupt0`,
  `function-pmu_ram_access`, `function-mcc_dataset` and
  `function-pcc_update`. So Apple's display driver calls into the
  drivers of other devices, by name (YU10). Its panel properties
  (`dot-pitch`, `display-timing-info`, `display-default-color`,
  `max-scaling-ratio` and five more) are what group d would read on a
  board with a panel. `dart-disp0` names two streams with a table each
  (`l2-tt-0`, `l2-tt-4`, `pt-region-0`, `pt-region-4`) and the flags
  `never-lock`, `ignore-inconsistent-hw-locks`, `allow-pte-remap` and
  `real-time`. `dart-dcp` names one (`l2-tt-0`, `pt-region-0`) and
  `remap`. The scratch runs of MC6u stop exactly here: the DART's driver
  panics on its lock validation for `dart-disp0`, and for `dart-dispext0`
  in the second run. So the first thing the kernel of 13.5 asks of the
  display is the state in which iBoot leaves these DARTs, which
  `asahi:I9` and `asahi:I10` built for m1n1 and Linux and no Apple driver
  has read yet.
- **YD7. There is a second display coprocessor.** `dcpext` with
  `dispext0`, `dart-dcpext` and `dart-dispext0`. On the M1 it serves the
  USB-C ports (T1), and `dcp` serves the HDMI port of the J274. The model
  has no `dcpext`: MC2 counts `dispext0,t8103` under "Nothing". Apple's
  driver will start it as it starts `dcp`. It needs an RTKit that boots
  and a display that is not connected.
- **YD8. What the model answers already.** The ASC and RTKit of
  `asahi:Z24`. IOMFB's transport, the six contexts and the nesting
  (`asahi:I5`). The boot of `asahi:I6` step 1, with the six nested calls
  answered in any order. The mode dictionaries. `A411` with 0, an
  external display, which is right for a J274. The mode set, the swap
  with four plain surfaces in six formats, `D589` at the blank, the
  power calls, the colour matrix. AFK with the system service, the EDID
  on `0x28` and `disp0-service` on `0x23`. The snapshot of all of it.
  None of it has met Apple's driver: the fill table of the macOS path
  says at V3l that no display coprocessor runs there yet, and RTKit
  under Apple's client (K1, MN14) is measured on other coprocessors
  only.

### The start, in order (*est.*, HM2 decides)

What a model must answer for a first picture. "Has" is built, "new" is a
card below, "?" is an unknown.

| Code | Step | State |
|---|---|---|
| YA1 | The four display DARTs pass the checks of Apple's DART driver, with the tables and the lock state of iBoot (YD6) | new: YC6. The boots of MC6 are at this step today |
| YA2 | The power and clock gates of `dcp`, `disp0` and the second pair, through the power manager's tables (H3), and the `function-*` providers of `disp0` | the gates by H3, ? for the providers (YU10) |
| YA3 | The ASC starts and RTKit boots under Apple's client, on both coprocessors | has for `dcp` (unmeasured), new for `dcpext`: YC3 |
| YA4 | Apple's driver starts endpoints, AFK comes up on each, the services announce themselves | has for `0x20`, `0x23`, `0x28`, new for the others: YC4, ? for the list (YU1) |
| YA5 | IOMFB: the shared memory, `A401`, then the firmware leads: the boot signals, the service callbacks, `D120` with its nested calls | has for the transport and `D120`, new for groups a and b: YC2, ? for the order (YU4) |
| YA6 | The display appears: the mode dictionaries, hotplug, the published properties | has for the dictionaries, new for `D576` and group c: YC2 |
| YA7 | Apple's driver reads the display back: the getters of YD3 | new: YC1 |
| YA8 | A frame: the default framebuffer path of group g, or a swap | ? (YU8), then YC8 |

### MS6 in cards

Sizes as in the design: S is 1 unit, M 2.5, L 6. "Free" means that the
card needs no boot of macOS and can start now. Every card keeps the rules
of "Cards" in S10, and KX1: a message that no text explains gets the
error answer and a log line.

| Card | Title | What to do | Proof | Size | After | Free |
|---|---|---|---|---|---|---|
| YC1 | macos-m1: the whole IOMFB table of 13.5 | T2's 53 calls and 74 callbacks as the model's table: each tag with its name and its sizes, so that a log line names every call and a length that disagrees is logged. The getters of YD3 answered from the mode and the scene. The return codes of `A410` and `A419` for an external display. | P3 for each getter and for the table against T2's sizes. The boots of `asahi:` G3 pass unchanged. | M | none | yes |
| YC2 | macos-m1: the callbacks a firmware leads with | The model can make the callbacks of YD4 a, b, c and h: the services, the boot signals, the properties, hotplug. A list in the machine description says which and in what order, and the list of today (5 callbacks) stays the default. | P3. Seam: the fork's Linux of `asahi:Z30` boots to its desktop with the full list on, since Linux answers 64 callbacks. That proves each packet well formed against an open client. | M | YC1 | yes |
| YC3 | macos-m1: the second display coprocessor | `dcpext`, `dispext0` and their two DARTs on the map as a second instance of the same model, with no display connected and no mode. | P3 with the RTKit boot and the IOMFB boot as scripts: no mode, no hotplug. The boots of `asahi:` pass unchanged. | S | none | yes |
| YC4 | macos-m1: the EPIC endpoints of a DCP | AFK on each endpoint of YD2 that the model lacks: the start, the announce of the service under the name T2 gives, and the EPIC error for every command. Which are announced is a list in the description. | P3 with the AFK conversation of `asahi:Z28` on each. | S | none | yes |
| YC5 | macos-m1: the order of a real firmware, recorded on the J293 (manual) | T2's `experiments/dcp.py` on the Mac `m1` under m1n1 (`M1N1-SETUP.md`): the callbacks that the real firmware makes, in order, by tag and name, with counts and the names of the published properties. No value is recorded. Needs the operator's answer YR2. | A table in `MS6-REPORT.md`: tags, names, order, counts. | S | YR2 | yes |
| YC6 | macos-m1: the display DARTs and the tree under Apple's drivers (manual) | YA1, YA2: what the 13.5 DART driver checks of `dart-dcp`, `dart-disp0` and the second pair, the fills of V3l for their tables, the providers of YU10. Check the names of YD6 against the user's J274 tree first. The work of card #2754 may already cover part. | The kernel's log passes the DART driver for the four DARTs and reaches the DCP's ASC. The rows of HM4. | M | the boot of MC6 | no |
| YC7 | macos-m1: the DCP under Apple's driver (manual) | YA3 to YA7 by HM2: boot, read the mailbox log and the IOMFB tag log, settle YU1 to YU6, turn on what YC2 and YC4 built, answer by KX1. | The kernel's log, and from MS5 on the registry read through `vmlab exec`, show the framebuffer service of `dcp` started. `MS6-REPORT.md` with the list of TR parts. | L | YC1 to YC4, YC6, and MS4 for a look from user space | no |
| YC8 | macos-m1 MS6: a picture from Apple's driver (manual) | YA8: the path of group g or the first swap, whichever the trace shows, composed into the frame source. YU7, YU8. | The pass line of YR3: a screenshot of a frame that Apple's driver put on the display after the DCP started. | M | YC7 | no |
| YC9 | macos-m1 MS6: acceptance | The snapshot of the new state, the reset, the manual and PRD §22.9, the profile's refusal of a display where MS6 does not reach. | A snapshot taken after the picture restores it. `just ci::check`. | S | YC8 | no |

**The size.** YC1, YC2, YC6 and YC8 are M, YC7 is L, the other four are S:
20 units (*est.*), which is XL and inside Y2's estimate. 8 of them
(YC1 to YC5) are free of the boot. YC7 is the widest: it is where ST2 can
stop the stage, at a call of Apple's driver that T2 has no name for
(YU5).

### The unknowns, and the trace that settles each

All are T8: traces of the unmodified guest on our model, kept on helios
(F4), except YU4.

- **YU1.** Which endpoints Apple's driver starts on `dcp` and `dcpext`,
  in what order, and whether it goes on when one is absent. The mailbox
  log of the two ASCs, from the first boot that passes YA1. No user
  process is needed.
- **YU2.** Whether Apple's driver makes its framebuffer service only
  when `D111` asks. The IOMFB tag log with and without the callback, and
  the kernel's log. From MS5: the registry through `vmlab exec`.
- **YU3.** Which callbacks of YD4 d and e Apple's driver needs to have
  been asked. The same log: a wait with no message after the boot, tried
  with each group on.
- **YU4.** The order in which a real firmware makes its callbacks before
  and inside the boot. Not a trace of our model: the record of YC5 on
  the J293. Without YR2 the order is found by tries in YC7.
- **YU5.** Calls of Apple's driver that are outside T2's 53 names. The
  tag log. Each gets KX1's third answer. A stop there is ST2.
- **YU6.** Whether the lengths that Apple's driver sends agree with T2's
  layouts at 13.5. The tag log with the input and output lengths, which
  YC1 makes the model print.
- **YU7.** Which completion callbacks Apple's swap path waits for, and
  whether it needs `D576` with its block to count the display connected.
  The tag log at the mode set and at the first swap.
- **YU8.** What Apple's driver draws between its start and the window
  server: the default framebuffer path, a swap of its own, or nothing.
  The tag log from the DCP's start to the first user process, with the
  screenshot.
- **YU9.** The surface formats, the compression and the planes that the
  window server submits. The swap log of MS7. It belongs to MC17.
- **YU10.** Whether Apple's display driver stops without the providers
  of the four `function-*` references of `disp0`, and what it asks of
  them. The kernel's log at the driver's start, and the loud log of the
  provider's registers.

### What the result asks of the plan

- **YR1. The order.** By MD5 (Q29 = O2) MS6 follows MS5. YC1 to YC4 do
  not depend on the boot and can run beside MS4 and MS5. YC6 can start as
  soon as the boots of MC6 are past the power manager, which they are.
- **YR2. A question for the operator.** May the callbacks of the real
  DCP firmware be recorded on the J293 with T2's own experiment (YC5)?
  MQ9 asked this for traces of macOS on a real machine. This is a
  smaller thing: an open client and Apple's firmware, no macOS. The
  record holds tags, names, order and counts, and no value. Recommended:
  yes, under F4. It is the one cheap source for YU4.
- **YR3. The pass line of MS6**, which needs no GPU (YD5): after Apple's
  driver has started the DCP, the model's display shows a frame that this
  driver put there, by a swap or by the default framebuffer path. The
  login window is the pass line of MS7.
- **YR4. The first stop is not in the DCP.** It is the DART driver's
  check of the display DARTs (YD6), which the boots meet today. If the
  node of a display device is to be taken out of the tree for MS4 and
  MS5 (MQ4), MS6 puts it back.
- **YR5. The risk.** Y2's line holds: the model answers what a text
  explains. T2 gives a name to every call it knows and a meaning to few.
  A stage that stops at an unnamed call, or at a named one whose answer
  no text gives, goes back to the operator (ST2).

## MC17. The GPU under Apple's driver and the window server, on paper (card #2760)

The addition of card MC17 to S7 (Y3). It is a paper spike: no model code,
and no Apple file was downloaded, opened or handled. The design planned
MC17 after MC15. The operator's answer Q29 = O2 puts the login window
inside the goal and moves the spike forward, so it works from the texts
and from `gs1:` as built, with no trace of MS5 or MS6: today's boot stops
before MS2 (`MC6-REPORT.md`, MC6s). What only a trace can settle is YU1 to
YU12.

**Against MC16** (the section above, compared at the merge of the two).
The two agree. MC16's YD5 finds that T2 holds a compressed, two-plane
surface description for surfaces from the GPU and leaves their formats to
this section (MC16's YU9): that is YU10 and YC9 here, and it makes the
compressed case of YA11, and so the link of `gs1:GP-d`, the likely one.
MC16's YR3 gives MS6 a pass line that needs no GPU and names the login
window as the pass line of MS7, which is YC10 here. The part of MS6 that
YP3 needs is MC16's YC7, the framebuffer service started, without the
picture of MC16's YC8. "MS6" in the column "After" of YC9 and YC10 is
MC16's YC8.

The codes: `YT` is a text that was read, `YH` what the model has, `YA`
what Apple's driver and the window server ask beyond it, `YS` a line where
this addition stops, `YC` a card, `YR` a risk, `YU` an unknown, `YP` a
step of the shortest path, `YL` what that path leaves out, `YQ` a question
for the operator. `YA`, `YC`, `YU` and `YR` are local to this
section: the section "MC16" uses the same codes for other things, and
its codes are written here as "MC16's YC7". *Measured* here was counted in the sandbox of the card
on 2026-12-18, in the texts of YT1 to YT5, with the commands of "How to
read again".

**The result in four sentences.** The firmware interface of `gs1:` is the
interface of 13.5 on the G13, the same version as MD1, so its tables of
layouts hold under Apple's driver and only the messages that the open
driver never sends are missing (YA2 to YA6). The part that no text sizes
is the shaders of Apple's compiler (YA9, YS1). MS7 to the login window
is about 27 units (*est.*, 21 to 35) in 11
cards, against the "two phases" of Y3. It cannot start before Apple's GPU
driver attaches, and it cannot end before MS5 and a part of MS6.

### The texts of MC17

- **YT1.** `gs1:` (`../phase-asahi/GS1-GPU.md` with GS2 and GS3), the
  reports `GZ1-REPORT.md` to `GZ31-REPORT.md` by their titles and
  summaries, and the model: `hv/crates/vmlab-hv-devices/src/apple/agx.rs`,
  the module documentation of `agx/queue.rs`, `agx/initdata.rs` and
  `agx/uat.rs`, and `hv/crates/vmlab-hv-agx/src/lib.rs`.
- **YT2.** T2, m1n1 v1.9.9: `proxyclient/m1n1/fw/agx/` (the structures of
  the firmware interface, 4,741 lines), `proxyclient/m1n1/agx/` (m1n1's
  own driver), `proxyclient/m1n1/trace/agx.py` (the tracer of a guest
  under the m1n1 hypervisor, 1,530 lines) and `src/kboot_gpu.c`. These
  files come from traces of Apple's driver, so they are the one public
  text that names what Apple's driver sends and the open driver does not.
- **YT3.** T1 at `91f1406b`: "AGX" (`hw/soc/agx.md`) and "AGX driver
  notes" (`sw/agx-driver-notes.md`).
- **YT4.** T4, the open kernel driver at the pin of `gs1:GW1`
  (`asahi-7.3.4-2`): `fw/channels.rs`, `fw/microseq.rs`,
  `fw/workqueue.rs`. Mesa was not read again: its facts are `gs1:GF11` to
  `gs1:GF16`.
- **YT5.** The device tree of the J293 Mac `m1`, over the connection
  `m1`, as its running system shows it: the nodes `sgx` and `gfx-asc`, by
  property name and length. No value left the Mac. That Mac runs a later
  macOS than 13.5 and is not the J274, so the names are a guide and not
  the tree of MD1 (YU2).

A text that would help and was not read: Mesa's notes on what Apple's
compiler emits and Mesa's does not.

### What the model has (YH)

The operator's note on the card asks to start here. Everything below is
built and merged, and each row is proven under the open driver and Mesa.

- **YH1. The firmware interface** (`gs1:GP-a`, GZ2 to GZ4). The `sgx`
  block with the nine registers the open driver reads. The ASC with RTKit
  (`asahi:Z8`), the magic number and the two-party lock of the handoff,
  the endpoints 0x20 and 0x21. The init data, read through the kernel
  half of the UAT: the rings, the stamps and the buffer manager's control
  pointers, by one table of offsets for G13 at 13.5. The pipe channels in
  their four priority groups, the work queues, five of the six command
  kinds, the microsequence with ten operations, stamps, timestamps and
  the `Flag` event. The error conversation: `Fault`, `Timeout`,
  `ChannelError`, `RecoverChannel`, `DestroyContext`. The flush requests
  of the firmware control channel. The power domain going off and on.
- **YH2. Memory** (`gs1:GD4`, GZ1, GZ5, GZ10b). The 64 contexts of the
  UAT with bounded walkers, guest RAM imported into host Vulkan, the
  address table a shader reads through, the write log of changed pages.
- **YH3. The command stream** (`gs1:GP-b`, GZ7, GZ14, GZ18, GZ23 to
  GZ27). The 84 structures that Mesa knows, the VDM and CDM walks with
  links and indirect draws, the PPP state, textures in the three layouts
  with mipmaps, layers, cubes, 3D and the compressed form, textures by
  descriptor in memory, the sparse reader, occlusion queries, layered,
  multisampled and spilled render targets.
- **YH4. The shaders** (`gs1:GP-c`, GZ6, GZ8, GZ9, GZ10c, GZ14b to
  GZ19e). The translator `vmlab-hv-agx`: Mesa's table of 136
  instructions, control flow in the forms Mesa writes, arithmetic, the
  GPU's own instructions, memory, kernels with atomics, barriers and
  subgroups. Its oracle is Mesa's compiler (`gs1:GD5`).
- **YH5. The host and the frame** (`gs1:GP-d`, GZ5, GZ11, GZ29). A Vulkan
  1.3 device on the picked render node, lavapipe in the gate, and the
  write-back of every stored attachment to guest RAM in its guest layout.
  The display model of `asahi:Z23` to `asahi:Z30` reads a swapped surface
  from guest RAM, so a picture of the GPU model reaches the screen with
  no link between the two models.
- **YH6. The vmlab side** (GZ12). `gpu {}` on an `apple-m1` machine of the
  `asahi` profile, `GpuMode::Agx`.

In the estimate of `gs1:` this is about 94 units. It is the reason MS7 is
not two phases.

### What Apple's driver and the window server ask beyond it (YA)

"Answers" says what the model of today does with it.

- **YA1. The tree.** For Linux the `sgx` node is ours and m1n1 reads five
  of its properties and three regions (`gs1:GF2`). For macOS the tree is
  the user's file (V1). On the J293 the node has 71 properties
  (*measured*, YT5): 17 that name a region by base and size, 33 values of
  the control loops (`gpu-*`), and 21 others, among them two interrupt
  properties of 20 bytes each and the operating points in 56 bytes.
  `gfx-asc` has 15, with the ranges of the firmware's segments in 64
  bytes. iBoot fills the region bases and
  the segment ranges, so they are rows of V3 that no card has written.
  The model uses three of the eight regions. *Answers:* no. The node for
  macOS does not exist in the boot stage.
- **YA2. The start of the coprocessor.** iBoot loads the GPU firmware
  and the kernel starts it. No Apple firmware runs (KX2, ST6), so the
  segment ranges point at memory of ours and the model stays the
  firmware. Apple's RTKit client is MN14: it starts more system
  endpoints than Linux does and may put the coprocessor to sleep when the
  GPU idles (YT3 says macOS does this on laptops). m1n1's own driver
  writes one register of `sgx` at its start that the Linux driver never
  touches (YT2). *Answers:* the RTKit of `asahi:Z8` and the nine
  registers. Every other access is a line of the loud log (YU3).
- **YA3. The init data in full.** Apple's driver writes all of it: the
  power and thermal tables, the list of I/O mappings, the calibration
  blocks. The model reads the rings and little else, and needs no more to
  run a job. The other direction is open: the firmware writes status,
  statistics and fields of the shared blocks, and Apple's driver may read
  one and wait on it (YU4). *Answers:* the fields the open driver reads.
- **YA4. Device control.** 13.5 has 27 kinds (`gs1:GF7`). The open driver
  sends four. YT2 names seven more that Apple's driver sends: two register
  writes, the configuration and the stop of the performance counters, the
  idle timestamp, and two with no meaning. *Answers:* the model takes every
  kind off the ring, acts on three, and logs the rest by number
  (`gs1:GD8`). Whether Apple's driver waits for an effect of one is YU4.
- **YA5. Statistics, firmware log and trace.** YT2 names ten statistics
  messages: power on and off, the power state, utilisation, temperature.
  The open driver logs them and needs none (`gs1:GX1`). Apple's driver
  feeds its power state machine and the system's energy reports from
  them. *Answers:* the model sends none (YU5).
- **YA6. Commands and operations.** The sixth command kind is the blit
  (`RunBlitter`, with a start and a finalize operation of its own). The
  open driver never queues it, YT3 lists it as not reverse engineered,
  and the tracer of YT2 has no reader for it. YT2 names 23 operation
  codes of the microsequence against the ten the model runs. The other
  13: the blit pair, reads and writes of 32 and 64 bits, two arithmetic
  operations, a doorbell, complete, abort, a profile capture and a
  no-operation. YT3 says
  that the sequence is "usually" the five steps the model knows.
  *Answers:* the model refuses a blit and an unknown operation by name,
  and the job ends in `ChannelError`. A window server that blits gets no
  picture (YU6).
- **YA7. The tiler.** Apple's driver gives the firmware the buffer
  manager and waits to be asked for more. The model renders at once and
  never asks (`gs1:GX3`). *Answers:* yes. Apple's driver may size its
  buffers from counters the firmware leaves, which the model does not
  write (YU4).
- **YA8. The command stream of Apple's Metal driver.** The 84 structures
  are what Mesa learned from that driver's output, and Mesa's table is
  not said to be complete. Known gaps: the GPU's own tessellation words
  (`gs1:GX10`) and every field Mesa leaves as unknown. *Answers:* the
  words Mesa writes. Another word ends the job by name (YU7).
- **YA9. Shaders of Apple's compiler.** Four differences, none sized by a
  text. Instructions: Mesa's 136 are the ones Mesa emits or has named, and
  five it names without a meaning (`gs1:GX6`). Control flow: the
  translator recovers structure from the forms Mesa's compiler writes,
  and another compiler writes other forms. The helper program and the
  scratch memory of a shader core (`gs1:GX6`, `gs1:GX11`): the model
  never starts it. Conventions that are Mesa's and not the chip's, such
  as the zero page at a fixed address (`gs1:GF14`). *Answers:* unknown
  until the first shader arrives (YU8). `gs1:GD5` gives no test input,
  and YC5 and YC6 say what replaces it.
- **YA10. Compute.** The model runs compute jobs and kernels (GS2). What
  Apple's driver adds is the preemption of a long kernel with its saved
  state (`gs1:GX11`, an open item of YT3). *Answers:* the kernels, not
  the preemption. Whether the login window dispatches a kernel at all is
  YU9.
- **YA11. The surface the window server shows.** It renders into a
  surface that the display coprocessor scans out. The model writes a
  stored attachment back in its guest layout, except a compressed one,
  which it keeps as a host image and writes in a form of its own
  (`gs1:GD6`). If the scanned surface is compressed, the display model
  cannot read it from guest RAM, and the two models need the link of
  `gs1:GP-d` "later". *Answers:* for an uncompressed surface (YU10).
- **YA12. Power and time.** `ps_gfx` moves under Apple's power manager
  driver (MN10), and the model drops its state when it goes off (GZ4).
  Timestamps are host time (`gs1:GX4`). A job has a deadline of 10 s of
  host time, and a frame of the window server on the emulator with
  lavapipe may pass it (`gs1:GR4`). *Answers:* yes, with YR5.
- **YA13. The window server itself.** It needs two kernel drivers: the
  framebuffer driver over the display coprocessor (MS6) and the GPU's
  driver. Y3 says *from memory* that it has no software path. On the
  board of MD1, a Mac mini, a window server runs with no monitor
  attached (*from memory*), which matters for YP3. *Answers:* MU16 and
  YU1 measure it.

### Where this addition stops

- **YS1. A shader of Apple's is an Apple program.** The shaders of the
  window server are compiled in the guest by Apple's compiler from
  Apple's shader libraries. The translator decodes them to run them, as
  the CPU core decodes the kernel. Under YC6 the translator
  reports an instruction it refuses as its encoding, its offset and a
  count, as ST1 reports a register, and never lists a program. A wrong
  picture from a shader that decodes fully is found with shaders of our
  own (YC5), and where those do not reproduce it the card goes back to
  the operator (YQ1).
- **YS2. The output of Apple's compiler for a shader of ours.** It is not
  a file of the restore image, and it is made by an Apple program. This
  addition treats it as C2 treats an Apple file: it stays on helios, and
  CI tests the same encodings written by our own table (YQ2).
- **YS3. KX1 holds.** A message with no public meaning gets the error of
  the protocol. If the driver does not go on with it, that is ST2.

### The cards of MS7

Every card keeps the rules of "Cards" above, MD6 and `gs1:GR9` for the
host GPU. "Manual" is the checklist F5 on helios with the operator's
file. P3 is a device test with the conversation as a script of made-up
bytes. Sizes are *est.*

| Card | Title | What to do | Proof | Size | After | Mark |
|---|---|---|---|---|---|---|
| YC1 | macos-m1: the window server with no GPU (manual) | MU16 and YU1, on the boot of MS5: with no `sgx` node and with one that nothing answers. What the window server does, whether the system stays up, whether a frame is swapped. No feature code. | A report with process names, counts and the stops. | S | MC15 | TR |
| YC2 | macos-m1: the GPU's nodes in the user's tree | YA1, YU2: the names and lengths of `sgx` and `gfx-asc` in the tree of 13.5, the fills of V3 for the regions and the segment ranges, the check of V4 against the map, `GpuMode::Agx` on the macOS path. | F1 for the fills with a made-up tree. Seam: the test kernel of MC3 reads them. The Linux boots of `gs1:` pass unchanged. | S | MC4 | E |
| YC3 | macos-m1: Apple's GPU driver attaches (manual) | YA2 to YA5: the start of the coprocessor, RTKit under Apple's client for this coprocessor (MN14), the handoff, the init message. Rows by P2 for `sgx`, KX1 for each message. YU3 to YU5. | The trace shows `Initialize` taken and the driver's entry in the guest's registry, by name. A report: registers and messages by kind and count. | M | YC2, the boot reaching the driver (YU11) | E, TR |
| YC4 | macos-m1: the firmware conversation that YC3 found | The device control kinds, statistics and status fields that the driver waits for, the idle power off with the restart of the coprocessor, the operations of YA6 that a job carries. Only what the trace shows (`asahi:D7`). | P3 for each. Fuzz targets for each new reader (`gs1:GR8`). | M | YC3 | TR |
| YC5 | macos-m1: a first frame from a program of ours (manual) | A Metal test program of ours, run by `vmlab exec` in the guest: a clear, then a triangle, read back in the guest. *From memory*: the system's scripting bridge reaches Metal and compiles a shader from source with no developer tools (YU12). YU7 and YU8 for our own shaders. | The pixels read back are the colours, at points away from edges (`gs1:GX5`). A report: stream words and instruction encodings refused, by count. | M | YC4, MC15 | E |
| YC6 | macos-m1: the translator under Apple's compiler | YA9 by the method of YS1: the refused encodings, the control flow forms, the helper program if a shader needs it. The corpus is the code of YC5's programs, kept on helios (YS2). | In CI: each new encoding and form, written by our table, through the executor of `vmlab-hv-agx`. Manual: the programs of YC5 extended to textures, blending and a render to texture match their pictures on the host. | L, the widest estimate: 6 to 12 units | YC5 | TR |
| YC7 | macos-m1: the blit command | YA6, if YU6 says the path needs it: the command, its two operations, and the blit as a draw of ours on the host. The structures are in YT2 only. | P3. Manual: a blit of YC5's program arrives. | M | YC5 | TR |
| YC8 | macos-m1: the stream words of Apple's driver | YA8: each word the trace of YC5 and YC10 names, into the table of `gs1:GP-b`. | A test per structure. P3 with a made-up stream. | M | YC5 | TR |
| YC9 | macos-m1: the surface to the display | YA11, YU10: the format and layout of the surface the window server swaps, and the link of `gs1:GP-d` if it is compressed. With the cards of MC16. | P3 for the layout. Seam: a surface of made-up content reaches the frame source. | M | YC5, MS6 | E, TR |
| YC10 | macos-m1 MS7: the login window (manual) | What the window server still misses, by the traces. YU9. The deadline of YA12 set from a measured frame. | The checklist F5 to a screenshot of the native frame protocol that shows the login window. The picture stays on helios. `MS7-REPORT.md` with sizes, counts and times. | M | YC6 to YC9, MS6 | E |
| YC11 | vmlab: a `gpu {}` on a macOS M1 machine | Declare, validate, the refusals (no snapshot, MD6), the manual and the PRD. | Unit tests of validation and of each refusal. | S | YC10, MC14 | E |

**The size.** YC1, YC2 and YC11 are S, YC6 is L, the other seven are M:
26.5 units (*est.*). The range is 21 units, if the login window needs no
blit, no new stream word and few new instructions, to 35, if YC6 is two L
and YC9 needs the link. By part: the tree and the firmware interface 6,
the shaders 8.5, the stream and the blit 5, the frame 2.5, the proof and
the vmlab side 4.5. ST2 and YS1 can stop it at YC3 and at YC6, and no
paper rules either out.

**Against the guess of Y3.** Y3 said two phases. It counted the model of
`gs1:` as work still to do under Apple's driver. That model is built, and
it is at the firmware version of MD1, so the firmware interface is the
small part. MS7 is one stage of about the size of GS3 (25.5 units).

**What can start, and when.** YC1 waits for MS5. YC2 can start now: it
needs the names of the user's tree, which MQ2 allows, and no boot. YC3
waits for a boot in which the kernel starts the GPU's driver (YU11), at
the latest MS5. YC5 needs user space, so MS5. YC9 and YC10 need MS6 or
the part of it that YP3 names. Nothing of YC4, YC6, YC7 and YC8 is built
ahead of its trace (`asahi:D7`).

**Named and not carded**, outside the path to the login window: Metal
compute with preemption (L). The GPU's own tessellator and what a Metal
application emits that the window server does not (L or more). Statistics
that make the guest's energy tools show real values (S to M). Snapshots
of a machine with this GPU between jobs (`gs1:GQ3`, M): not on the path,
and YR4 is the reason to decide it early.

### Risks

- **YR1. The path stops at YS1.** A shader of the window server is
  translated wrongly, a shader of ours does not reproduce it, and nobody
  may read the shader. The mitigation is the order: YC5 and YC6 run our
  own programs over the instruction kinds first, so a fault is likely
  seen there.
- **YR2. The driver waits for the firmware** (ST2): a status field, a
  statistics message or an effect of a device control message with no
  public meaning. YC3 is early and small for this reason.
- **YR3. MD6 under C2.** MD6 names OpenGL as the first proof, a software
  Vulkan as the CI gate and a host GPU as the manual check. No macOS boot
  is a CI step (S9), so for MS7 the gate proves made-up bytes only, and
  the first proof is the Metal program of YC5. Every picture of macOS is
  a manual check on helios under `gs1:GR9`.
- **YR4. No snapshot** (MD6). MR4 cuts the cost of a try with a snapshot
  at the last good point. With the GPU on, each try is a whole boot.
  Mitigation: a snapshot taken before the driver attaches, or `gs1:GQ3`.
- **YR5. Speed.** The window server draws every frame through the
  translator and the host renderer, on the emulator. A job past 10 s gets
  `Timeout`, and Apple's driver has timeouts of its own that no text
  gives. A host GPU in place of lavapipe is the first answer.
- **YR6. The oracle is weaker than `gs1:GD5`.** Mesa's compiler runs on
  the host and checks every instruction against a second path. Apple's
  compiler runs only in the guest, behind every stage before it. A wrong
  instruction shows as a wrong pixel late (`gs1:GR2`, MR2).
- **YR7. The tree of the J293 is not the tree of MD1** (YT5). A property
  that YA1 counts may be absent in 13.5, or another may be there. YC2
  reads the right tree first.
- **YR8. A worker prints a shader or a picture** (MR7). The code of a
  shader and a screenshot of macOS stay on helios. Reports carry
  encodings, counts and sizes.

### Unknowns, and the trace that settles each

"TG1" is the loud log of the `sgx` block and the messages of the GPU's
mailbox and rings, by kind and count, on a boot with the model on (T8).
"TG2" is the model's log of jobs: commands by kind, operations by code,
stream words by structure, refused instructions by encoding. Neither
lists a program.

- **YU1.** Whether the window server draws the login window with no GPU
  driver bound, and what it does with a driver that fails to start. The
  boot of MS5 with and without the `sgx` node (YC1). If it draws, MS7 is
  not on the way to the login window, and MS6 alone is.
- **YU2.** The properties of `sgx` and `gfx-asc` in the tree of 13.5 for
  the J274. The read of MC2, by name (YC2). **Settled** by card #2765
  (`MS7-REPORT.md`, "GPU YC2"): 52 and 13 properties, without the 19 and
  the 2 that iBoot adds, which are the rows V3w and V3x.
- **YU3.** Which registers of `sgx` Apple's driver reads and writes, and
  whether it takes the interrupts of the node. TG1 (YC3).
- **YU4.** Which device control kinds Apple's driver sends at the start
  and when idle, and whether it waits on anything the firmware writes
  into shared memory. TG1 (YC3).
- **YU5.** Whether the driver needs a statistics message to leave a
  power state. TG1 with the GPU left idle (YC3).
- **YU6.** Whether the window server's frame holds a blit, and which
  operations a job of Apple's driver carries beyond the ten. TG2 (YC5,
  YC10).
- **YU7.** Which stream words Apple's driver writes that the table
  lacks. TG2 (YC5, YC10).
- **YU8.** How many instruction encodings and control flow forms of
  Apple's compiler the translator refuses, for our shaders and for the
  window server's. TG2 (YC5, YC10).
- **YU9.** Whether the login window dispatches a compute kernel. TG2
  (YC10).
- **YU10.** The format, the layout and the compression of the surface
  the window server swaps. The trace of MS6 at the display coprocessor's
  swap, with TG2 for the job that stores it (YC9).
- **YU11.** At which stage the kernel starts the GPU's driver: from the
  kernel collection before the root, or only after user space loads it.
  The serial output and TG1 of the first boot past MS2 with the node in
  the tree.
- **YU12.** Whether a program with no developer tools can reach Metal in
  the guest and compile a shader from source. One command on the boot of
  MS5, or on the Mac `m1` before that (YC5).

A real Mac under the m1n1 hypervisor would answer YU3 to YU7 without our
model (MQ9). The Mac `m1` is not at 13.5 and its USB link does not work
(`M1N1-SETUP.md`), so this addition does not depend on it.

### The shortest path to a window server that draws the login window

- **YP1.** YC1 first. It is one manual card, and by YU1 it may show that
  the path is MS6 and not MS7.
- **YP2.** YC2, YC3, YC4, YC5 in a row, then YC6 with YC7 and YC8 beside
  it as their traces ask. The firmware interface in full is not on the
  path: only the kinds Apple's driver sends before and during a frame.
- **YP3.** The display. The path needs the framebuffer driver to attach
  and the window server to start, which is less than the picture of MS6.
  If a Mac mini with no monitor runs its window server (YA13), the login
  window can be proven before MS6 ends, by a screen capture taken in the
  guest and kept on helios. That is a proof of the window server and not
  of the screen. The pass line of MS7 stays the screenshot of YC10.
- **YP4.** YC9 and YC10 close it. YC11 is after the proof.

**What the path leaves out.**

- **YL1.** Power, thermal and performance control beyond the messages
  the driver waits for (`gs1:GX1`).
- **YL2.** The tiler, partial renders and scheduling (`gs1:GX2`,
  `gs1:GX3`).
- **YL3.** Compute preemption and the helper program, unless YU8 or YU9
  ask for them.
- **YL4.** Every Metal feature the window server does not use: the GPU's
  tessellator, sparse textures, the performance counters.
- **YL5.** A second firmware version and another chip (`gs1:GX8`).
- **YL6.** Exact pixels (`gs1:GX5`), and speed beyond a frame that
  passes the timeouts.
- **YL7.** Snapshots (MD6) and the link of the two models for an
  uncompressed surface.

### Questions of MC17 for the operator

- **YQ1. The rule of YS1.** May a card read the decoded instructions of
  a shader that Apple's compiler made from Apple's shader source, to
  find a fault of the translator? Recommended: no. The
  translator reports encodings, and a fault is searched with shaders of
  our own.
  **Decided 2026-12-19:** yes, as an exception to MD2 and only to find a
  fault of our translator, with nothing of it in a commit, a log that
  leaves helios, or a report beyond names and counts (beside MD2).
- **YQ2. The output of Apple's compiler for our own shaders** (YS2). May
  it be read as text, and may it be committed as test input?
  Recommended: read, yes, on helios, since the program is ours. Commit,
  no: CI writes the encodings from our table.
  **Decided 2026-12-19:** read as text on helios, yes. Commit, never
  (beside MD2).
- **YQ3. File YC1 and YC2 now?** Both are S, YC1 may remove MS7 from the
  path (YU1), and YC2 needs no boot. Recommended: yes.

## The finished template: one build that ends with a user who can log in (card #3171)

Written 2026-12-26 as a design, and built since: cards #3274 and #3275, and
#3172 for the steps of 27.3.1 ("What 27.3.1 needs beyond 13.5" below). Card #3172
builds it, card #3264 builds the field of TB12 and the public script, and
card #3173 makes the folder in vmlab-templates.

**The aim.** One `vmlab template build` of macOS 27.3.1 gives a template
whose clone starts at the login window, with a user who can log in. 13.5
builds in the same way and stays the regression check.

**What there is today.** The build of the profile `macos-m1` ends with the
composed disk and boots no VM. The first boot, the user, the first login and
the settling are done by hand with `hv/scripts/macos-m1-base.py` (verbs
`make`, `user`, `warm`), and a store entry was made by hand from its disk
(`reports/card-3059.md`).

`TB` is a decision, `TS` a step to build, `TU` an open point that another
card shows, `TF` a finding. *Measured* names a report or a file on helios.
*est.* is an estimate. Everything measured in a boot below is of 13.5: on
2026-12-26 no boot of 27.3.1 has reached its root disk.

### The template file

```wcl
import <vmlab.wcl>

template "macos" {
  arch    = "aarch64"
  version = "27.3.1"
  board   = "j274"
  profile = "macos-m1"

  source "image" { path = "restore.ipsw" }
  gpu { mode = "agx" }
  login "user" { user = "lab" password = "choose-one" }
}
```

### 1. The rule: when the build boots, and what it refuses

- **TB1. A `login` makes the build boot.** With one `login` and a
  `gpu { mode = "agx" }` the build composes the disk, boots it and ends with
  the user. With neither, it composes the disk and boots nothing, as today.
  One without the other is refused by name, and the refusal says which block
  to add. The build without a boot stays because a host without a GPU can
  still make it, and the tests on made-up files use it.
- **TB2. A clone does not inherit the `gpu` block.** That is the rule of PRD
  §6.1 for each template: the block can name a GPU of the building host, and
  a clone can run on another one. The record of the template keeps the
  `login`, so validation can tell that a clone needs a GPU. A VM without
  `gpu { mode = "agx" }` on a template with a `login` gets a warning with the
  line to add. It is no refusal: such a VM runs and its agent answers, but
  its window server aborts about every 36 s (`reports/card-3050.md`).

**The new text of A7**, for #3172 to put in its place (card #3274 did, but
for the boot of the build VM, which TS4 to TS7 bring):

> **A7. Refusals:** `m1n1` with a macOS template, a registry source, a push
> (A3), a `display` (the board has no display device to choose), a `gpu {}`
> of another mode than `agx`, and an online snapshot, until what the GPU's
> renderer holds between jobs is in it and a restore of a VM of vmlab is
> proven (`reports/card-3019.md`). On a template also: a `gpu {}` without a
> `login` or a `login` without a `gpu {}`, more than one `login`, a
> `provision`, a `playbook` or a `nic` without a `login`, a `variant`, a
> layered source, and a `version` that names no release that the build
> knows. A template with a `login` boots its build VM with the GPU. A clone
> inherits no `gpu {}`.

**The new text of PRD §22.9, "macOS on the M1"**, in place of the
sentence "The composed disk is the template's disk; no build VM boots." and of
the part "a `gpu {}` on a macOS template" of the list of refusals (card
#3274 wrote what holds without the boots, and card #3275 the rest):

> Without a `login` the composed disk is the template's disk and no build VM
> boots. With one `login` and `gpu { mode = "agx" }` the build boots the
> disk: it lets the first-boot work end, makes the declared account as an
> administrator, logs it in once and seals the disk after an ordered
> shutdown. A clone then starts at the login window. The build VM of these
> steps has no network. The build refuses a host without a usable GPU
> before it composes the disk. A clone inherits no `gpu {}`, and a VM
> without one on such a template gets a warning. The template's `version`
> names the macOS release, 13.5 or 27.3.1. The encrypted images of 27.3.1
> need their keys in the host config (`image_key` in `host { apple { … } }`).
> The build asks no server for a key, and refuses without one by the name of
> the image.

Two refusals of the list are new and need a reason. A `variant` is refused
because nobody has tried its build on this machine. A `provision`, a
`playbook` or a `nic` without a `login` is ignored without a word today
(**TF1**, `src/template/build.rs:1200`: the macOS path returns before the
steps).

### 2. The steps

- **TB3. The steps are code of the product, not a provision script in the
  template file.** The provision steps cannot do three things that are
  needed. `exec` in wscript takes no standard input, so a password would
  stand in the arguments of a command. Wscript has no PBKDF2 for the
  password hash. A script cannot tell a guest that panicked from one that is
  slow. Each template file would also carry its own copy of about 300 lines.
- **TB4. What is reused.** The synthetic build lab and `LabRuntime::up`, the
  second runtime on the same disk (the verification boot does this today),
  the hook `pre_provision`, `agent_install::verify`, `VmAgent::exec` with its
  standard input, `Display::type_text`, `Machine::reset_watch`,
  `shutdown_for_seal`, `qimg::create_linked_clone` and `seal_base`. New is
  one module, `src/template/macos_setup.rs`, with the guest steps and the
  judgement of a boot.
- **TB5. Two boots, and a third for the steps of the user.** The script has
  three boots. The account does not need one of its own: it goes into the
  first boot, after the settling. The login needs a new boot, as in the
  script, so that the login window starts with the user in place. A template
  with a `provision` or `playbook` gets a third boot, which is the build boot
  of each other template, unchanged. A fault in a step of the user then does not cost the
  first two boots. That the account can follow the settling in one boot is
  not measured (TU5). If it cannot, B1 is split into two boots.

| Step | In the script | In the build | It is over when |
|---|---|---|---|
| P0 | none | the checks of the host, the image and the keys (sections 4, 7, 8) | each check passed |
| P1 | the composer by hand | `macos::prepare`, then the disk as the qcow2 `stage-0` | the composer ends without an error |
| B1.1 | `AWAKE` | turn the guest's sleep off with `pmset` | the guest shows both settings when they are read back |
| B1.2 | `first_boot` | wait for the end of the first-boot work | in 4 samples in a row, 20 s apart, no process name but the 8 of the script's list uses 0.25 of a CPU |
| B1.3 | `ACCOUNT` | the record, the password, the home, the check | each of the four ends with 0. The check: the right password opens the account, a wrong one does not, and the user is an administrator |
| B2.1 | `first_login` | type the password into the login window | the console belongs to the user. Typed first 120 s after the agent's answer, then each 60 s, five times at most |
| B2.2 | `DESKTOP` | wait for the desktop | the Dock and the Finder of the user run |
| B2.3 | `keyboard_type` | the window for the type of the keyboard | its process has ended and macOS has the type of a keyboard |
| B2.4 | `first_boot` | wait for the end of the first-login work | the rule of B1.2, or 60 s before the limit of the boot. The disk is good in both cases, and the log says which it was |
| each boot, last | `REPORTS`, `DOWN` | count and remove the problem reports about the window server, then the ordered shutdown | the count command ends with 0, and TB6 accepts the end |
| B3 | none | the steps of the user | as in each other build |
| seal | by hand | `seal_base`: one flat disk, the boot set, the record, the mark | the store has published the version |

- **TB6. When a boot counts.** All four must be true: the build gave the
  order to shut down, the guest powered itself off, vmlab-hv ended with 0,
  and the console has no panic. This is `clean_end` of the script. Each boot
  runs on a new overlay on the disk of the last good boot (`stage-0`,
  `stage-1`, ...). A boot that counts makes its overlay the next stage. Any
  other end removes the overlay, so no boot starts from the disk of a guest
  that was cut off.

**What happens when something goes wrong**

| Event | How the build sees it | What it does |
|---|---|---|
| a panic (S30, S40, G1003) | the text of a panic on the console, a reset of the guest, or the end of vmlab-hv. As built it is the reset: vmlab gives the kernel no `serial=3`, so the console is empty (`reports/card-3275.md`). In B3 a step may restart the guest, so a reset counts as a panic when vmlab did not ask for it and no step waited for it with `wait_rebooted` | removes the overlay and runs that boot again, three times at most. Then it fails, and names the boot, and the time and the cause of each try |
| the guest hangs | no end after 3,000 s of a boot, the limit of the script | as a panic |
| the agent is silent for minutes (F2 of `card-3059.md`) | a single `exec` ends with no answer | asks again until the limit of the boot. Silence alone is no failure |
| `vmlab template stop` | the cancel token, which each wait listens to | ends the VM by force, removes the work folder, installs nothing |
| the disk of the host gets full | a look at the free space with each sample, at least each 20 s: less than 5 GiB | ends the VM and the build, and names the file system. No new try |
| a real sync of the disk fails after a boot | the error of the sync (TB7) | the boot does not count. No new try |
| a step of the user fails in B3 | as today | the build fails, as each other build. No new try |

The build installs into the store with one rename at the end, so no event
above leaves a half template there. The logs of a failed boot are in the
work folder, which goes away with the build. So the build puts the last
lines of vmlab-hv's own log into its error. It never puts the console of the
guest there, which is text of Apple's kernel (C2).

- **S30** (four full vCPUs against a clock, `reports/card-3064.md`) comes
  with load on the host, 90 to 140 s after the start. The new try is the
  answer. The error of a third S30 says that the host was busy.
- **TB7, for S40.** S40 is a flush of the disk that takes the host longer
  than the guest waits (`reports/card-3047.md`). In the boots of a build,
  vmlab-hv answers a flush when the data is with the kernel of the host, and
  the build makes one real sync after each boot. A crash of the host can then
  damage the disk of a build, and a build does not outlive such a crash
  anyway. The store syncs the sealed files before it publishes them, as
  today. The policy is a property of the machine of a build. It is no
  setting of the guest, and no clone or lab VM can ask for it. The lab of
  #3059 worked in this way with a preloaded library. The step is separate
  (TS7): without it the build works, with more tries on a slow disk.
  **It reverses the choice of card #3047 for the boots of a build** (the
  leader's decision, N1 of review #3171). #3047 decided that no flush is
  answered before its sync ends, because the guest and the user rely on that
  answer: after a crash of the host the disk holds what was flushed. Nobody
  relies on it in a build. The disk of a build boot is an overlay that the
  build throws away when the boot, the host or the real sync fails, and a new
  build starts from the restore image. Each other machine keeps the choice of
  #3047. As built (card #3275): the field `synced_by_maker` of a disk in the
  machine description, which only `macos_setup.rs` sets, makes
  `vmlab_disk::Syncs` skip each sync of the open image. These are the
  guest's flushes and also the syncs that qcow2 makes by itself when it
  evicts a table. The build opens the disk before the boot and calls
  `fsync` on that file after it, so that it also gets an error of the time
  between. A failed sync ends the build with its error and without a new
  try.
- **The keyboard window (F3 of `card-3059.md`).** B2.3 answers it with keys,
  as `warm` does. A login from the disk does not show it again (boot b2
  there). A login without this answer does not count.
- **The keys that the SEP model does not keep** (`reports/card-3021.md`).
  `sysadminctl` and `passwd` cannot set a password on this machine. So B1.3
  writes the record with `dscl` and the hash with `dsimport`, the guest's own
  tools, as the script does, and sets the flag that the setup assistant is
  done. What stays broken is said in the manual: the user cannot change the
  password in the guest, and the setup assistant cannot be used.
- **No saved VM.** The template holds a disk and boot files, and no memory
  or CPU state. The build takes no snapshot of a running machine.
- **TB8. No network in B1 and B2.** The machine of these boots has no
  network card, as in the script. So the guest asks nothing of a server in
  its first boot and its first login. B3 has the `nic` that the template
  declares, and none when it declares none.

### What 27.3.1 needs beyond 13.5 (card #3172)

Each is a row for the release in `src/template/macos_setup.rs` and
`macos_setup/screen.rs`. 13.5 keeps the steps of the table.

- **TB17. The first-boot work ends at 900 s of the boot.** One of its programs
  works without an end (G1612). The log names it, and the account is made
  after that time. After the first login another one, `PerfPowerServices`,
  uses 0.3 to 0.6 CPUs without an end, so that wait too ends at its limit,
  2040 s of the boot. No other rule was found in the samples of two first
  logins (`reports/card-3172.md`, section 5): the total use also stays flat
  while the guest is busy.
- **TB18. The pages of the setup.** The first login shows seven pages and
  questions before the desktop. The build reads the screen with vmlab's OCR
  each 4 s, by tesseract, and knows a page by a text on it. It brings each
  choice into its state, looks at the picture for that state, and presses the
  button after that. A press is repeated after 60 s while the page is there. A
  choice that does not take its state ends the boot, which is tried again. A
  host without tesseract is refused in P0.
- **TB19. The updates** are turned off after the desktop is there, by
  `updates-off.sh`, since the page of the setup leaves the download on. That is
  the download and each kind of installation. The search stays on: 27.3.1 drops
  the setting for it, also when its own `softwareupdate --schedule off` made it.
- **TB20. No blank icon stays on the disk.** The guest keeps the pictures of
  icons, also blank ones that came too late. After the work of the login the
  build looks at the 19 programs in the Dock. In 69 starts of older cards the
  middle of a tile without a picture had one colour in 0.94 of its pixels, and
  one with its picture in 0.76 at most, so the limit is 0.9. A first login shows
  one program used last in a section of its own, which moves the Dock by 51 px,
  so the build finds the layout by the gaps between the tiles. With a blank tile
  the build empties the store and has the Dock ask again, four times at most.
  When one is left the store stays empty and the log warns: a clone then draws
  its own icons. macOS protects some of the folders. A shared store that does
  not get empty is a second warning and costs no boot.
- **TB21. A machine that does not start** within the time limits of `up`
  (G2531) is one more try, as a panic is. A vmlab-hv that is alive has 180 s to
  its control socket, not 10 s. It binds the socket after the renderer of the
  host GPU is open, the list of shaders is read and the memory for compiled
  code is there, which took 18 and 42 s in two starts on helios.

### 3. The user

- **TB9. The template names the user with the `login` block of PRD §19.2**,
  as a template can today. Exactly one. `user` is 1 to 31 characters:
  a lower-case letter, then lower-case letters, digits, `_` or `-`. The names
  of the accounts that macOS brings, such as `root`, are refused (#3274).
  `password` is required, 1 to 64 characters that vmlab can type on a US
  keyboard (`keymap::char_keys`). The account is an administrator with the
  user number 501, as in the script. There is no automatic login. There is
  no default name or password: a build without them is TB1's build without
  a boot.
- As for each template with a `login`, the record in the store holds the
  password in plain text and `m.logins()` gives it to a script. It is a
  password for a test machine. The manual says so.
- **The password is in no log.** The build makes the hash on the host
  (PBKDF2 with SHA-512, a random salt) and gives the hash and the password to
  the guest on the standard input of the command, never in its arguments,
  because an error of `exec` repeats the arguments. The log has the name of
  the step and its exit code, and never what the tools of the guest printed.
  The typed keys are in no log. Inside the guest the check of B1.3 has the
  password in the arguments of `dscl` while it runs. The test: a build on the
  fake machine with a marked password, once for each step that fails, then a
  search for the password and its hash in the build log, the events, the
  errors and the files of the work folder.

### 4. What the host needs

| What | How much | What the build does without it |
|---|---|---|
| a GPU | a render node with Vulkan 1.3 | refuses by name before it composes (TB10) |
| tesseract | for 27.3.1 with a user only | refuses before it composes (TB18) |
| memory | 8 GiB for the guest. The process had 16.0 GiB at the desktop (measured, `reports/card-3125.md`) | below 20 GiB available: one warning, since a slow guest is what brings S30 |
| disk | 60 GB free in the work folder (*est.*: the disk of 27.3.1 has 20 GB, the overlays and the sealed copy the rest) | refuses with the free and the needed size. When the store is on another file system, 30 GB there |
| time | 13.5 on helios: 356 s to compose, then 2,300 to 2,450 s in three boots (measured, `base-m1-v3` and `base-m1-v4`), then the seal. About one hour (*est.*). 27.3.1: 280 to 415 s to compose, then two boots, of 936 to 943 s and of about 2100 s when its wait ends at the limit, then 129 s to seal (measured, `reports/card-3172.md`). About one hour | nothing |
| `smc_osk` | not needed. It is for the Intel machine | nothing |
| `pmp_clpc_name` | may stay empty | one warning, then the build goes on (TB11) |
| `dcp_interface` | for 27.3.1 with a user only | refuses before it composes: macOS would have no display (card #3794) |
| the image keys | for 27.3.1 only, section 8 | refuses |

- **TB10. The GPU is asked before the first boot and before the disk.** Two
  things can be missing. A host without a render node is refused by
  `hostgpu::render_plan`, as for a VM. A render node without Vulkan 1.3 is
  refused today by vmlab-hv when the machine starts, which is after minutes
  of composing. So the build asks vmlab-hv in P0. *Built in card #3274 with
  `vmlab-hv --probe-gpu-ram <render node>` of card #3272, which opens the
  Vulkan device as a start does and gives the same words when it cannot, so
  `--probe` did not change. The same answer says whether the GPU imports
  the machine's RAM.*
- **TB11. Without `pmp_clpc_name`** the guest uses four of its eight vCPUs.
  In the boots of `reports/card-3008.md` a system service then missed its
  first time limit in 4 of 5 boots, against 1 of 5 with the name. So a build
  without it is slower and may need more tries.

### 5. The mark `apple-derived`

- **TB13.** Nothing new is needed for the result. `seal_base` sets the mark
  for each build of this profile, as a field of the record and as a file
  beside it, before the version is in the store. The build with boots ends in
  the same `seal_base`. A variant is refused (A7), and a layered build too.
  When a later card allows them, both take the mark from the version that
  they stand on, which the code does today.
- **A clone** is an overlay on the disk in the store, and its mark is that of
  the version behind it. `vmlab template push` and `export` take versions of
  the store only. The export of a worktree reads the version behind the disk
  and refuses it (`src/labd/worktree/export.rs`).
- **The test.** One build on made-up files, through the real seal, with a
  `login`. Then: the record and the file are there, also after the record is
  written again. `export` refuses and leaves no file. `push` to a listener on
  127.0.0.1 refuses, and the listener has counted no connection. The export
  of a worktree with a clone refuses. The same push is shown once in #3172
  with the real template.
- **What the mark does not stop:** a user who copies the disk out of the
  store with another tool. No check of vmlab sees that.

### 6. The steps to build it

Each step is one commit with its tests. S fits into one card with others, M
is about one card. All tests use made-up files, and `just ci::check` runs
them. Only TS9 boots macOS.

| Step | What | Test | Size | After |
|---|---|---|---|---|
| TS0 | card #3264: the field `image_key`, the public script, `archive_key.rs` out of the product | in #3264, and section 8 | M | this design |
| TS1 | the rules of A7, the `login` of TB9, the warning of TB2, the release of TB14 | one row for each refusal with its text. The build without a `login` gives the same record as before | S | none |
| TS2 | the build takes 27.3.1: the image of the release, its boot set of six files into the store, the keys from the host configuration | made-up images of both forms. A missing monitor, a changed file, a wrong image, a missing key and a wrong key are each refused by name, and no disk file exists then | M | TS0, #3258, #3259 |
| TS3 | P0: the probe of TB10, the free space, the memory | a host with no render node, one whose probe fails, too little space, little memory | S | TS1 |
| TS4 | the boots: stages, overlays, the judgement of TB6, the new tries, a full disk, a stop | the fake hypervisor ends in each way of the table of section 2. After each: the number of tries, no overlay left, nothing in the store | M | TS1 |
| TS5 | B1: sleep, settling, account, the reports | a fake agent answers with samples and exit codes. The rule of the settling gets the samples of the script's own tests. The search for the password of section 3 | M | TS4 |
| TS6 | B2: login, desktop, keyboard window | the fake display records the keys: the second try, five tries without a login, the window that comes late, the window that never comes | M | TS5 |
| TS7 | the flush policy of TB7 | the device answers a flush while a held sync is open, only with the policy on. A failed real sync does not count as a good boot. A lab VM cannot ask for it | S | TS4 |
| TS8 | the test of the mark of section 5 | itself | S | TS1 |
| TS9 | by hand on helios: one build of 27.3.1 and one of 13.5, two clones of the first, the refusals of #3172, then PRD, manual and the guide of the template skill | the list "Done when" of #3172 | M | all, #3260 to #3262, #3267 |

That is more than one card can hold well: five steps of size M beside TS0.
The recommended cut for #3172 is TS1 to TS3 and TS8 first, then TS4 to TS7,
then TS9. The first two parts need no boot of 27.3.1, so they can start as
soon as #3264, #3258 and #3259 are in `next`. Only TS9 waits for #3262.

`hv/scripts/macos-m1-base.py` stays for the test disks of the cards. Its
steps and those of the module are then two copies. The scripts that run in
the guest are files in `src/template/macos_setup/guest`, which both read
(TS5, card #3275).

### 7. The version

- **TB14. `version` of the template names the release.** It is exactly
  `13.5` or `27.3.1`. The build counter does not need a number in the file:
  it puts its own behind the declared text (`27.3.1.2`), and that is the
  version in the store (card #3274, which corrected this decision: before,
  it allowed a build number in the file too). `--version` may pin the
  release or the release with a number. Any other text is refused with the
  list of the releases. There is no default, since `version` is required. 13.7.8
  has no restore image and is refused as a template.
- **The image must be the image of that release.** The build looks up the
  release in `hv/apple-assets/MANIFEST.toml` (`restore-image` for 13.5,
  `restore-image-27.3.1`), compares the size and, after the check of the
  keys, the SHA-256 of the whole file. When the file is the image of another
  known release, the refusal names both. The function of #3259 for 27.3.1,
  `prepare_by_manifest`, does not check the whole image (note N1 of its
  review). TS2 adds the check.
- **The boot set.** 13.5: the table `BOOT_SET` with four files. 27.3.1: the
  build manifest inside the image names the files of the J274, with a digest
  for each (#3258). It has six files, the four and the two monitors. The
  store must know that a 27.3.1 template needs six: `install_with` checks the
  files by the release that the version names. At a boot vmlab-hv chooses by
  the kernel file, not by the version (#3258).
- **TB15. The restore image may lie outside the template folder.**
  **TF2:** today the build refuses a `source` path that is absolute or that
  leads out of the folder over a link (`src/template/build/assets.rs`). But
  `just apple-assets::link` makes such a link, so a build from a linked
  image is refused. That is concluded from the code and was not run. For
  this one source the path may be absolute or a link. The rule protects
  against a template that takes a file of the user which it does not name.
  Here the file is one of the two images of the manifest, or it is refused.
- **Where the keys are during a build:** only in the memory of the
  supervisor, from the reading of the host configuration to the end of the
  composer. The build writes them into no file, not in the work folder, not
  beside the image and not in the record. So there is nothing to remove. The
  system image is read in place, and no decrypted copy of it is on the disk
  (#3259). The composed disk holds the decrypted system, as the disk of 13.5
  does.

### 8. The keys in the host configuration

- **TB12. One block `image_key` for each encrypted image**, in
  `host { apple { ... } }`, with the release and the name of the image as
  its two labels:

```wcl
import <vmlab-host.wcl>

host {
  apple {
    image_key "27.3.1" "system"     { key = "<44 characters>" }
    image_key "27.3.1" "os-cryptex" { key = "<44 characters>" }
  }
}
```

- **The form.** `key` is the key of the archive: 32 bytes (the size that the
  reader `apple/aea.rs` takes) in base64, so 44 characters. The name of the
  image is one of vmlab's own: `system` for the key `OS` of the build
  manifest, `os-cryptex` for `Cryptex1,SystemOS`. A later image gets a new
  name in the table of the build. The block may stand any number of times.
  The same two labels twice are an error. A release or a name that this
  vmlab does not know is no error, so that a file from a newer script loads.
- **A secret like the other two values.** Optional, no default, a type whose
  `Debug` is redacted. An error of the parser names the labels and the rule
  that is broken, and never the text. The keys are in no log, snapshot,
  template, event or `--json` output, and they do not go to vmlab-hv. A new
  key marks a running lab daemon `host_stale`, as each change of the host
  configuration does.
- **How a key is tied to its image.** The labels say where to look. The image
  itself decides: the header of each archive has a check value that only its
  own key fulfils. So a key under the wrong label, or of another build of the
  same release, is found before one byte of the image is used.
- **The order in P0**, the cheap checks first: the size of the image, the
  build manifest, which images the disk needs and which of them are
  encrypted, a key for each, each key against the header of its archive, and
  then the SHA-256 of the file. 13.5 has no encrypted image and asks for no
  key.

| Case | The words of the refusal |
|---|---|
| no key | `macOS 27.3.1: the image "os-cryptex" is encrypted, and the host configuration has no key for it (host.apple.image_key "27.3.1" "os-cryptex"). Run <script> on a Mac, and see <page of the manual>` |
| wrong key | `macOS 27.3.1: the key in host.apple.image_key "27.3.1" "system" does not open the image "system". It is the key of another image, or the file is damaged: check it with just apple-assets::verify, then run <script> on a Mac` |

  When more than one key is missing, one refusal names them all. `<script>`
  is one constant in the code, which #3264 sets to the path of its public
  script, and a test checks that the file is there.
- **TB16. The key request goes out of the product.** From
  `src/template/archive_key.rs` (#3259) go: the request, its rules for
  addresses and redirects, the folder `keys` beside the image and the reading
  of a key from there. `Keys::of` becomes a look into the host configuration.
  The unwrapping of a key goes too, because the field holds the key itself.
  #3264 may keep the unwrapping as a part of its script or of its tests. If
  its script can only hand over the wrapped form, `image_key` gets a second
  attribute beside `key`, and the unwrapping stays in the product for it. The
  labels and both refusals stay the same. The test: a build
  without a key fails before anything is composed, and the code that sent the
  request is gone, so no part of the build can send one.
- On helios the two keys of #3259 lie in the folder `keys` beside the image.
  #3264 compares with them, puts them into the private host configuration and
  removes the folder.

### What other cards still have to show

| Code | Open point | Card | What changes here |
|---|---|---|---|
| TU1 | Answered: 27.3.1 gets past the key store of the SEP (`reports/card-3262.md`). Without that it stopped at its key store (G1512, `reports/card-3260.md`) | done | nothing, but no build of 27.3.1 before it |
| TU2 | Answered: the login window of 27.3.1 is on the screen (`reports/card-3262.md`) | #3267, #3260 | the times of B2.1 |
| TU3 | Answered: the GPU driver of 27.3.1 runs, and the first login needs it (`reports/card-3262.md`) | #3261 | without it there is no first login |
| TU4 | Answered: the account is made as on 13.5. The first login has seven pages of the setup, updates to turn off and icons to look at, and its window for the keyboard takes the same keys. The rows are TB17 to TB20 | #3262, #3172 | each difference is a row for the release in the module, and 13.5 keeps its own |
| TU5 | Answered for both releases: the account in the same boot as the settling works, at the first try (`reports/card-3275.md`, `reports/card-3172.md`) | #3172 | two boots or three |
| TU6 | Answered: the numbers are in section 4 and in `reports/card-3172.md` | #3262, #3172 | the numbers of section 4 |
| TU7 | 27.3.1 without `pmp_clpc_name` | #3262, #3172 | the warning of TB11 |
| TU8 | G1003, a panic while a program animates. Its cause is not known. B1 and B2 start no such program | a card of its own | the new try is the only answer |
| TU9 | if a clone of 27.3.1 asks for the third cryptex, which the disk does not have (#3259) | #3260 | the composer, and perhaps a third name in `image_key` |

## How to read again

```sh
# Each into an empty directory. Nothing of them is committed.
# T3: the clone and the commands for M1 to M7 are in factory memory
# (entry 644), with the facts, by the rule of the card.
git clone --depth 1 --branch v1.9.9 https://github.com/AsahiLinux/m1n1.git m1n1
git clone --depth 1 https://github.com/AsahiLinux/docs.git docs   # 91f1406b

# M8, M9
wc -l m1n1/proxyclient/m1n1/hv/__init__.py; cat m1n1/src/hv/*.c m1n1/src/hv/*.S | wc -l
grep -n 'SEPFW\|TrustCache\|serial_device\|GXF_CONFIG\|SPRR_CONFIG' m1n1/proxyclient/m1n1/hv/__init__.py
grep -n HCR_E2H m1n1/src/hv/hv.c
grep -n is_template m1n1/proxyclient/m1n1/adt.py
# M10
grep -n 'macOS 13.5' docs/docs/sw/m1n1-hypervisor.md
grep -n 'encrypted\|Boot25' docs/docs/hw/soc/sep.md

# MC10. The documents are read and not kept: none is in the repo.
curl -sSo apfs.pdf https://developer.apple.com/support/downloads/Apple-File-System-Reference.pdf
curl -sSLo aps.pdf https://help.apple.com/pdf/security/en_US/apple-platform-security-guide.pdf
curl -sSLo aps2022.pdf 'http://web.archive.org/web/20230716234859id_/https://help.apple.com/pdf/security/en_US/apple-platform-security-guide.pdf'
sha256sum apfs.pdf aps.pdf aps2022.pdf   # 74c3db58..., b52f6882..., 0e5352e4...
# Text with pypdf, a marker line per page. Then, for TD2 and BD1 to BD9:
grep -c 'No overview available' apfs.txt                      # 47
grep -n 'APFS_FS_UNENCRYPTED\|describes only software' apfs.txt
grep -n 'verifies the seal\|bound to the device\|spih\|only by the hardware UID' aps.txt
grep -n 'spih\|verifies the seal' aps2022.txt                  # no spih
grep -n 'Encrypted at rest\|root_hash' docs/docs/platform/stock-partition-layout.md
# T3 for BD3, BD8 and B6a: the commands are in factory memory, entry 648.

# MC16. m1n1 and docs as above, and the files of W5 at asahi-7.3.4-2.
wc -l m1n1/proxyclient/m1n1/fw/dcp/*.py m1n1/proxyclient/hv/trace_dcp.py \
  m1n1/proxyclient/experiments/dcp.py
grep -n 'ENDPOINTS' -A 18 m1n1/proxyclient/hv/trace_dcp.py        # YD2
# YD1, YD3, YD4: load m1n1.fw.dcp.ipc (uv run --with construct --with
# pyserial) and count the keys of ALL_METHODS by their first letter: 53, 74.
grep -c '^\s*\[[0-9]*\] = ' iomfb_v13_3.c                          # 64
grep -n 'crashes without' iomfb_template.c                        # YD4 d
# YD6, on the Mac m1, names only (awk drops every value on the Mac):
#   ioreg -p IODeviceTree -r -n <node> -d 1 -l -w0 | awk '<name only>'

# MC17. m1n1 and docs are the clones above. The open driver at the pin of
# gs1:GW1, three files:
for f in fw/channels.rs fw/microseq.rs fw/workqueue.rs; do
  curl -sSO "https://raw.githubusercontent.com/AsahiLinux/linux/asahi-7.3.4-2/drivers/gpu/drm/asahi/$f"
done
# YT2, YA4 to YA6
cat m1n1/proxyclient/m1n1/fw/agx/*.py | wc -l; wc -l m1n1/proxyclient/m1n1/trace/agx.py
grep -c '^class DC_' m1n1/proxyclient/m1n1/fw/agx/channels.py        # 11, one of them a catch-all
grep -c '^class StatsMsg_' m1n1/proxyclient/m1n1/fw/agx/channels.py  # 10
grep -o '"magic" / Const(0x[0-9a-f]*' m1n1/proxyclient/m1n1/fw/agx/microsequence.py | sort -u | wc -l  # 23
grep -ci blit m1n1/proxyclient/m1n1/trace/agx.py                     # 0
grep -n 'enum OpCode' -A 11 microseq.rs; grep -n 'enum CommandType' -A 7 workqueue.rs
grep -n 'blit\|preemption\|runtime-PM' docs/docs/sw/agx-driver-notes.md
grep -n 'four groups\|usually used' docs/docs/hw/soc/agx.md
# YT5: on the Mac m1, the registry's view of the two nodes. A filter on
# the Mac prints each property's name and the length of its value, and
# nothing else leaves the Mac.
#   ioreg -p IODeviceTree -r -n sgx -d 1 -w0 | <name and length of each line>
```
