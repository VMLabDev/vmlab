---
slug: phase-macos-m1-ms1
kind: verification
created: 2026-12-08
card: 1727
---

# MS1 of phase macos-m1: the unmodified kernel runs, and the data of DP1

The report of row MC5 of `DESIGN.md`: MN5, the first boots of the
unmodified kernel of macOS 13.5 on the `apple-m1` machine under the stop
mode of P2, MU1 to MU3, MU12, and the snapshot of MR4. The codes are those
of the design. Every fact is *measured* on helios on 2026-12-08, as the
account vmlab, by the checklist F5 (MQ1, MD9), from the restore image that
MC2 fetched.

By V6 and MD10 this report holds names, counts, encodings, addresses of
the model's map and bit numbers. It holds no value of a property of the
tree and no value that the kernel wrote. Per F4 it quotes two single lines
of the kernel's output as evidence: the version line and the panic
message. No Apple binary was disassembled or changed (MD2, MD3). No word
of the guest's code was read: the PC, the registers, the stack and the
kernel's log buffer of the running guest were read through the debug port
of vmlab-hv, as a trace on our model (T8). The traces, the extracted
files, the tools and the screenshots stay on helios under
`/home/vmlab/src/stc/b1727` (F4).

## The result in short

- **MS1 stops, with its cause.** The kernel enters, survives its own
  start, turns its MMU on at EL2, logs its version line, and panics at
  about 279 million instructions in its read-only region setup: the
  property `aperture-count` of `/chosen/lock-regs/amcc` is absent. iBoot
  fills that node, the restore image's tree holds it empty, and no public
  text gives its properties or the memory controller registers that they
  describe. By the card this goes back to the operator (Q1 below).
- **The pass line is not met as written.** The version line is in the
  kernel's log buffer in RAM, not on the serial port: the kernel's console
  is the DockChannel, which the model lacks (MU6). The screen is black at
  the stop (Y1).
- **The approach holds for the CPU so far.** Six registers with no public
  rule were enough for the kernel's start, all stored and marked TR. None
  of the stops was ST1.
- **MR4 holds.** A snapshot of the running kernel restores, and the
  restored kernel runs on to the same stop.

## How it was run

- **F5 steps 1 and 2.** `just apple-assets::link` linked the manifest
  path of the checkout `co/card-1727` to
  `/home/vmlab/apple-assets/macos/13.5/restore.ipsw`. `git status
  --porcelain` was empty and `just ci::apple-assets` passed (37 tests)
  before the work, and again after it (below).
- **The boot set.** A Python script read four members of the image into
  `b1727/set`, mode 0400: `kernelcache.release.mac13g`,
  `Firmware/all_flash/DeviceTree.j274ap.im4p`,
  `Firmware/096-63007-081.dmg.trustcache` and
  `Firmware/all_flash/sep-firmware.j274.RELEASE.im4p`. Their sizes and
  digests agree with MC2.
- **The machine.** `vmlab-hv` built in release from the branch, with a
  description of its own under `b1727/runs/<run>`: `machine = {"apple":
  "j274"}`, `cpu_model = "apple-m1"`, 8 vCPUs, 8 GiB, boot
  `apple_kernel_collection` with the four files and `stop_at_unknown =
  true`, an empty qcow2 of 1 GiB on `apple_nvme` that carries the state of
  a snapshot (`vmstate`), `com1` as the console, the boot framebuffer as
  the display. The log filter was `warn,vmlab_hv_vmm::apple=info`, and
  `VMLAB_HV_BOOT_INSTRUCTIONS=1`.
- **The command line** of the proof runs is `-v serial=3`: a verbose boot
  and the serial console, configuration by MQ5. Runs 6 to 10 tried three
  more words that only choose the console (MU6 below); none turns a check
  off (ST5).
- **The fills of V3 and the check of V4** ran as built by MC4 and #1747:
  47 template properties, 26 written, 3 pending, 42 zeroed; V4 accepts
  the tree, and `/arm-io/i2c4` is absent from it.
- **The final run** is on the commit `24dc85f08` of this branch, built
  from a clean checkout of it.

## The boots

Each run starts from power-on. The count is that of core 0. The other
seven cores ran no instruction in any run: the kernel never got to start
them.

| Run | Rows added before it | Where it stopped | Instructions of core 0 | Host seconds from the entry |
|---|---|---|---|---|
| 1 | none | P2: a write of `S3_4_C15_C10_0` at EL2, MMU off | 26,857 | 0.025 |
| 2 | `S3_4_C15_C10_0` | P2: a write of `S3_4_C15_C10_1` | 26,859 | |
| 3 | `S3_4_C15_C10_1` to `_3` | P2: a write of `S3_6_C15_C3_1` (`SPRR_PMPRR_EL1`) at EL2, MMU on | 75,607,648 | 0.088 |
| 4 | the SPRR registers of m1n1's list | P2: the first read of `SPRR_UMPRR_EL1`, before any write | 273,198,252 | 0.592 |
| 5 to 14 | `SPRR_UMPRR_EL1` in `READ_FIRST` | the panic below, with no output on the serial port | 279,252,515 (run 11) | 0.650 |
| final | the commit `24dc85f08` | the same panic | | 0.647 |

The count of runs 1 to 4 is the one vmlab-hv prints at its exit, which
the stop mode causes at once. The count of the panic was read by a log
line added to a scratch build (below), at the end of the slice in which
the kernel took its trap. **The count at exit is no measure after a
panic**: the final run printed 648,829,799,971 for core 0 after 15
seconds, because the kernel's last loop is counted far faster than real
work. A later stage that ends in a panic must read the count at the trap.

From the entry to the trap the host took 0.65 seconds for about 279
million instructions: about 430 million instructions a second on one vCPU.
Run 11 ran before the `just ci::check` of this branch started, and the
final run beside it; both took the same time.

## The stop: the read-only region needs a fill that no text gives

**What the kernel says.** No panic text reached RAM or the port (see
`gPanicBase` below). The words come from the stack of the panicking
thread: each 64-bit word on it that points at printable bytes was read as
a string, which is data and not code. The format and its arguments:

```
lock-regs: cannot find required property '%s' @%s:%d
aperture-count
amcc_rorgn_ppl.c
```

So the message is `lock-regs: cannot find required property
'aperture-count' @amcc_rorgn_ppl.c`. The kernel then executes its debugger
trap word (the `TRAP_DEBUGGER` of `osfmk/kern/debug.c`, T3), takes it at
EL2 through its own vectors (`ESR_EL2` class 0, `ELR_EL2` the trap), and
stays at one PC with every interrupt masked. Five runs, the final one
among them, show the same strings at the same place.

**What the tree holds.** In the restore image's tree, `/chosen/lock-regs`
has one child, `amcc`, which has one child, `amcc-ctrr-a`. Each of the
three has `AAPL,phandle` and no other property. iBoot fills them on a
real Mac. None of the three is among the 47 properties with the template
flag (MC2), so M9 did not list them.

**What the public texts say.** The published XNU of 13.5 (T3) lists
`osfmk/arm64/amcc_rorgn_ppl.c` and `amcc_rorgn_common.c` in
`osfmk/conf/files.arm64`, and neither file is in the tag. The published
callers (`ml_lockdown_init`, `rorgn_stash_range`, `rorgn_lockdown`) show
only that the kernel reads the bounds of its read-only region at start
and locks it later. No name under `lock-regs` other than the one in the
panic, and no value, is in T1, T2 or T3 as searched here; T4 and T5 were
not searched for it. m1n1 (T2) reads other
properties of `/arm-io/mcc` (`plane-count-per-amcc`, `dcs-count-per-amcc`)
for the chips after the M1, never `lock-regs`. The memory controller
(`mcc,t8103`) is in the "nothing" class of MC2: the model has no device
for it.

**Why this is a stop and not a row.** P2 step 4 makes a stored row from
a register that a trace names. Here the kernel needs the description of
hardware before it touches that hardware: names of properties and their
values (the count of apertures, and very likely the place of the lock
registers in the memory controller). A made-up description would steer
the kernel's writes into a register block that the model would also have
to make up. That is the workaround the card rules out. It goes back to
the operator (Q1).

**A second fill iBoot makes: the panic region.** The kernel also logs
`debug_log_init: Error!! gPanicBase is still not initialized`. By the
published `pe_init.c` the kernel finds its panic region from `/pram`
`reg` and `/chosen` `embedded-panic-log-size`, which iBoot writes. The
restore image's tree has `/pram` with its `reg` and lacks
`embedded-panic-log-size`. Without it a panic writes no text anywhere,
which is why this report reads the stack. A later card can add a V3 row
for it from the published comment (Q2). This card adds no fill.

## The registers: P2, the rows marked TR (MN5, HM4)

Three stops at vendor encodings and one at a read before a write, in runs
1 to 4. Each encoding was looked up in the order of P2 step 2: T1's
register pages and its page of dumps, the published XNU source (no
code for any of them: M5), and the names of m1n1 (`src/cpu_regs.h`,
`proxyclient/m1n1/apple_regs.json`, and its hypervisor's pass-through
list in `src/hv/hv_exc.c`). The Linux and OpenBSD drivers (T4, T5) were
not searched: the registers are written by the kernel's own start, which
no open driver does.

| Row | Encoding | Public name | Public rule | What the trace showed | Mark |
|---|---|---|---|---|---|
| `S3_4_C15_C10_0` | op1 4, C15, C10, 0 | none | none | written at EL2, MMU off, right after `KERNELKEYLO_EL1` and `KERNELKEYHI_EL1` | TR |
| `S3_4_C15_C10_1` | op1 4, C15, C10, 1 | none | none | the same, next | TR |
| `S3_4_C15_C10_2` | op1 4, C15, C10, 2 | none | none | the same, next (seen in run 3, added with the first two) | TR |
| `S3_4_C15_C10_3` | op1 4, C15, C10, 3 | none | none | the same, next | TR |
| `SPRR_PMPRR_EL1` | op1 6, C15, C3, 1 | m1n1 `apple_regs.json` | none | written at EL2, MMU on | TR |
| `SPRR_UMPRR_EL1` | op1 6, C15, C3, 0 | m1n1 `apple_regs.json` | none | read at EL2 before any write; the boot went on with 0 | TR, `READ_FIRST` |

- **The count for DP1:** 6 registers that the model lacked, 0 with a
  public meaning, 2 with a public name. None of the 364 rows of the page
  was a stop: their values were enough. No stop depended on a value that
  was read (ST1): the one read before a write, `SPRR_UMPRR_EL1`, came 38
  ms of host time and about 6 million instructions before the panic, and
  the panic names its own cause.
- **What the code does** (`vmlab-hv-vmm/src/apple/trace_rows.rs`): each
  row stores what is written, on both core types, at EL1 and EL2, and is
  undefined at EL0. Its reset value 0 is vmlab-hv's own (mark D), so the
  stop mode still stops at a read before a write, except for the rows in
  `READ_FIRST`, whose first read the trace has shown. Four more rows of
  m1n1's SPRR list (`SPRR_PMPRR_EL2`, `SPRR_UPERM_SH1_EL1` to `_SH3_EL1`)
  were tried in run 4, never touched, and taken out again: only rows that
  a trace shows are kept.
- **The P2 image:** `p2_z22::the_rows_of_the_trace_keep_what_an_image_at_el2_writes`
  writes each row at EL2 and reads it back. The unit test
  `the_rows_of_the_trace_are_stored_and_stop_at_a_read_before_a_write`
  covers both core types, the levels, the stop mode and `READ_FIRST`. No
  row has behaviour beyond storing, so no other image is new.
- **`SPRR_CONFIG_EL1`** (the core's since Z18, not a row): the kernel
  writes it four times at EL2 (MU2 below). Its last write sets bits 0, 1,
  3, 4, 5, 6 and 7. The core keeps bits 0, 1, 4 and 5 (enable and the three
  locks) and drops 3, 6 and 7, which no public text names. That is a TR
  candidate for MC6 if a later read depends on them. The kernel's lock of
  the register and of the permissions now exercises the parts that
  `gxf.rs` marks D.
- **The registers of the page the kernel touched,** in order: `APSTS_EL1`,
  `APCTL_EL1`, `KERNELKEYLO_EL1`, `KERNELKEYHI_EL1`, `VM_TMR_FIQ_ENA_EL2`,
  `EHID4`, `HID5`, `EHID10`, `EHID20`, `EHID9`, `AMX_CTX_EL1`,
  `AMX_CTL_EL1`, `CYC_OVRD`, `ACTLR_EL12`, `CNTVCT_ALIAS_EL0`, `PMC0`,
  `PMC1`, `PMCR1`, `PMCR0`, `ACC_CFG`, `VMSA_LOCK`: 21, plus the 6 of the
  table, 27 in all. The kernel writes `AMX_CTX_EL1` and `AMX_CTL_EL1`.
  Whether it reads `AIDR_EL1` first is not in the log, which records only
  the Apple registers: an input for MU7 (MC6).

## The devices the kernel asked for that the model lacks

- **`/arm-io/dockchannel-uart`** (no `compatible`, MC2): the first
  accesses to four pages of its two `reg` ranges while the console
  starts, at `0x23d10c000`, `0x23d128008`, `0x23d12c014` and
  `0x23d13401c`. It reads 0 (tier T3), and the kernel does not stop on
  it.
- **The memory controller's lock block** described by
  `/chosen/lock-regs/amcc`: not reached, because the kernel stops on its
  description first. This is the node that goes back to the operator as
  MQ4 asks: here no removal can help, since the kernel requires the node
  and its properties.
- No other address outside the model's devices was touched before the
  stop.

## MU1: the level at the entry

**EL2 with E2H holds.** The kernel ran at EL2 from its first instruction
to the stop: every stop line says EL2, it wrote `VM_TMR_FIQ_ENA_EL2` and
the `_EL12` form `ACTLR_EL12`, which only a kernel at EL2 with E2H uses,
and it took its own trap at EL2 through `VBAR_EL2`. No fault came from the
level of the entry. Whether it would also start at EL1 was not tried.

## MU2: whether iBoot enables SPRR and GXF

**The kernel enables SPRR itself and does not need GXF before the stop.**
A scratch build logged each access of `SPRR_CONFIG_EL1` and
`GXF_CONFIG_EL1`. With the entry state of LE3 (both on), the kernel writes
`SPRR_CONFIG_EL1` twice with the MMU off (on, then off) and twice after it
(on, then on with its locks), all at EL2, and never touches
`GXF_CONFIG_EL1`. Entered with both off (a scratch switch, runs 12 and
14), it writes the same four values (run 14) and reaches the same panic at
the same point (run 12: 280,301,091 instructions, against 279,252,515 in
run 11). So
up to this stop the state that iBoot leaves does not matter. Whether a
guarded call comes later, which needs GXF on, is for MC6. LE3 stays as
built.

## MU3: the lock state of the read-only region

**Partly answered.** Before the stop the kernel writes `VMSA_LOCK` (at
0.088 seconds) and the locks of `SPRR_CONFIG_EL1`. It reads or writes no
CTRR register of the core (`CTRR_*_EL1`, `CTRR_*_EL2`). The first thing
its read-only region code asks for is the description of the memory
controller in `/chosen/lock-regs`, and it stops there. So the state it
expects of the lock registers themselves cannot be measured until Q1 is
answered.

## MU6: the console (with MC2)

- The kernel takes `/arm-io/dockchannel-uart` as its serial console (the
  first accesses above). By the published `pe_serial.c` (T3) a kernel built
  with the DockChannel driver registers it whenever the tree names that
  node.
- With `/defaults serial-device` pointing at `uart0` (row V3n, as m1n1
  writes it) the kernel also sets `uart0` up: a scratch build logged its
  first write (to `UCON`) and its first read (of `UBRDIV`). It sends no
  byte there before the stop.
- The same holds with the published console words added: `debug=0x8`
  (`DB_KPRT` only, the bit that lets serial output through; no `DB_NMI`
  and no `DB_HALT`), `use-legacy-uart=1` (the published switch for
  `uart-1,samsung`), and `no-dockfifo-uart=1`. The tree's `uart0` has
  `boot-console` and the compatible string `uart-1,samsung`, so the
  published code would register it. So the kernel that runs differs here
  from the published source, as m1n1's comment on `serial-device` also
  suggests.
- **The version line is in RAM.** The kernel's log buffer holds the line
  as an argument of a log record, in run 8:

  ```
  Darwin Kernel Version 22.6.0: Wed Jul  5 22:22:52 PDT 2023; root:xnu-8796.141.3~6/RELEASE_ARM64_T8103
  ```

  That is the line of MS1's pass line, logged and not printed on a port
  that the model has.
- Whether bytes reach `uart0` later, from an interrupt-driven drain once
  the kernel's interrupts are on, cannot be seen before the stop. The
  options are in Q3.

## Y1: the screenshot

The native frame of the boot framebuffer at the stop, 1024 by 768, has 0
pixels that are not black (`b1727/y1-final.png`, final run; the same in
run 10). With `-v` the kernel had drawn nothing by the stop. Y1 shows no
boot text at MS1.

## MR4: a snapshot of the running kernel

Run `s1` (`b1727/snap-s1.log`): the machine started paused, ran 0.4
seconds, and was paused with the PC at a kernel virtual address
(`0xfffffe00...`), so after the kernel turned its MMU on. `snapshot_save`
took 2.6 seconds. The machine went on to the panic, at the PC of its last
loop with the strings above on its stack. `snapshot_load` of the early
snapshot took 4.0 seconds and gave back the saved PC and SP exactly. The
restored kernel went on to the same panic, at the same PC, with the same
strings. `quit` ended the process with exit 0. So each try of HM2 can
start from a snapshot of the last good point, as MR4 asks.

## Scratch builds, and what was not committed

Runs 9 to 14 ran a build of the scratch worktree `b1727/dev` with
temporary log lines that are not in any commit: the first access of each
Samsung UART, the instruction count in the warning of an undefined
instruction, each access of `SPRR_CONFIG_EL1` and `GXF_CONFIG_EL1`, and a
switch that leaves SPRR and GXF off at the entry (off unless set). The
snapshot run `s1` used the build of runs 13 and 14, with those lines and
with the four SPRR rows that were taken out afterwards, none of which the
kernel touches. The final run used none of it: it is the commit
`24dc85f08`, built from a clean checkout.

## Whether the approach holds (DP1)

- **For the CPU, yes so far.** The unmodified kernel entered by L2 ran at
  its slid virtual addresses, set its pointer authentication keys, turned on its MMU and SPRR
  at EL2, and ran about 279 million instructions through its early
  platform setup with six stored rows and no ST1. The method of P2 found
  each register in one run.
- **The first hard stop is in the tree, not in the CPU.** iBoot describes
  hardware in properties that the restore image's tree leaves empty, and
  the kernel needs them early. `lock-regs` is the first, and the panic
  region the second. Neither is in V3, and the first is in no public
  text. This kind of stop is not in ST1 to ST6: it is closest to ST1, a
  value that only Apple's code or a real machine gives.
- **Speed is no obstacle at this point:** about 430 million instructions a
  second, and the stop comes 0.65 seconds after the entry.
- **The next card cannot go on without Q1.** MC6 (the CPU under the
  kernel) needs the kernel to run past this point.

## Questions for the operator

- **Q1. `/chosen/lock-regs`.** The options:
  - **O1.** Take the names and values of `lock-regs` from the tree that
    iBoot leaves on a real J274 (MD4, MQ9), as one more fill of V3, and
    a register file for the memory controller's lock block from the same
    machine. Recommended if the reference Mac exists.
  - **O2.** Find the names one panic at a time (each panic names the
    next missing property), give each a value of our own, and put a
    stored register file where those values point. Every part would be
    TR and none rests on a text. Not recommended: it is a workaround that
    the design does not allow.
  - **O3.** Start L1 as a tool (MQ11). It does not help: the m1n1
    hypervisor takes the tree from iBoot (M8), and on this model there is
    no iBoot.
  - **O4.** Stop the path at MS1.
- **Q2. The panic region.** May a later card add the V3 row for `/chosen
  embedded-panic-log-size`, with the form of the published comment in
  `pe_init.c` and a size of our own? It turns no check off, and every
  later stop would then say its panic in RAM. Recommended: yes.
- **Q3. The console.** The kernel's console is the DockChannel. The
  options: model the DockChannel UART (its two register ranges, from T1
  or T4 if either covers it), or wait for the kernel's interrupt-driven
  drain to `uart0` at MS2. Recommended: check T4 for a DockChannel
  driver first, and model it under MN9 (MC7) if one exists.

## F5 step 2 after the work

After the last run, at the commit `24dc85f08` in `co/card-1727`: `git
status --porcelain` was empty, and `just ci::apple-assets` passed (37
tests). Every VM and unit of the work was stopped: no `b1727-*` unit and
no `vmlab-hv` of the work folder runs. The extracted files stay in
`b1727/set`, mode 0400, beside the traces.

## Sources read

T1 (the Asahi pages "System Registers", "System Register Dumps", "SPRR and
GXF", "Memory map", at their head of 2026-12-08), T2 (m1n1 v1.9.9:
`src/cpu_regs.h`, `proxyclient/m1n1/apple_regs.json`,
`proxyclient/m1n1/hv/__init__.py`, `src/mcc.c`), T3 (XNU
`xnu-8796.141.3`, for facts only: `pexpert/arm/pe_serial.c`,
`pe_kprintf.c`, `pe_init.c`, `pexpert/gen/bootargs.c`,
`osfmk/arm/arm_init.c`, `osfmk/kern/debug.c`, `osfmk/arm64/amcc_rorgn.h`,
`osfmk/arm64/machine_routines.c`, `osfmk/conf/files.arm64`,
`osfmk/console/serial_protos.h`; nothing copied), T8 (the traces of the
runs above). Nothing of them is copied here beyond names and the two
lines of the kernel's output.

## Addendum (card DQ2, #1765): the panic text in the panic region

Q2 was answered yes (MD12). Row V3o of `DESIGN.md` now fills the panic
region, and the kernel's panic at the MS1 stop is text in RAM.

- **What the row fills.** By the published `pe_init.c` (T3) the kernel maps
  its panic region at the base of `/pram` `reg` with the length of
  `/chosen` `embedded-panic-log-size`, a 32-bit integer, and iBoot fills
  both. The restore image's tree holds `/pram` `reg` as zeros, which the
  report above did not say, and lacks the size. So the row fills both: the
  region is 64 KiB right below the framebuffer, and `mem_size` now ends at
  its base. The size is ours: four of the kernel's 16 KiB pages for the
  header, the panic string, the backtraces and the list of loaded
  extensions. No check is turned off (ST5), and `lock-regs` stays unfilled
  (MD11).
- **The run.** F5 on helios on 2026-12-08, as the account vmlab, at the
  commit `8d67a4c7f` of the branch `card-1765`, in the checkout
  `b1765/co`. The boot set was read from the image as in the runs above,
  into `b1765/set`, mode 0400. The release build of vmlab-hv ran the
  description of the final run above (8 vCPUs, 8 GiB, the four files,
  `stop_at_unknown = true`, `-v serial=3`), without the disk. The fills
  gave 47 template properties, 28 written by V3 (26 before the row), 3
  pending and 42 zeroed. The machine started paused, the region read as
  zeros, the machine ran for 3 seconds and was paused, and the region was
  read through the debug port of vmlab-hv.
- **What the region holds.** The kernel took the same debugger trap as
  in the runs above. 538 bytes of the 64 KiB region are not zero. At offset
  `0xa1` the panic text starts, 522 bytes up to its first zero byte. Its
  first line is the panic reason:

  ```
  panic(cpu 0 caller <address>): lock-regs: cannot find required property 'aperture-count' @amcc_rorgn_ppl.c:185
  ```

  It agrees with the message that the report above read from the stack,
  with the line number added. The caller's address is a slid kernel
  address and is left out here. No other line of the region was read out.
- **F5 step 2.** `git status --porcelain` was empty, and `just
  ci::apple-assets` passed (37 tests), before the work and after it. No
  `vmlab-hv` of the work folder runs. The extracted files and the scripts
  stay on helios under `/home/vmlab/src/stc/b1765`.

## MS1b (card #2684): the lock-regs fill, the lock block, and the next stop

Q1 was answered O1 (overseer mails 1551, 1736, 1737, 1746): take the names
and values that iBoot leaves on a real M1. The reading is of m1
(MacBookPro17,1, board J293, accepted in place of a J274 with the rework
risk the design names), under macOS 26.6 (25G72), with `ioreg`, the
`/chosen/lock-regs` subtree only, on 2026-12-17. Its values are register
offsets, masks and limits of the memory controller, no identity value, so
they stand in the code and here. A reading from a 13.7.8 boot is to check
them later.

- **The fill (V3p).** 22 rows in the boot stage
  (`vmlab-hv-vmm/src/apple/macos_tree.rs`): the 11 properties of
  `/chosen/lock-regs/amcc` (`aperture-count` 1, `aperture-phys-addr`
  `0x2_0000_0000` as 64 bits, `aperture-size` `0x104000`, `plane-count` 4,
  `plane-stride` `0x40000`, the broadcast register at `0x10000c` with mask
  and value 1, the cache status at `0x1c00` with mask `0x1f` and value 0)
  and the 11 of `amcc-ctrr-a` (the lower limit at `0x680` and the upper at
  `0x684`, both mask `0xffffffff`, the enable at `0x688` and the lock at
  `0x68c`, both mask and value 1, `page-size-shift` 14), each a 32-bit
  integer but the aperture's address. The values live once, in
  `vmlab_hv_devices::apple::amcc::M1`, which both the rows and the machine
  read. The 26.6 tree's `amcc-ctrr-b` to `-d`, which have only a name and
  which the 13.5 file lacks, are not added. On the 13.5 file the fills now
  write 50 properties (28 before), with 3 pending and 42 zeroed as before.
- **The lock block.** `vmlab-hv-devices/src/apple/amcc.rs`, placed at the
  aperture, `0x104000` bytes. Each of the four planes keeps what is written
  to its lower and upper limit, enable and lock, and a plane whose lock
  holds the lock value drops every later write of those four until a
  reset. The cache status reads the value of the fill and drops a write.
  The broadcast register keeps what is written and does nothing else. Any
  other offset reads 0, drops a write and is logged on its first access.
  The block is in the machine's snapshot as a section that older snapshots
  lack (it resets). Every part is TR (MN5, HM4): no public text describes
  these registers.
- **The tests.** Unit tests on a made-up layout (`amcc/tests.rs`: storing,
  the lock, the cache status, the broadcast register, an unnamed offset,
  the snapshot) and on a made-up tree (`macos_tree/tests.rs`: the 22 rows
  and their sizes, the phandle kept, no node made). At S1 the test kernel
  of MC3 prints both nodes as the boot stage filled them and drives plane
  1 of the block: the lower limit keeps what was written before the lock
  and drops the write after it, and the cache status reads 0 after a write
  (`s1_apple_macos.rs`). No value of an Apple file is in a test.

### The boot

F5 on helios on 2026-12-17, as the account vmlab, in the work folder
`b2684`. `git status --porcelain` was empty and `just ci::apple-assets`
passed (38 tests) before the work. The four members of the restore image
that MS1 names were read into `b2684/set`, mode 0400. The release build of
vmlab-hv at the commit `bba9987b1` ran the description of MS1's final run:
`apple-m1`, 8 vCPUs, 8 GiB, the four files, `stop_at_unknown = true`, `-v
serial=3`, no disk. The machine ran 10 seconds and was paused, and the
registers of core 0 and the panic region were read through the debug port
(T8). The same result came from the run at the commit `9e1cfdf52`, which
has the same code of vmlab-hv.

- **The lock-regs panic is passed.** The kernel reads the lower and the
  upper limit of each of the four planes, eight reads, once each, and
  makes no other access to the block: no write, no read of the enable, the
  lock or the cache status, no write of the broadcast register. Each read
  is before any write and returns the reset value 0, since no iBoot
  programmed the block. The panic on `aperture-count` at
  `amcc_rorgn_ppl.c:185` does not come.
- **The next stop.** 38.7 ms of host time after the first of those reads
  the kernel panics, takes its debugger trap at EL2, and stays in its last
  loop at `virt_base + 0x25e7f34` with every interrupt masked, waiting for
  a debugger that does not come. Core 0 alone ran: the other seven ran no
  instruction. The panic text in the panic region of V3o, its first line
  with the two times left out:

  ```
  panic(cpu 0 caller <address>): Non-monotonic time: dispatch at <dispatch>, runnable at <runnable> @sched_prim.c:3723
  ```

  The kernel's scheduler found a thread made runnable at a time later than
  the time it dispatched it. `<dispatch>` is the machine's 24 MHz counter
  about 0.65 seconds after the entry. `<runnable>` equals the reset value
  of the row `CNTVCT_ALIAS_EL0` (`S3_4_C15_C10_6`) of the E core, which
  `rows.rs` takes from the Asahi page "System Register Dumps" (W1): a
  stored read-only row that holds the moment of that dump and never counts.
  Core 0 touches the same 27 Apple registers as in MS1,
  `CNTVCT_ALIAS_EL0` among them, and no other.
- **After the trap** the kernel's panic code reads offset `0x40090` of
  eight blocks, `0x2_1004_0000` to `0x2_1034_0000` and `0x2_1104_0000` to
  `0x2_1134_0000`, one per core, which no device decodes (they read 0).
  The panic text then lists each core's last instruction as 0. They come
  after the stop and do not cause it.
- **The cause, checked by a scratch build.** A build of the scratch clone
  `b2684/dev`, not committed, where reads of `CNTVCT_ALIAS_EL0` and
  `S3_4_C15_C10_5` return the machine's counter, passes this panic. That
  run stops about 2.9 seconds of host time after the first lock-regs read
  at a later panic, a kernel data abort (`ESR` class data abort from the
  current level, a translation fault at level 1) at address 0. Before it
  the kernel also touches `AMX_STATE_T` and `S3_5_C15_C10_1`, two rows of
  the page that did not stop it. It is named here as the input of the next
  card, not analysed.
- **The CPU rows.** No P2 stop: the stop mode found no new register before
  the panic (ST1 none).

### F5 step 2 after the work

After the last run, at the commit `760da5527` in `co/card-2684` (the
boot's code with rustfmt applied): `git status --porcelain` was empty, and
`just ci::apple-assets` passed (38 tests), alone and inside `just
ci::check`, which exited 0. No `vmlab-hv` of the work folder runs. The extracted files, the
traces, the scripts and the scratch clone stay on helios under
`/home/vmlab/src/stc/b2684`.

### Questions for the operator

- **Q4. The counter alias.** `CNTVCT_ALIAS_EL0` is a stored row with the
  frozen value of a dump, and the kernel of 13.5 takes it as a time. The
  options:
  - **O1.** Make the row read the machine's counter, as m1n1's name for it
    says it is an alias of `CNTVCT_EL0`, in a card of MC6 (the CPU under the
    kernel), marked TR, with the data abort above as that card's next stop.
    Recommended: the scratch build shows that it is enough for this panic.
  - **O2.** Leave the row, and stop the path here.
  Whether `S3_4_C15_C10_5`, which has the same dump value and no public
  name, is the physical alias is not shown: the kernel did not read it
  before this stop.
- **Q5. The limits that iBoot programs.** The kernel reads the CTRR limits
  of each plane before it writes them. On a real Mac iBoot has most likely
  programmed them by then (*from memory*), and the reading of the tree does
  not hold their values: they are registers, not properties. Here they
  read 0, and the kernel goes on. The options:
  - **O1.** Keep 0 until a trace shows a check that depends on them, and
    then ask again. Recommended.
  - **O2.** Let the boot stage program limits of its own from the layout of
    the kernel collection. Not recommended: no public text says which
    region iBoot covers, so the values would be made up.
- **Q6. The 13.7.8 reading.** The fill is the 26.6 reading. When the
  reading from a 13.7.8 boot comes, a difference in any of the 22 values
  is one change of `amcc::M1`; the tests do not depend on the values.
