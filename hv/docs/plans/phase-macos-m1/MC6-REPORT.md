---
slug: phase-macos-m1-mc6
kind: verification
created: 2026-12-17
card: 2695
---

# MC6 of phase macos-m1: the counter alias counts, and the next stop of the 13.5 boot

The report of card #2695, the first part of row MC6 of `DESIGN.md` (the
CPU under the kernel). It follows MS1b (`MS1-REPORT.md`, card #2684) and
the operator's answers to Q4 (O1: `CNTVCT_ALIAS_EL0` reads the machine's
counter) and Q5 (O1: the limit registers of the lock block stay 0 until a
trace shows a check that depends on them). Every fact is *measured* on
helios on 2026-12-17, as the account vmlab, by the checklist F5, in the
work folder `b2695`.

By V6 and MD10 this report holds names, counts, encodings, offsets and
the model's addresses. It holds no value of a property of the tree and no
value that the kernel wrote. It quotes short lines of the kernel's own
output as evidence. No Apple binary was disassembled or changed (MD2,
MD3). No word of the guest's code was read: the registers, the panic
region and the kernel's log buffer of the running guest were read through
the debug port of vmlab-hv, as a trace on our model (T8), and the open XNU
source of 13.5 (T3) for facts. The extracted files, the runs and the
tools stay on helios under `/home/vmlab/src/stc/b2695` (F4, C2).

## The result in short

- **The counter alias counts.** `CNTVCT_ALIAS_EL0` (`S3_4_C15_C10_6`)
  reads the machine's counter as `CNTVCT_EL0` does, and the panic
  `Non-monotonic time` of MS1b is gone.
- **The pass line of MC6 holds.** With the stop mode on, the kernel goes
  past its memory setup: its log has `pmap_startup()`, `vm_page_bootstrap`
  and `VM bootstrap done` at 0.35 s of its own time, then the
  initialisation of its subsystems, the start of the corecrypto kext and
  IOKit's first matching. The stop mode stopped nowhere (no P2 stop).
- **The next stop is a kernel data abort at address 0** inside IOKit's
  start, about 3.7 s of kernel time into the boot. Its cause is not found:
  no register access, no device access and no undefined instruction comes
  between the last new register at 0.04 s and the fault, so P2 has nothing
  to look up, and naming the faulting function needs the kernel's symbols
  or its code (Q7).
- **MR5: no GXF entry yet.** The core counts `genter`, `gexit` and the TLB
  flushes they cause (new). Up to this stop the kernel runs no `genter`:
  0 entries per second.
- **The bench rows do not move** within the noise of helios (below).

## The counter alias (Q4, O1)

`apple::cpu::CNTVCT_ALIAS` is a behaviour of the register hook of
`apple-m1`: a read returns the machine's counter, with `CNTVOFF_EL2` taken
off outside the regime of EL2 (`State::host`), the rule by which the core
reads `CNTVCT_EL0`. It is read-only (a write is undefined, as the page's
`Ro` row was), at EL1 and EL2, and not at EL0, where the hook answers no
Apple register. The row stays in `rows::M1_ROWS`, the table of the page,
and its stored value is no longer read. Mark TR: the source is m1n1's name
for the encoding (W2), the trace of MS1b, and the operator's answer.

`S3_4_C15_C10_5`, which the page gives the same value and no name, stays a
stored row: the kernel did not read it up to this stop.

The test `the_counter_alias_reads_the_machine_counter_with_the_virtual_offset`
(`apple/cpu/tests.rs`) drives the hook with made-up counts and a made-up
`CNTVOFF_EL2` on both core types: the whole count at EL2, the offset
behind at EL1, a count that moves, the wrap of an offset past the count,
no write, nothing at EL0, no stop in the stop mode, and no row on the CPU
of the bring-up. The table test of the page's rows reads the alias as the
machine's counter.

## How it was run

F5 on helios, as vmlab. Before the work: `git status --porcelain` of the
card's checkout was empty and `just ci::apple-assets` passed (38 tests).
The four members of the restore image that MS1 names were read from
`/home/vmlab/apple-assets/macos/13.5/restore.ipsw` into `b2695/set`, mode
0400, in a folder of mode 0700. The release build of vmlab-hv of the
card's commit ran MS1's description: `apple-m1`, 8 vCPUs, 8 GiB, the four
files, `stop_at_unknown = true`, the command line `-v serial=3`, no disk.
Each run went 10 seconds (90 with the interpreter) and was paused, and the
registers, the panic region and the kernel's log buffer were read through
the debug port. The log buffer was found by a search of RAM for the
version line, as in MS1.

| Run | What differs | Result |
|---|---|---|
| r1, r2 | the card's first commit | the data abort |
| r3 | `io=0x1f` added (IOKit's log flags, a log only) | the same, no new line in the log |
| r4 | the command line `-v` alone | the same |
| r5 | 1 vCPU | the same |
| r6 | `VMLAB_HV_JIT=0`: the interpreter, no compiled code | the same, 11.1 s of host time to the fault |
| m1, m2 | the build with the GXF counters, JIT and interpreter | the same; 0 GXF entries |

The kernel's slide is random in each run. The fault's PC, its return
address and the panic's caller stand at the same offsets from `Kernel
text exec base` in every run.

## The stop: a kernel data abort at address 0

The panic text, its first line with the addresses left out:

```
panic(cpu 0 caller <address>): Kernel data abort. at pc <pc>, lr <lr> (saved state: <address>)
```

- **The fault.** `ESR` `0x96000005`: class `0x25`, a data abort from the
  current level, a read, a translation fault at level 1. `FAR` 0. `x0`,
  `x1` and `x19` to `x22` are 0. The PC is `Kernel text exec base +
  0x719f8c`, its return address `+ 0x714058`. The thread is a kernel
  thread of the kernel task (pid 0) that started from a continuation, with
  18 frames. The panic lists six loaded kexts, all `com.apple.kec.*` (the
  last started is `com.apple.kec.pthread`). `mach_absolute_time` is about
  3.7 s; on the host the fault comes 2.97 s after the first lock-regs read
  with the JIT and 11.1 s after it with the interpreter.
- **Where in the boot.** The kernel's log, after MS1b's last line:
  `corecrypto_kext_start completed sucessfully`, then six lines `Matching
  service count = 0`, then the panic. By T3 that line is IOKit's
  `IOService::catalogNewDrivers` (`iokit/Kernel/IOService.cpp`): a table
  of drivers is given to the catalogue and no registered service matches
  it yet. By T3's `kernel_bootstrap_thread` (`osfmk/kern/startup.c`) this
  is inside `PE_init_iokit`, before `machine_lockdown` and `bsd_init`. The
  kexts of the boot collection that would match the platform are not
  loaded yet.
- **The trace.** Core 0 alone runs, as in MS1b. Its Apple registers, in
  the order of their first access: `APSTS_EL1`, `APCTL_EL1`,
  `KERNELKEYLO_EL1`, `KERNELKEYHI_EL1`, `S3_4_C15_C10_0` to `_3`,
  `VM_TMR_FIQ_ENA_EL2`, `EHID4`, `HID5`, `EHID10`, `EHID20`, `EHID9`,
  `AMX_CTX_EL1`, `AMX_CTL_EL1`, `CYC_OVRD`, `ACTLR_EL12`,
  `CNTVCT_ALIAS_EL0`, `PMC0`, `PMC1`, `PMCR1`, `PMCR0`, `ACC_CFG`,
  `SPRR_PMPRR_EL1`, `VMSA_LOCK`, `SPRR_UMPRR_EL1`, `S3_5_C15_C10_1`,
  `AMX_STATE_T`: 27 registers, the last first touched 0.04 s after the
  first lock-regs read. From then to the fault (2.9 s with the JIT) there
  is no first access to an Apple register, no access to an address that
  no device decodes, no undefined instruction and no stop. After the
  fault the panic code reads offset `0x40090` of the eight blocks named
  in MS1b, as before.
- **The cause: not found.** P2 starts from an access that the trace names
  (step 1) and looks up its name and rule (step 2). This stop has none:
  every register the kernel touched before it is a row of the page, a row
  of MS1 (TR) or the alias above, and the only row whose value is ours and
  that the kernel read before writing it is `SPRR_UMPRR_EL1` (0, read at
  MS1's stop 4). It is not shown whether the fault depends on any value
  read (ST1) or on a property of the tree. A JIT fault is ruled out (run
  r6). To go on, a card must know which value was 0 and where it came
  from. The trace that vmlab-hv gives (the registers at the stop, the
  panic's frames, the kernel's log) does not say it, and naming the
  function at the PC takes the kernel's symbol table or its code, which
  this phase does not read (MD2). That is Q7.

## The rows (HM4)

No new row: no register was found by the trace. The parts marked TR are
the six rows of `trace_rows.rs` (MS1), the memory controller's lock block
(`vmlab_hv_devices::apple::amcc`, MS1b), and now the counter alias.

## MR5: the guarded level and the TLB

`Cpu` of `vmlab-hv-tcg-aarch64` counts the `genter` and `gexit` that ran
(`gxf_entries`, `gxf_exits`) and the flushes of the whole TLB that their
change of the level caused (`gxf_flushes`), and the MMU counts every flush
(`Cpu::tlb_flushes`). A machine run with `VMLAB_HV_BOOT_INSTRUCTIONS`
prints them at its end for each vCPU that entered GXF. The image test of
SPRR (`the_sixteen_values_of_sprr_give_...`) checks the counts: each fault
at GL1 returns through a `gexit` that stays at GL1, beside the `gexit` of
each entry, and only the changes of the level flush (two per entry).

In the boot up to this stop the kernel ran **no** `genter`: 0 entries in
3.7 s of kernel time in run m1 (the JIT, to the fault), and none in the
first 3 s of host time of run m2 (the interpreter, 360,722,165
instructions of core 0, past the memory setup). The machine prints the
counts of a vCPU only when it entered GXF, and neither run printed them. The kernel of T8103 is built
with its page table monitor (`XNU_MONITOR`, T3
`pexpert/pexpert/arm64/board_config.h`), and its memory setup ran without
an entry. That agrees with a monitor that the kernel calls directly until
`machine_lockdown` (*from memory*, not checked), which comes after this
stop. So the rate, and with it the choice of MR5 (a TLB that holds both
levels), is for the card that passes `machine_lockdown`. Each change of
the level flushes the TLB today.

## MU7, MU8, MU9

- **MU7.** The kernel writes `AMX_CTX_EL1` and `AMX_CTL_EL1` and reads
  `AMX_CTL_EL1` and `AMX_STATE_T` at its start, and runs no AMX or page
  compression instruction up to this stop (no undefined instruction).
  Whether it asks `AIDR_EL1` first is not shown. Open.
- **MU8, MU9.** No failed authentication was seen up to this stop. Open.

## The bench

The card changes what every aarch64 core runs in two places: a counter
in `Mmu::flush`, and three counters of `Cpu` beside the GXF instructions,
which no open guest runs. The counter alias is a branch of the register
hook of `apple-m1` only. The aarch64 boot row (`debian-13` on `virt`)
did not run: its inputs are not on helios, as in Z6. The flat aarch64
rows (`bench/run.py --arch aarch64 --vcpus 1`) ran on helios at a load
average of 3.7 to 7, from release builds of `next` at `7916df37f` (base)
and of this card at `7bef4fa68` (branch), alternating, each in a worktree
of its own under `b2695` so that no history of the checkout changed. The
medians of each row, in seconds:

| Backend | Row | base | branch |
|---|---|---|---|
| JIT | `scalar_loop_300000000` | 0.0260, 0.0260 | 0.0259, 0.0260 |
| JIT | `coremark_algorithms_1000` | 0.0810, 0.0802 | 0.0812, 0.0814 |
| interpreter | `scalar_loop_300000000` | 2.449, 2.434, 2.472, 2.488, 2.471, 2.491 | 2.480, 2.499, 2.594, 2.532, 2.470, 2.511 |
| interpreter | `coremark_algorithms_1000` | 1.910, 1.927, 1.944, 1.909, 1.915, 1.916 | 2.039, 1.973, 1.937, 1.934, 1.979, 1.969 |

The JIT rows, which a machine runs, are the same. The interpreter rows of
the branch are 1 to 3 % slower in their medians. A third build, the
card's first commit `37c361fb1`, has the core of `next` unchanged (it
changes only `vmlab-hv-vmm`, which this bench does not build), and in the
same rounds it gave 2.410 and 2.462 s and 1.966 and 1.906 s: the spread
of identical code on helios at this load covers the difference. No
compiled-code path changed. A quieter host could settle the interpreter
rows; they are not a row that a machine runs by default.

## F5 step 2 after the work

After the last run and the bench, at the commit `b13a6ec73` in the card's
checkout: `git status --porcelain` was empty and `just ci::apple-assets`
passed (38 tests). No `vmlab-hv` of the work folder runs, and the bench's
worktrees are removed. The extracted files, the runs and the tools stay
under `/home/vmlab/src/stc/b2695`. The result of `just ci::check` on the
card's last commit is in the card's report.

## Questions for the operator

- **Q7. A stop that the trace does not name.** The data abort at address 0
  touches no register and no device, so P2 cannot find its cause, and the
  fault's PC can be put to a function of the open source only with the
  kernel's symbols or its code. The options:
  - **O1.** A card that adds a guest trace to vmlab-hv: on an exception of
    a chosen class, the last N block addresses that the vCPU ran and the
    addresses and values of its last N loads, kept as offsets from the
    kernel's base (T8, no word of code read). It shows where the 0 was
    loaded from: the device tree's copy, a register's value, or a heap
    object. Size M. Recommended: it stays inside MD2 and serves each later
    stop of this kind.
  - **O2.** Allow a card to read the names of the kernel collection's
    symbol table, and no code, to name the function at the PC and its
    callers, and then read that function in the open source (T3). This
    is content of an Apple file beyond MQ2 and MQ9, so only the operator
    can allow it.
  - **O3.** Stop the path at this stop.
- **Q4 and Q5** are answered and done: the alias counts (this card), and
  the limits of the lock block read 0, which this boot went past.

## Sources read

T3 (`xnu-8796.141.3`), for facts only: `iokit/Kernel/IOService.cpp`
(`catalogNewDrivers`), `osfmk/kern/startup.c` (the order of the
bootstrap), `pexpert/arm/pe_init.c` (`PE_init_iokit`),
`iokit/Kernel/IOStartIOKit.cpp`, `iokit/IOKit/IOKitDebug.h` (the `io`
flags), `pexpert/pexpert/arm64/board_config.h` and `makedefs/MakeInc.def`
(`XNU_MONITOR` of T8103). W2 for the name of the alias. Nothing was
copied.
