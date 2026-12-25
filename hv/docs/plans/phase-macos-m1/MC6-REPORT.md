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
the level flushed the TLB until MS5k (card #2916) measured the rate and
gave each guarded state its own entries. The image test now asks for no
flush at a change of the level.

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

# MC6b: the guest trace, the cause of the data abort at 0, and the next stop

The report of card #2702, which follows the operator's answer to Q7 (O1:
build a guest trace that reads no Apple file content, then use it on the
stop above). Every fact is *measured* on helios on 2026-12-17, as the
account vmlab, by the checklist F5, in the work folder `b2702`, with the
release build of vmlab-hv of the card's commits and the boot set and the
description of MC6 above.

By V6 and MD10 this section holds names, counts, offsets and the kernel's
own output lines. It holds no value of a property of the user's tree
except where it says that a value the kernel read was 0, and no word of
the guest's code. No Apple binary was disassembled or changed (MD2, MD3):
the trace records the addresses and the values that the running guest
loads and stores, and the names below are strings that the guest itself
read while it ran, set beside the open XNU source of 13.5 (T3). The trace
lines stay on helios under `/home/vmlab/src/stc/b2702` (F4, C2).

## The result in short

- **The tool is in.** `vmlab-hv --trace <spec>` keeps, for each emulated
  aarch64 vCPU, rings of the last block starts, loads and stores, and
  writes them to the run's log at a chosen exception (class, FAR, PC) or
  at a chosen block start. `hv/docs/guest-trace.md` says how to use it.
- **The cause of the data abort at 0 is named.** The kernel's NVRAM
  service read a bank size of 0 from `/chosen` `nvram-bank-size`, made its
  handler of the store without an image, and then read the first byte of
  that absent image. Our fills left the NVRAM properties of the tree as
  the file has them (V3g was pending).
- **The change.** V3g fills an empty NVRAM store of ours: the bank's size,
  the number of banks, the bank in use and the image of the bank. Mark TR.
  The data abort is gone.
- **The next stop is a panic of AppleImage4**, 3.30 s of kernel time into
  the boot: `failed to read boot nonce hash: secure boot level = 0: 2`. The
  kext looks for a property of the boot manifest in
  `/chosen/manifest-properties` and does not find it. That is the boot
  manifest of B3 and ST3, so it is a question for the operator (Q8), and
  this card changes nothing for it.

## The tool

The trace is `vmlab_hv_tcg_aarch64::trace`: three rings per vCPU (block
start addresses, loads, stores, each access with its address, size and
value and the number of its block) and two triggers. The exception
trigger matches a synchronous exception by its class, its FAR and its PC,
each optional. The block trigger (`at`, `span`) matches a block that
starts at a place, for a stop that is no exception. `watch` gives a line
for each store to a place. Addresses and values that fall in a segment of
the kernel collection are written as `<segment>+<offset>`, so runs with
different slides compare. The apple machine names the seven segments at
each boot.

On, the CPU keeps every access and runs one block per dispatch, without
chaining and superblocks, under the JIT and the interpreter alike. Off,
it costs a test of an `Option` per dispatched block and nothing in
compiled code. The tests run a made-up guest (a loop, a store of 0 into a
cell, a load of the cell, a load through the 0) under the interpreter and
the JIT and compare the lines of both: 6 tests in
`vmlab-hv-tcg-aarch64/src/trace/tests.rs`, one of the regions in
`apple/kernel_collection/tests.rs`, and the parse of `--trace` in
`vmlab-hv/src/main.rs`. With the trace on, the 13.5 boot reaches the data
abort after about 18 s of host time, against 3 s without it.

The first form of the tool had the exception trigger only. The next stop
below is a panic, and a spec of `class=0x3c` wrote nothing: this kernel's
panic does not run a `BRK`. It traps with an undefined instruction (class
`0x00`) inside `panic`. The block trigger was added for that: the caller
address of the panic text, less 4, with a span.

## The runs

| Run | Build | Trace spec | Result |
|---|---|---|---|
| t1 | `c33a22c88` | `class=0x25,far=0`, rings of 256, 256 and 128 | the data abort, the rings written once |
| t2 | `c33a22c88` | `class=0x25,far=0,blocks=6000,loads=12000,stores=6000` | the same, 18,000 accesses over 12,657 blocks |
| n1 | `96d2130aa` (the V3g fill) | none | no data abort, the panic of AppleImage4 |
| n2 | `96d2130aa` | `class=0x3c` | the panic, nothing written (no `BRK`) |
| n3 | `06d984c67` | `at=__TEXT_EXEC+0x1247e08,span=0x80,blocks=20000,loads=40000` | the rings at the block that calls `panic` |

## The cause of the data abort at 0

**The faulting block** starts at `__TEXT_EXEC+0x719f68` and is entered
from `+0x719ed4`, which a virtual call reaches through the fourth slot of
the object's table (`__DATA_CONST+0x130950`). Its last loads, in order:

| Block at | Load | Value |
|---|---|---|
| `+0x719ed4` | 8 bytes at object + `0x38` | 0 in the low half, `0x800` in the high half |
| `+0x719ed4` | 8 bytes at object + `0x40` | 0 |
| `+0x719f68` | 8 bytes at object + `0x30` | 0: the pointer |

The next access reads through that pointer: FAR 0. The object is a heap
object whose first word points at `__DATA_CONST+0x130938`.

**Where the 0 came from.** Run t2 holds every access to the object from
its allocation to the fault. The allocator finds the block zero (loads of
zeros over object + 0 to `0x5f`). Then one block stores the table pointer
at + 0, `0x800` as 4 bytes at + `0x3c` and two pointers at + `0x20` and +
`0x48`. Then three stores of 4 bytes write 0 at + 8, + `0xc` and +
`0x10`. There is **no store to + `0x30`**: the pointer is the zero of the
allocation, never set.

**Which function, by T3.** The loads between those stores name it. Before
each of the three stores of 0 the kernel reads a name string from its own
text and then 4 bytes from the copy of the device tree:

| Order | Name that the kernel reads | Value read from the tree | Stored at |
|---|---|---|---|
| 1 | `nvram-bank-size` | 0 | (a local) |
| 2 | `nvram-proxy-data` | (looked up, no bytes read) | |
| 3 | `nvram-bank-size` | 0 | object + 8 |
| 4 | `nvram-bank-count` | 0 | object + `0xc` |
| 5 | `nvram-current-bank` | 0 | object + `0x10` |

That is `IODTNVRAM::initImageFormat` and
`IODTNVRAMFormatHandler::getNVRAMProperties` of T3
(`iokit/Kernel/IONVRAM.cpp`), which read these names from `/chosen` in
this order, and the object is the `IONVRAMCHRPHandler` of
`iokit/Kernel/IONVRAMCHRPHandler.cpp`: its constructor sets the size of
the common partition to `0x800` and nothing else, and the fourth virtual
function of the handler's class is `unserializeVariables`. By that source
`IONVRAMCHRPHandler::init` makes the image (`_nvramImage`) only when the
image of the tree is not null and its length is not 0, and it accepts a
length of 0 when the bank size is 0 too. `unserializeVariables` then
takes the common partition (offset 0, size `0x800`, not 0) and reads the
first byte of `_nvramImage` + 0. The three loads of the table above are
its two region records and `_nvramImage`. The trace and the source agree
in every access.

**So the cause** is a property of ours and not a device: the kernel got a
bank size of 0 from `/chosen` `nvram-bank-size` in the filled tree. A
loader gives the kernel a bank of the size it names. Our fills had a
pending row for `nvram-proxy-data` (V3g, MC8) and no row for the three
numbers, which MC2 had listed as the likely names. Whether the 0 is the
file's own value or the zero that the fills write over a template
property was not told apart: either way the loader writes it.

## The change

`macos_tree::FILLS`, class V3g, now writes four properties of `/chosen`
together, whether the tree has them or not: `nvram-bank-size`,
`nvram-bank-count`, `nvram-current-bank` and `nvram-proxy-data`, and
`nvram-total-size` where the tree has it. The values are an empty store
of ours, `apple::nvram`:

- one bank of `0x10000` bytes, bank 0 in use;
- the image in the form that the kernel's reader checks, by T3: the
  store's header named `nvram` with its header checksum, an Adler-32 of
  the rest of the bank and a generation, then the partitions `common` and
  `system` with no variable (zeros).

Mark **TR**, with T3 for the form. Ours, and not a reading of a real
machine: the size of the bank and of the partitions, one bank, and the
signature bytes of the headers, which the kernel's reader does not check
(*from memory*). No hardware was added: there is still no flash chip and
no SPI controller (H7), so the kernel has the tree's copy alone, which is
the first half of MU10. The store is new at each boot. Keeping it with
the machine's state is MC8.

This is no setting that turns a check off (ST5): the store is empty, and
it holds no variable such as `boot-args`.

Tests: `apple/nvram/tests.rs` reads the bank back as the kernel's reader
does (the name, the checksum by hand, the Adler-32, the walk over the
partitions to the end of the bank, no variable), and
`macos_tree/tests.rs` checks the four properties on the made-up tree and
that the image has the size the tree names. With the 13.5 file the fills
now write 54 properties, leave 2 pending (`/chosen boot-manifest-hash`,
`/chosen/carveout-memory-map AAPL,phandle`) and zero 42.

## The next stop: a panic of AppleImage4

Run n1, the fixed model without the trace, stop mode on. The kernel's log
after the six lines `Matching service count = 0` goes on with the version
line of the Image4 kext (`Darwin Image4 Validator Version 5.0.0`, at
3.257 s of kernel time), and then the kernel panics:

```
panic(cpu 0 caller <address>): failed to read boot nonce hash: secure boot level = 0: 2
```

- **Where.** `mach_absolute_time` is 3.30 s. The caller is `Kernel text
  exec base + 0x1247e0c`, inside `com.apple.security.AppleImage4`, the
  one kext in the backtrace and the last one started. The thread is a
  kernel thread of the kernel task with 17 frames. The panic's list of
  loaded kexts has 10 lines (6 at the data abort). On the host the panic's
  trap comes 3.26 s after the first Apple register read, with the JIT.
- **The stop mode stopped nowhere.** One register is new since MC6:
  `IPI_SR_EL1`, first read 0.02 s before the panic's trap, which the
  model of the CPU already answers (the state of the IPI). No access
  without a device comes before the panic. After it the panic code reads
  offset `0x40090` of the eight blocks, as before.
- **What the kext read (run n3).** The block trigger at the caller wrote
  the 40,000 loads before the call. The kext's start reads these names, in
  this order: `/chosen` with `chip-epoch` and `board-id`;
  `use-ddi-secure-boot`; `crypto-hash-method`; `/chosen/asmb` with
  `lp-smb0` and `lp-smb1`; `chip-id`, `security-domain`, `esdm-fuses`,
  `unique-chip-id`, `certificate-production-status`,
  `certificate-security-mode`, `effective-production-status-ap`,
  `effective-security-mode-ap`, `internal-use-only-unit`,
  `research-enabled`, `mix-n-match-prevention-status`,
  `engineering-use-only-unit`; and last the path
  `/chosen/manifest-properties`. In the node that this path gives, the
  kernel walks all 52 properties and compares the first byte of each name
  with the first byte of the name it looks for, which is `B`. No name of
  the node starts with `B`, the walk ends, and the next block is the one
  that calls `panic`. The names before the last one did not stop the
  kext. Whether each was found was not checked.
- **The cause, as far as the trace names it.** The kext looks for one
  property of the boot manifest in `/chosen/manifest-properties`, and the
  node of the filled tree does not have it. The panic text calls it the
  boot nonce hash. In the public descriptions of Image4 the tag of the
  boot nonce hash in a manifest is `BNCH` (*from memory*, not checked
  against a text on this card), which agrees with the first byte. On a
  real machine iBoot writes the properties of the manifest that it
  verified into this node. Our boot stage verifies no manifest and has
  none: a manifest is signed by Apple for one machine and one nonce (B4).
  This is the area of V3f, B3 and ST3, where the design builds no answer
  without the operator (MQ7). So this card stops here and asks (Q8).

## The rows (HM4)

No new register row. New parts marked TR: the empty NVRAM store of V3g
(`apple::nvram`, the four properties of `/chosen`). The list of TR parts
is now the six rows of `trace_rows.rs` (MS1), the memory controller's
lock block (MS1b), the counter alias (MC6) and the NVRAM store (MC6b).

## F5 step 2 after the work

Before the work (the first worker of this card): `git status --porcelain`
of the card's checkout was empty and `just ci::apple-assets` passed (38
tests). After the last run: the same two checks, with the result in the
card's report beside `just ci::check`. No `vmlab-hv` of the work folder
runs. The four files of the boot set, the runs and the tools stay under
`/home/vmlab/src/stc/b2702`.

## Questions for the operator

- **Q7** is answered and done: the trace is built and it named the cause.
- **Q8. The boot nonce hash of AppleImage4.** *Answered on 2026-12-17 by
  the operator: O2, narrowed to `BNCH` alone (section "MC6h" below,
  `DESIGN.md` V3q).* The kext panics at its start
  because `/chosen/manifest-properties` lacks the property it looks for
  (the boot nonce hash by the panic text). The options:
  - **O1.** A card that first measures, with the trace, what else the
    kext reads of `/chosen/manifest-properties` and of the nodes beside it
    (`manifest-object-properties`, `boot-object-manifests`,
    `secure-boot-hashes`) when the property is there, on a scratch build
    that is never merged, and reports the list of names. It decides
    nothing and shows how far the demand goes: a value that only says
    what was booted, or a signature for one machine (ST3). Size S.
    Recommended: the decision of MQ7 needs that list.
  - **O2.** Fill the node as a loader that booted this kernel would, from
    values of ours (a nonce of ours and its hash), marked TR. This is a
    statement about a manifest that does not exist, so it is close to ST5
    and to ST3: only the operator can allow it.
  - **O3.** Stop the path at this stop until MC11 (B3, MU14) and the
    answer to MQ7.

## Sources read (MC6b)

T3 (`xnu-8796.141.3`), for facts only: `iokit/Kernel/IONVRAM.cpp`
(`initImageFormat`, `IODTNVRAMFormatHandler::getNVRAMProperties`, the
names of the three properties), `iokit/Kernel/IONVRAMCHRPHandler.cpp`
(the constructor, `init`, `unserializeImage`, `unserializeVariables`, the
header of a bank, its checksum and its Adler-32) and
`iokit/Kernel/IONVRAMV3Handler.cpp` (the test for the other form of a
store). Nothing was copied.

# MC6c: what AppleImage4 reads of the boot manifest nodes (Q8, O1)

The report of card #2706: option O1 of Q8 above, a measurement only. It
fills nothing. Every fact is *measured* on helios on 2026-12-17/18, as the
account vmlab, by the checklist F5, in the work folder `b2706`, with the
boot set and the description of MC6 and the guest trace of MC6b.

By V6 and MD10 this section holds node and property names, sizes, counts,
offsets and lines of the kernel's own output. It holds no value of a
property. No Apple binary was disassembled or changed (MD2, MD3). A name
below is a string that the running guest loaded while it looked for it
(T8), set beside the open texts. The trace lines stay on helios under
`/home/vmlab/src/stc/b2706` (F4, C2).

**The scratch build.** The measurement ran on a build that was never
pushed and is removed: a detached worktree of the branch of MC6b under
`b2706/src` with four changes that only observe or that the card allows
for the measurement. E1: the trace lines go to a file (the log of
vmlab-hv stops at 64 MiB). E2: the copy of the device tree is a region of
the trace, and each load from it gives a line for the whole run. E3: from
the first read of one tree offset on, every load gives a line. E4: a
property named on the environment is added to the filled tree, used for
one name only, to see what the guest reads after the name it misses. The
card's branch holds none of them. The diff is kept as
`b2706/scratch.diff`.

## The result in short

- **The start of the kext demands one property of the boot manifest:
  `BNCH` in `/chosen/manifest-properties`.** Every other name that it asks
  for before and after is either in the filled tree or is missed without a
  stop.
- **With `BNCH` there, the start passes.** In the scratch run a `BNCH` of
  48 bytes of zeros was read whole, and the kext went on. The kernel then
  loaded AMFI, Sandbox and Quarantine and reached a new stop in open code
  of XNU, in the loader of the trust cache region, which is a matter of our
  boot stage and not of the manifest.
- **The demand that ST3 is about is not at this place.** After `BNCH` the
  kext asks `/chosen/asmb` for `lp-spih`, which by T6 is the hash of the
  manifest of B4 that the kernel compares later. Our tree does not have it,
  and the kext's start does not stop on that.
- **The restore tree holds the manifest nodes as empty slots.** The two
  property nodes have 50 placeholder properties each and no manifest tag.
  The other manifest nodes have a name and a phandle only.

## The runs

| Run | Build | What it records | Result |
|---|---|---|---|
| a1 | MC6b | the rings at the block that calls `panic` (`at=__TEXT_EXEC+0x1247e08,span=0x80`), 400,000 loads | the panic of MC6b. The log was cut at 64 MiB before the tree reads |
| a2 | scratch E1 | the same trigger, 3,000,000 loads to a file | the panic. The kext's start is the last 20,000 blocks |
| a3 | scratch E1, E2 | every load from the tree of the whole run | the panic. 1,032,250 loads from the tree in 216,235,152 blocks |
| b1 | scratch E4 | `BNCH`, 48 bytes of zeros, added to `/chosen/manifest-properties` | no panic of AppleImage4. The stop in the trust cache loader |
| b2 | scratch E2, E4 | as b1, every load from the tree | the same stop. `BNCH` read 6,476,587 blocks before it |
| b3 | scratch E3, E4 | as b1, the 1,500,000 loads after the read of `BNCH` | the same stop |

How a name is told apart. The kext reads the tree in two ways, and the
trace shows both. Way 1, the registry of IOKit: the kext loads the path
and the name from its own text, and where the property exists it then
loads the value's bytes from the copy of the tree (IOKit's objects point
into the tree). A name that is loaded and followed by no load of a value,
in a node that does not have it, is a miss. Way 2, the flat tree: a walk
that compares the wanted name with each property name of the node, which
is `SecureDTLookupEntry` and `SecureDTGetProperty` of T3
(`pexpert/gen/device_tree.c`). A walk that reaches the last name without
a whole match is a miss. "In the tree" below means the filled tree as the
run left it in RAM, parsed by the flat format that T3 reads
(`pexpert/pexpert/device_tree.h`).

## What the kext reads before the panic (run a2)

In order. All of it is in the last 20,000 blocks before the call to
`panic`, after the kext's segments are walked.

| Code | Node | Name | In the tree | What the kext did |
|---|---|---|---|---|
| N1 | `/chosen` | `use-ddi-secure-boot` | no | asked, missed, went on (asked twice) |
| N2 | `/chosen` | `crypto-hash-method` | yes, 9 bytes | read whole, then compared with the strings `sha1` and `sha2-384` of its text (twice) |
| N3 | `/chosen/asmb` | `lp-smb0` | no | asked, missed, went on |
| N4 | `/chosen/asmb` | `lp-smb1` | no | asked, missed, went on |
| N5 | `/chosen` | `chip-epoch` | no | asked, missed, went on |
| N6 | `/chosen` | `board-id` | yes, 4 bytes | read whole |
| N7 | `/chosen` | `chip-id` | yes, 4 bytes | read whole |
| N8 | `/chosen` | `security-domain` | no | asked, missed, went on |
| N9 | `/chosen` | `unique-chip-id` | yes, 8 bytes | read whole |
| N10 | `/chosen` | `certificate-production-status` | yes, 4 bytes | read whole |
| N11 | `/chosen` | `certificate-security-mode` | yes, 4 bytes | read whole |
| N12 | `/chosen` | `effective-production-status-ap` | yes, 4 bytes | read whole |
| N13 | `/chosen` | `effective-security-mode-ap` | yes, 4 bytes | read whole |
| N14 | `/chosen` | `internal-use-only-unit` | no | asked, missed, went on |
| N15 | `/chosen` | `engineering-use-only-unit` | no | asked, missed, went on |
| N16 | `/chosen` | `research-enabled` | no | asked, missed, went on |
| N17 | `/chosen` | `esdm-fuses` | no | asked, missed, went on |
| N18 | `/chosen` | `chip-id`, `unique-chip-id` | yes | read whole again, and written out as hexadecimal text |
| N19 | `/chosen` | `mix-n-match-prevention-status` | yes, 4 bytes | read whole |
| N20 | `/chosen/manifest-properties` | `BNCH` | no | way 2: the walk compared the first byte of all 52 names, no match, then `panic` |

N1 to N19 go through the registry (way 1). N20 alone goes through the flat
tree: the lookup of the path walks 45 of the 84 names of `/chosen` and 33
of the 52 names of `/chosen/manifest-properties` for `name`, and then the
walk for the wanted name. In run a2 only the first byte of the wanted
name, `B`, is compared, as MC6b saw. That the name is `BNCH` is measured
in run b2: with a property of that name in the node, the walk compares
the five bytes of the name to its end and stops there.

This list differs from the order that MC6b gave from its shorter ring
(`chip-epoch` and `board-id` first). A load of 16 bytes at the start of
one string of the kext's text also covers the end of the string before
it, so the shorter record named a neighbour for some lookups. The order
here is from the loads that start at the string.

## The manifest and nonce nodes in the filled tree

| Node | Properties | What they are |
|---|---|---|
| `/chosen/manifest-properties` | 52 | `name`, `AAPL,phandle`, and 50 placeholders: `UnusedIntegerProperty0` to `19` (8 bytes each), `UnusedBooleanProperty0` to `19` (4 bytes), `UnusedStringProperty0` to `9` (64 bytes) |
| `/chosen/manifest-object-properties` | 52 | the same 52 names and sizes |
| `/chosen/boot-object-manifests` | 2 | `name`, `AAPL,phandle` |
| `/chosen/secure-boot-hashes` | 2 | `name`, `AAPL,phandle` |
| `/chosen/asmb` | 2 | `name`, `AAPL,phandle` |
| `/chosen/iBoot` | 6 | `name`, `AAPL,phandle`, `load-kernel-start`, `debug-wait-start`, `start-time`, `populate-registry-time` (4 bytes each) |
| `/iboot-syscfg/manifest-entitlements` | 2 | `name`, `AAPL,phandle` |
| `/chosen` | 84 | among them `boot-manifest-hash` (48 bytes, as the file has it, V3f pending), `boot-nonce` (8 bytes), `crypto-hash-method` (9), `image4-supported` (0), `allow-ap-nonce-retrieval` (0), `apfs-preboot-uuid` (38) |

So the tree of a restore image has no manifest tag and no local policy
property at all. The 50 placeholders of each property node, in three
sizes, are the room that the loader has for them. That iBoot renames a
placeholder to a tag and writes its value is *inferred* from these names
and from T3's reads of tags in the node (below). No text that was read
says it.

Over the whole run a3, up to the panic, the code around the kext did
this with these nodes:

- No value of a property of `manifest-properties`,
  `manifest-object-properties`, `boot-object-manifests`,
  `secure-boot-hashes`, `asmb` or `iBoot` is read by a lookup. Their
  `name` is read by path lookups. One pass of IOKit over every node, at
  0.18 of the run, reads the values of about half of the properties of
  each node (24 of 52 in the two property nodes) while it builds the
  registry.
- `/chosen/manifest-properties` is walked to its last name with no match
  ten times between 0.029 and 0.055 of the run, before IOKit. The wanted
  name was not recorded for these walks. Nine of them are part of passes
  that walk every child of `/chosen` to its last name in the same way. One
  stands between two walks of `/chosen/asmb`, which is the order of T3's
  `bsd/kern/kern_csr.c`: `lp-sip0` of `/chosen/asmb`, then `iuos` of
  `/chosen/manifest-properties`, then `lp-sip1`.
- `/chosen` `boot-nonce` is never read, in any run, up to the last stop
  reached.
- Of the 84 properties of `/chosen`, the value of 47 is read at some time.
  Before IOKit's pass these are `debug-enabled`, `firmware-version`,
  `unique-chip-id`, `dram-vendor-id`, `csr-allow-device-configuration`,
  `random-seed`, `consistent-debug-root`, `embedded-panic-log-size`,
  `effective-production-status-ap`, `dram-base`, `dram-size`,
  `osenvironment`, `ephemeral-storage` and `use-recovery-securityd`.

## What the open texts say of the names

| Name | Text | What it holds, as names and sizes |
|---|---|---|
| `BNCH` | T3 `EXTERNAL_HEADERS/img4/nonce.h`, `bsd/kern/code_signing/ppl.c`, `xnu.c` | The tag of the nonce in a signing request for a manifest. AppleImage4 keeps a "BNCH shadow" in memory that the lockdown protects, and validates the nonce when it evaluates a manifest. The size is not in T3. The kext read 48 bytes, the size of the hash that `crypto-hash-method` names. |
| `/chosen/manifest-properties` | T3 `bsd/kern/kern_csr.c` | The node where the kernel looks up a tag of the boot manifest by its four letters (`iuos`, a boolean). |
| `/chosen/asmb` | T3 `bsd/kern/kern_csr.c`, T1 "Apple Silicon Boot Flow", T6 "Contents of a LocalPolicy file" | The node of the local boot policy. The kernel reads `lp-sip0` (a 64-bit number), `lp-sip1`, `lp-sip2`: the policy's key behind the prefix `lp-`. |
| `lp-smb0`, `lp-smb1` | T1, T6 | Booleans of the local policy: reduced security, permissive security. Absent means full security. |
| `lp-spih` | T6 | `spih`: 48 bytes, the SHA-384 of the Cryptex1 Image4 manifest. T6: when macOS starts, XNU and the Page Protection Layer ensure that the hash of that manifest matches what iBoot published from this field. This is B4. |
| `love` | T1, T6 (older editions, `losv` in the current one) | A key of the local policy: the OS version that the policy is made for. The kext asks for it in `manifest-properties`. |
| `boot-manifest-hash` | T3 `bsd/kern/kern_sysctl.c`, `iokit/bsddev/IOKitBSDInit.cpp` | Under `/chosen`: the hash of the boot manifest, which also names the directory of the boot objects on the preboot volume. 48 bytes in the tree. |
| `boot-object-manifests`, `secure-boot-hashes` | T3 `iokit/Kernel/IOHibernateIO.cpp` | The two nodes that a wake from hibernation may replace. Nothing else in T3 reads them. |
| `internal-use-only-unit`, `engineering-use-only-unit`, `mix-n-match-prevention-status`, `research-enabled`, `effective-production-status-ap` | T3 `EXTERNAL_HEADERS/img4/chip.h`, `runtime.h`, `pexpert/arm/pe_init.c`, `osfmk/arm64/cpu.c`, `kern_csr.c` | Properties of the chip's security state, each a boolean or a 32-bit number of `/chosen`. V3e. |
| `use-ddi-secure-boot`, `chip-epoch`, `security-domain`, `esdm-fuses`, `certificate-production-status`, `certificate-security-mode`, `effective-security-mode-ap`, `crypto-hash-method` | none of T1, T3, T6 | Not found in the texts read. Four of them are in the tree. |

T1 says nothing of `/chosen/manifest-properties` or of `BNCH`. "The
relation of `BNCH` to `/chosen` `boot-nonce`" (the hash of the nonce) is
*from memory* and is not in a text that was read.

## What the kext reads after `BNCH` (scratch runs b1 to b3)

With E4 the filled tree has one more property: `BNCH` in
`/chosen/manifest-properties`, 48 bytes of zeros. Nothing else differs.

| Code | Node | Name | In the tree | What the kext did |
|---|---|---|---|---|
| S1 | `/chosen/manifest-properties` | `BNCH` | scratch, 48 bytes | the walk matched the whole name, and the 48 bytes were read in six loads of 8 |
| S2 | `/chosen` | `boot-manifest-hash` | yes, 48 bytes | read whole (way 1), 461 blocks after S1 |
| S3 | `/chosen/manifest-properties` | `love` | no | asked, missed, went on |
| S4 | `/chosen/asmb` | `lp-spih` | no | asked, missed (way 1). Then a walk of the two names of the node for a name that starts with `l` (way 2), no match. Went on |
| S5 | `/chosen` | `apfs-preboot-uuid` | yes, 38 bytes | read whole |

After S5 the kext formats values as text and walks its segments again,
and its start ends. The kernel's log of run b1, after the version line of
the kext:

```
calling mpo_policy_init for AppleImage4
Security policy loaded: AppleImage4 sysctl hook (AppleImage4)
AppleImage4: failed to read nvram property: oblit-inprogress: 2
AppleImage4: failed to read nvram property: 40A0DDD2-77F8-4392-B4A3-1E7304206516:nonce-seeds: 2
AppleImage4: nonce manager: error reading seeds: 2
AppleImage4: nonce manager: nonce blob has unexpected length: version = 0, actual = 0, minimum = 266
explicit BNCH-shadow-set not required for the PPL
AMFI: UDID enforcement enabled
Security policy loaded: Apple Mobile File Integrity (AMFI)
Security policy loaded: Seatbelt sandbox policy (Sandbox)
Security policy loaded: Quarantine policy (Quarantine)
initialized PPL provisioning profile data
attempting to load 2 external trust cache modules
```

So the kext also asks the NVRAM for two variables, `oblit-inprogress` and
`nonce-seeds` of the system GUID (T3 `iokit/Kernel/IONVRAM.cpp` names
`nonce-seeds` as a kernel-only variable). The empty store of V3g has
neither, and the kext goes on. The line with `BNCH-shadow-set` is T3's
`ppl_image4_set_bnch_shadow` (`bsd/kern/code_signing/ppl.c`): the kext
hands the shadow to the kernel's monitor interface.

From the end of the kext's start to the next stop (run b2, the tree
only), these values are read, by code that the record does not name:
`/chosen` `boot-type` (12 bytes), `osenvironment` (32), `/product`
`ephemeral-data-mode` (4), `udid-version` (4), `/chosen`
`amfi-allows-trust-cache-load` (4), `amfi-exec-req-tc` (4), and
`/chosen/memory-map` `TrustCache` (16). No further property of a manifest
node is read.

**The stop after it, in the scratch runs only.** The kernel panics with
`trust cache module begins after segment ends` (caller `Kernel text exec
base + 0x511830`). By T3 (`bsd/kern/kern_trustcache.c`) the kernel takes
the region that `/chosen/memory-map` `TrustCache` names as a table: a
count of modules, then one offset for each, then the modules, and it
panics where an offset is at or past the region's end. Our boot stage
writes the user's trust cache file into the region without that table
(M7, V3a). This is a fault of our stage that open source describes. It
is not a manifest question, and it is not fixed here: the card's branch
holds the report only, and the boot does not reach this place without
`BNCH`.

Not measured: whether the kext accepts a `BNCH` of another size, and
what a later evaluation of a manifest does with the shadow. No manifest
was evaluated up to the stop reached.

## The recommendation for Q8

What the measurement shows for the decision:

- **F1.** The kext's start demands the presence of `BNCH` and nothing
  else of the manifest. It did not compare the 48 bytes with anything
  before it went on: zeros passed.
- **F2.** The properties whose purpose is to lower the security of the
  machine, `lp-smb0` and `lp-smb1`, are asked for and are absent in our
  tree. Absent is the state of full security by T1 and T6, and it is
  true of our machine. They must stay absent (ST5).
- **F3.** The check of B4 is ahead and is untouched: `lp-spih` is what
  the kernel compares the Cryptex1 manifest with (T6), and by T3 the
  `BNCH` shadow is what a manifest's nonce is validated against. A
  `BNCH` of ours makes neither check pass. No manifest that Apple signed
  can carry a nonce of ours.
- **F4.** Past the kext the next stop is ours (the trust cache table),
  and the boot cannot reach it without `BNCH`.

The options of Q8, with the risk to ST3 and ST5 of each:

- **O2, narrowed: fill `BNCH` alone.** One property of 48 bytes in
  `/chosen/manifest-properties`, a value of ours, marked TR, and no other
  manifest or policy property. *ST5:* low by F1 and F3. It turns no check
  off that was measured: the kext stores the value, and every later
  evaluation still runs against it and fails against a manifest that does
  not exist. It is still a statement that a boot manifest with this nonce
  hash was verified, which our stage did not do, so only the operator can
  allow it. *ST3:* not answered and not hidden. The stop of B4 stays
  where MS4 measures it, and it may then show as a nonce or hash mismatch
  and not as a missing manifest. **Recommended**, because MQ7 asks to
  decide ST3 when MS4 has measured it, and MS4 cannot be reached at 3.3 s
  of kernel time. The value: by F1 any 48 bytes pass the start. The card
  that fills it should derive it from a nonce of ours by a relation that a
  public text gives, and say so, and not use zeros that could be read as
  a wildcard.
- **O2, wide: fill the policy too** (`lp-spih`, `love`, `lp-smb0`,
  `lp-smb1`). *ST5:* high for `lp-smb0` and `lp-smb1`, which exist to
  lower checks. *ST3:* high for `lp-spih`: a value of ours there would be
  the hash that the kernel compares the manifest of B4 with, which is the
  answer that the design does not build. **Not recommended.** The kext
  does not demand any of them.
- **O3. Stop until MC11 and MQ7.** *ST5, ST3:* none. The cost: the path
  stays at the kext's start, the trust cache fault of our stage stays
  unmeasured by a boot, and MQ7 has no measurement of B4 to decide on.

If the operator allows the narrowed O2, two cards follow: the fill of
`BNCH` (V3f, size S, with the made-up-tree test of the row), and the
trust cache table of the boot stage (M7, by T3, size S, testable with a
made-up trust cache without `BNCH`).

## The tool

The guest trace of MC6b did the work. Its one limit found here is in
`hv/docs/guest-trace.md` now: the log of vmlab-hv stops at 64 MiB, which
is about 400,000 lines of rings, so longer rings are cut. A later card
that needs longer rings, or a record of the whole run for one region,
can take E1 to E3 of `b2706/scratch.diff` as a start. They are not in the
tree because this card's branch holds the report only.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the scratch worktree and its build are removed, and no `vmlab-hv` of the
work folder runs. The same two checks after the work are in the card's
report beside `just ci::check`. The four files of the boot set (mode
0400, in a folder of mode 0700), the runs, the tools and the scratch diff
stay under `/home/vmlab/src/stc/b2706`.

One slip, said plainly: a command of this card that was meant to print
the kernel's log lines of run b1 read the wrong hit of a RAM search and
printed about 30 short string constants of the AppleImage4 kext (error
texts and section names) into the worker's session, which is off helios.
None of them is in this report, in the repo or on the card. The command
that followed printed only lines with the kernel log's time stamp.

## Questions for the operator (MC6c)

- **Q8** stays open for the operator, with the measurement above. The
  recommendation is the narrowed O2: `BNCH` alone.

## Sources read (MC6c)

T3 (`xnu-8796.141.3`), for facts only: `bsd/kern/kern_csr.c` (the reads
of `/chosen/asmb` and `/chosen/manifest-properties`),
`EXTERNAL_HEADERS/img4/nonce.h`, `chip.h` and `runtime.h`,
`bsd/kern/code_signing/ppl.c` and `xnu.c` (the BNCH shadow),
`bsd/kern/kern_trustcache.c` (the table of the trust cache region),
`bsd/kern/kern_sysctl.c` and `iokit/bsddev/IOKitBSDInit.cpp`
(`boot-manifest-hash`), `iokit/Kernel/IOHibernateIO.cpp` (the two nodes),
`iokit/Kernel/IONVRAM.cpp` (`nonce-seeds`), `pexpert/gen/device_tree.c`
and `pexpert/pexpert/device_tree.h` (the flat tree and its walk). T1 at `91f1406`: `docs/fw/boot.md` (the keys of the
local policy). T6: "Contents of a LocalPolicy file for
a Mac with Apple silicon" of the Apple Platform Security guide, the web
page read on 2026-12-17 (`spih`, `smb0`, `smb1`, `losv`). Nothing was
copied.

# MC6d: the boot stage writes the table of the trust cache region (MC6c F5)

The report of card #2709. The stop that MC6c found past the boot nonce
hash, `trust cache module begins after segment ends`, is a fault of our
boot stage (L2d, V3a, M7). This card names the layout that the kernel
expects, makes the stage write it, and boots the 13.5 image past it on a
scratch build. Every *measured* fact is from helios on 2026-12-17/18, as
the account vmlab, by the checklist F5, in the work folder `b2709`, with
the boot set and the description of MC6.

By V6 and MD10 this section holds names, sizes, counts, offsets and lines
of the kernel's own output. No Apple binary was disassembled or changed
(MD2, MD3). The layout is from the open XNU source (T3) alone.

**The scratch build.** The 13.5 boot stops at the boot nonce hash before
it reaches the trust cache (Q8, the operator's to answer). So the runs
below used a build that was never pushed and is removed: a detached
worktree of this card's commit `42a82431d` under `b2709/src` with the one
change E4 of MC6c, a property named on the environment and added to the
filled tree, used for `BNCH` of 48 bytes of zeros in
`/chosen/manifest-properties` as MC6c did. The card's branch does not
hold it. The diff is kept as `b2709/scratch.diff` (24 lines).

## The result in short

- **The layout is named.** The region that `/chosen/memory-map`
  `TrustCache` names starts with a table: a count of modules of 4 bytes,
  then one offset of 4 bytes for each module, from the start of the
  region. The modules follow. Our stage wrote the module alone, so the
  kernel took the module's version, 2, for the count ("attempting to load
  2 external trust cache modules" in MC6c) and bytes of the module's
  identifier for an offset.
- **The change.** The stage puts the table in front of the one module it
  has, the static trust cache of the user's file, at offset 8. The region
  of the 13.5 file grows by 8 bytes.
- **The check passes.** In the scratch runs the kernel loads module 0 and
  goes on: `loaded external trust cache module: 0`, `completed loading
  external trust cache modules`. The panic is gone.
- **The next stop is a register with no row:** a write of the vendor
  register `S3_6_C15_C11_1` at EL2 in the guarded level. The stop mode
  stops there. It is a matter of the CPU model, and this card changes
  nothing for it.

## The layout that the kernel expects

By T3. The memory map entry is two 64-bit words, the physical address and
the length (`DTTrustCacheRange` of `pexpert/pexpert/device_tree.h`). The
kernel refuses an entry of another size. The table is
`trust_cache_offsets_t` of `osfmk/kern/trustcache.h`, little-endian and
packed, which that header calls the structure that iBoot uses to deliver
the trust caches:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | `num_caches`: the count of modules |
| 4 | 4 for each module | `offsets[i]`: where module i starts, from the start of the region |
| each offset | | the module |

`load_static_trust_cache` of `bsd/kern/kern_trustcache.c` reads it, with
these checks in this order:

- **K1.** A region of the length 0: the kernel still reads the count at
  the entry's address, and stops when it is not 0. With a count of 0 it
  loads nothing and goes on.
- **K2.** A region of another length with a count of 0: a stop.
- **K3.** The table, 4 bytes and 4 for each module, must fit in the
  length. The two sums are checked for overflow.
- **K4.** For each module, the address of the region plus the offset must
  not overflow and must be below the end of the region. This is the check
  that stopped MC6c: `trust cache module begins after segment ends`.
- **K5.** The kernel hands the module's loader the bytes from the offset
  to the end of the region. The region holds no length of a module: the
  loader finds the size in the module's own header. The kernel does not
  compare an offset with the end of the table or with another offset.
- **K6.** Module 0 is the static trust cache. A failure to load it is a
  stop. A later module is an engineering trust cache, skipped where the
  kernel's runtime does not allow one, or a second static one where the
  kernel is built for it.

**The alignment.** The source names none, and the table and the header of
a module are packed. Where iBoot puts a module is not in an open text: T1
("Apple Silicon Boot Flow", `docs/fw/boot.md` at `91f1406`) names the
region and its memory map entry and says nothing of what is inside. Our
writer puts each module on a multiple of 8 bytes, which is ours.

**A module**, by `EXTERNAL_HEADERS/TrustCache/RawTypes.h` of T3: a version
of 4 bytes, an identifier of 16 bytes, a count of entries of 4 bytes, and
the entries, each a code directory hash cut to 20 bytes, alone in version
0, with 2 more bytes in version 1 and 4 more in version 2. The loader of
a module is in AMFI, which is not published (MU13).

**The file of 13.5**, *measured* (sizes and counts only): an Image4
payload of the type `trst` of 329,161 bytes, whose payload of 329,136
bytes is exactly one module of version 2: the header of 24 bytes and
13,713 entries of 24 bytes. So the region is the table of 8 bytes and
that module, 329,144 bytes (`0x505b8`).

## The change

- `vmlab_hv_firmware::apple::trust_cache` is new. `region` writes the
  table and the modules. `modules` reads a region as the kernel does, K1
  to K5 in the kernel's order, and gives the bytes that each module's
  loader would get. `module_len` is the size of a module by its published
  header. Each is a pure function of its bytes (ADR-0003).
- `kernel_collection::stage` builds the region from the static module
  and names the region's length in the memory map. The stage does not
  judge the module: it places the bytes of the user's file (MU13).
- With no trust cache the region has the length 0, and the stage now
  keeps one page of its own for it, with nothing loaded. Before, the
  entry's address was the first page of the kernel image, whose first
  word is not 0, which K1 stops on.
- The fuzz body of the boot set (`apple::fuzzing`, target
  `apple_boot_set`) runs the kernel's reading on hostile input and checks
  that a region around any module reads back.

Tests, on made-up modules with no byte of an Apple file
(`testing::trust_cache_module`): 6 in
`vmlab-hv-firmware/src/apple/trust_cache/tests.rs` (one module after a
table of one offset; several modules, each aligned, inside the region,
not over the table or each other, and whole; the empty region; the bare
module of before this card, refused with the kernel's words of K4; each
of K1 to K4 on its fault; the size of a module in the three versions), 2
in `vmlab-hv-vmm/src/apple/kernel_collection/tests.rs` (the region as the
stage loads it, read back by the kernel's reading with the module whole
in it; the empty region over a page that nothing is loaded into), and
the seam test S1 (`s1_apple_macos.rs`), which reads the region's length
from the guest's tree.

## The scratch runs

| Run | Build | Stop mode | Result |
|---|---|---|---|
| c1 | `42a82431d` with E4, `BNCH` of 48 zeros | on | vmlab-hv stops 4.4 s of host time into the run: core 0 writes `S3_6_C15_C11_1`, EL2 guarded, a vendor encoding with no row |
| c2 | the same | off | 75 s. No panic text. The kernel log ends with the three trust cache lines below |

vmlab-hv's own log of both runs: `memory-map TrustCache at 0x801048000,
0x505b8 bytes`, and the kernel image at the next page boundary after
its end.

The kernel log of run c2 after `initialized PPL provisioning profile
data`, whole:

```
attempting to load 1 external trust cache modules
loaded external trust cache module: 0
completed loading external trust cache modules
```

So K1 to K5 pass on the real file, and the unpublished loader of K6
accepts the static module of the user's file as module 0 at offset 8.
Whether it checks more than the module's format (MU13) is not measured
further: it reported no error.

## The next stop: a vendor register with no row

Run c1. After the last trust cache line, core 0 writes the system
register `S3_6_C15_C11_1` (op0 3, op1 6, CRn 15, CRm 11, op2 1) at EL2 in
the guarded level. The register has no row in `rows.rs`, so the stop
mode ends the run (P2). The instruction is outside the seven segments
that the guest trace names, and the value written is a kernel address
outside them too. m1n1's list of Apple registers (T2, `tools/apple_regs.json`
of v1.9.9) has no entry of that encoding. Six registers that the model answers
are written for the first time just before it: `S3_4_C15_C10_0` to
`_3`, `S3_5_C15_C10_1` and `S3_4_C15_C12_5`.

With the stop mode off (run c2) the write takes the Undefined Instruction
exception that the model gives an unknown register, and the kernel
prints nothing more in 75 s: no panic text is in the panic region and
the log does not go on. What the kernel does there was not measured.

This is a question of the CPU model (HM4): which register this is, what
the guarded level expects of it, and whether a public text names it. It
needs a card of its own. It is reachable only with `BNCH` filled, so it
waits for Q8 like every step past the kext's start.

## The rows (HM4)

No new register row and no new TR part. The table of the trust cache
region is by T3, not a reading of a machine. Ours in it: the alignment
of 8 bytes, and the page kept for an empty region.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the scratch worktree and its build are removed, and no `vmlab-hv` of the
work folder runs. The same two checks after the work are in the card's
report beside `just ci::check`. The four files of the boot set (mode
0400, in a folder of mode 0700), the runs, the tools and the scratch diff
stay under `/home/vmlab/src/stc/b2709`.

What left helios: vmlab-hv's own log lines, the sizes and counts above,
and the three kernel log lines quoted. The tool that prints kernel log
lines takes only text that holds the printed count of modules and no
`%`, so that it cannot print the format strings of the code (the slip of
MC6c).

## Questions for the operator (MC6d)

- **Q8** stays open. The trust cache no longer stands behind it.
- **Q9. The register `S3_6_C15_C11_1`.** The next stop past `BNCH`. A
  card that finds what the public texts say of it and gives it a row, or
  reports that no text names it. Size S to M. It can be measured only on
  a scratch build with `BNCH` until Q8 is answered.

## Sources read (MC6d)

T3 (`xnu-8796.141.3`), for facts only: `bsd/kern/kern_trustcache.c`
(`load_static_trust_cache`), `osfmk/kern/trustcache.h` (the table),
`pexpert/pexpert/device_tree.h` (the memory map entry),
`EXTERNAL_HEADERS/TrustCache/RawTypes.h` and `Types.h` (the header of a
module, the kinds). T1 at `91f1406`: `docs/fw/boot.md` and
`docs/fw/macho-boot-protocol.md` (the region's name). T2, m1n1 v1.9.9:
`tools/apple_regs.json` (no entry for the register of the next stop).
Nothing was copied.

# MC6e: the register `S3_6_C15_C11_1` is `TPIDR_GL2`, and the next stop (MC6d Q9)

The report of card #2711. MC6d's next stop was a write of the vendor
register `S3_6_C15_C11_1` at EL2 in the guarded level, a register with no
row. This card finds what the public texts say of it, gives the model the
register, and boots the 13.5 image past it on a scratch build. Every
*measured* fact is from helios on 2026-12-18, as the account vmlab, by
the checklist F5, in the work folder `b2711`, with the boot set and the
description of MC6.

By V6 and MD10 this section holds names, encodings, counts, offsets and
lines of the kernel's own output. It holds no value that the kernel
wrote. No Apple binary was disassembled or changed (MD2, MD3).

**The scratch build.** As in MC6c and MC6d: a detached worktree of this
card's commit `7644d910c` under `b2711/src` with the one change E4 of
MC6c, used for `BNCH` of 48 bytes of zeros in
`/chosen/manifest-properties`. It was never pushed and is removed. The
diff is kept as `b2711/scratch.diff` (24 lines). Q8 is still the
operator's.

## The result in short

- **E1. A public text names the register.** m1n1 v1.9.9,
  `proxyclient/m1n1/apple_regs.json` (T2): the encoding is `TPIDR_GL2`,
  "Software Thread ID Register (GL2)", 64 bits. MC6d wrote that m1n1's
  list has no entry. That was wrong: it names the path
  `tools/apple_regs.json`, which v1.9.9 does not have.
- **E2. The register is the core's, not a row of `rows.rs`.** It is the
  thread pointer of GL2, one word of the bank of the guarded level that
  the core has had since `asahi:Z18` (`vmlab_hv_tcg_aarch64::gxf`). The
  card asked for a row in `rows.rs`. A stored row there would be a second
  copy of a word that `genter`, `gexit` and the other names of the bank
  already use, so the name went into the core. The machine's stop mode
  never sees it (`gxf::owns`).
- **E3. The write passes.** On the scratch build, with the stop mode on,
  the run does not stop at the register. The kernel goes on to the line
  of the read-only region and writes the eight registers of the region
  lock for the first time.
- **E4. The next stop is a panic of the kernel:** `ppl_dispatch: failed
  due to bad arguments/state`, at about 3.6 s of kernel time, 22 ms after
  the line of the read-only region. The stop mode stopped nowhere. It
  needs a card of its own (Q10).

## What the public texts say

| Text | What it has |
|---|---|
| T2, m1n1 v1.9.9, `proxyclient/m1n1/apple_regs.json` (291 entries) | `TPIDR_GL2` at op1 6, CRn 15, CRm 11, op2 1. The same group has `VBAR_GL2`, `SPSR_GL2`, `ASPSR_GL2`, `ESR_GL2`, `ELR_GL2` and `FAR_GL2` at op2 2 to 7, and `GXF_ENTRY_EL2` and `GXF_PABENTRY_EL2` at CRm 12, op2 0 and 1. The names of GL1 are at CRm 10 with the same op2, and the `_GL12` names at CRm 9. The list has `TPIDR_GL1` and `TPIDR_GL2` and no `TPIDR_GL12`. It gives a name and a width, no reset value and no rule. |
| T2, `src/cpu_regs.h` | Names CRm 9 and 10 of the group (the `_GL12` and `_GL1` names) and nothing at CRm 11. |
| T2, `src/gxf.c`, `src/gxf_asm.S` | m1n1 at EL2 sets up GL2 through the `_GL1` names and never uses a `_GL2` name or a thread pointer of a guarded level. |
| T2, `proxyclient/m1n1/hv/__init__.py` | The hypervisor's table of names that it redirects from `_EL1` to `_EL12` has the vector base, the saved PSTATE, ASPSR, the syndrome and the return address of GL1. It has no thread pointer. |
| T1 at `91f1406b`, "SPRR and GXF", "System Registers", "System Register Dumps" | The seven names of GL1 at CRm 10. Nothing at CRm 11 of op1 6. The page of dumps does not list the register: it was read with GXF off. |
| T3, `osfmk/arm64/proc_reg.h` of `xnu-8796.141.3`, `xnu-10063.101.15` and `xnu-11417.101.15` | No name of GXF, SPRR or a guarded level, and no encoding of the group. |
| T3, `osfmk/arm64/exception_asm.h` of `xnu-8796.141.3` | Names without encodings: a "kernel mode" set of six registers with the suffix `_GL11` (return address, fault address, syndrome, saved PSTATE, vector base, thread pointer) and a "guarded mode" set that is the `_EL1` names. No code of the published source uses them. |
| T4, Linux (`arch/arm64/include/asm/apple_m1_pmu.h` of the Asahi tree) | No register of GXF. Linux does not use the guarded levels. |

By the register method (P2 step 2 and 3): the name is public, and its
meaning is the one of its family, a word of the bank of a guarded level
that the guest stores and reads. No text gives a reset value, the levels
at which the name is defined, or a side effect.

## The register in the model

`TPIDR_GL2` reaches the thread pointer of GL2, `Gxf::banks[1].tpidr`.

| Property | Value | By |
|---|---|---|
| Encoding | op0 3, op1 6, CRn 15, CRm 11, op2 1 | T2 (E) |
| Storage | the thread pointer of the bank of GL2, kept on a write and read back | T2 for the name, the family for the rule (E) |
| Levels | EL2, on either side of GXF. Undefined at EL1 and EL0 | Ours (D). The trace shows EL2 guarded. A name of EL2 has no meaning at EL1, as `_EL12` names have none there |
| Condition | GXF on, as every word of the bank | Ours (D), the rule of `asahi:Z18` for the bank |
| Reset | 0 | Ours (D). No text gives one. The stop mode does not stop at a read of it |
| Snapshot | in the state of GXF already (`Gxf::words`): no new word | |

**Assumptions, each ours.**

- **A1.** At EL2 the name `TPIDR_GL1` reaches the same word. That is
  the rule of `asahi:Z18` for every `_GL1` name, and this card did not
  change it. On the chip the two may be apart: the list has no
  `TPIDR_GL12`, m1n1's hypervisor redirects no thread pointer, and the
  kernel, which reaches the other words of GL2 through names that the
  model already had, uses the `_GL2` name for this one. No guest of ours
  writes `TPIDR_GL1` at EL2, so the trace cannot say.
- **A2.** The other eight names of the group that the list has
  (`VBAR_GL2` to `FAR_GL2`, `GXF_ENTRY_EL2`, `GXF_PABENTRY_EL2`) are not
  in the model. No guest touched one (`asahi:D7`), and the stop mode
  stops at the first that a guest does.
- **A3.** The row models the hardware as far as a text names it. It
  turns no check of the guest off (ST5): the guest writes a value and
  the model keeps it.

Tests: `the_names_reach_the_registers_of_the_level_under_their_conditions`
in `vmlab-hv-tcg-aarch64/src/gxf.rs` (reset 0, a write kept at EL2 on
both sides, apart from GL1's word, undefined at EL1 and EL0 and with GXF
off, one of the core's names), and
`tpidr_gl2_keeps_a_write_of_the_guarded_level_of_el2_and_is_no_stop` in
`vmlab-hv-vmm/src/apple/cpu/tests.rs`: an image of our own at EL2 on each
core type of `apple-m1` with the machine's hooks and the stop mode on,
which enters GL2, writes the register, reads it there and again after
`gexit`, and stops at nothing.

## The scratch runs

| Run | Build | Stop mode | Result |
|---|---|---|---|
| d1 | `7644d910c` with E4, `BNCH` of 48 zeros | on | 75 s. No stop line. The kernel panics at 3.622 s of kernel time |
| d2 | the same | off | 75 s. The same panic, at 3.459 s |

The kernel log of run d1 after the three trust cache lines of MC6d, with
the two addresses left out:

```
[3.599597]: CTRR (MMU) Begin: <address> End: <address>, setting lockdown
[3.670536]: MACH Reboot
```

vmlab-hv's own log of run d1 has 56 lines of a first access of an Apple
register by core 0 and no line of a stop. The ten after
`S3_4_C15_C12_5`, the last one of MC6d: `CTRR_A_LWR_EL1` and
`CTRR_A_UPR_EL1` written, `CTRR_A_CTL_EL1` read and written,
`CTRR_B_CTL_EL1`, `CTRR_A_LWR_EL2` and `CTRR_A_UPR_EL2` written,
`ACC_CTRR_A_CTL_EL2` read and written, `ACC_CTRR_B_CTL_EL2` written. All
are rows of the page of dumps, stored with no behaviour (`asahi:A4`). The
core's registers, `TPIDR_GL2` among them, have no such line: the machine
does not see them. That the write passed is shown by the missing stop
with the stop mode on and by the log that goes on.

## The next stop: a PPL call that the kernel refuses

```
panic(cpu 0 caller <address>): ppl_dispatch: failed due to bad arguments/state
```

- **When.** `mach_absolute_time` is 3.622 s in run d1 and 3.459 s in run
  d2. In run d1 the line of the read-only region is at 3.600 s and the
  kernel's reboot line at 3.671 s.
- **Where.** The caller is `Kernel text exec base + 0x177644` in both
  runs. The thread is a kernel thread of the kernel task (pid 0, tid
  101) with 12 frames. The task has 17 threads. The panic lists 17
  loaded kexts (10 at the panic of MC6b). The last started is
  `com.apple.AppleSystemPolicy`, 44 ms before the panic. Only core 0
  runs.
- **By T3** (`osfmk/arm64/machine_routines.c`, `machine_lockdown`): the
  kernel finishes the protections of its image, locks the PPL down, and
  then locks the read-only region, where the `CTRR` line and the eight
  registers belong. So the kernel has passed the start of IOKit and is in
  or just past `machine_lockdown`.
- **By T3** (`osfmk/arm64/locore.s`): the panic's text is the one of a
  PPL call that was refused. The entry code of the PPL refuses a call
  when the number of the request is not below the count of requests,
  when the state of the PPL of this CPU is not the one that the caller
  claims (kernel, dispatch, exception), or on one more comparison whose
  operands the published source leaves out (an `#error` line stands in
  their place). Which of these fails here was not measured. Earlier
  work of the PPL passed, as far as the log says: the kernel prints
  `initialized PPL provisioning profile data` and loads the trust
  cache.
- **One oddity.** In run d1 the panic prints the caller, and the same
  address as frame 8 of the backtrace, with the bits 63 to 47 as 0. In
  run d2 both have the upper bits of a kernel address. The other eleven
  frames have them in both runs. Not explained.
- **The stop mode stopped nowhere.** In vmlab-hv's log the ten lines of
  the region lock registers are the last before the panic's trap, with
  no access without a device between them. After the trap the panic
  code reads addresses of the tree's node `/arm-io/pmgr` that no device
  decodes.

This is a question of the CPU model again (HM4, P3, P4): the first PPL
call after the lock of the read-only region fails, or a call whose state
our model got wrong. Candidates that a trace can tell apart: the region
lock registers and `SPR_LOCKDOWN_EL2`, which the model stores with no
behaviour, the SPRR permissions that the entry code may compare, and the
state that an exception taken inside the guarded level leaves (marked D
in `asahi:Z18`). The guest trace of MC6b can name the refusing
comparison without a disassembly: it shows the loads and the registers
read before the branch.

## The rows (HM4)

One register is new, and it is the core's: `TPIDR_GL2`, mark E for its
name and encoding (T2) and D for its levels, its condition and its reset
value. No new row of `rows.rs` or `trace_rows.rs`, and no new TR part.
`gxf::REGISTERS` has 25 names.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the scratch worktree and its build are removed, and no `vmlab-hv` of the
work folder runs. The same two checks after the work are in the card's
report beside `just ci::check`. The four files of the boot set (mode
0400, in a folder of mode 0700), the two runs, the tools and the scratch
diff stay under `/home/vmlab/src/stc/b2711`.

What left helios: vmlab-hv's own log lines, the names of the kernel's
panic text and log quoted above with every address left out, counts,
offsets against the kernel's own base, and kernel times. The lines of
the panic text that hold a version, a UUID or an identity were left out
by the tool before it printed.

## Questions for the operator (MC6e)

- **Q8** stays open. Every step past the kext's start is still reachable
  only with `BNCH` filled on a scratch build.
- **Q9** is answered: the register is `TPIDR_GL2`, and the model has it.
- **Q10. The refused PPL call.** A card that runs the guest trace of
  MC6b at the panic's caller, names the comparison that refuses the
  call, and looks up what the public texts say of the registers it
  reads (the region lock, `SPR_LOCKDOWN_EL2`, the SPRR permissions).
  Size M. If the comparison needs a value that no public text gives,
  that is ST1.
- **Q11. `TPIDR_GL1` at EL2 (A1).** Whether it should stay the same word
  as `TPIDR_GL2`. No guest needs an answer today. It can wait for a
  trace that shows a guest using both.

## Sources read (MC6e)

T2, m1n1 v1.9.9, for facts only: `proxyclient/m1n1/apple_regs.json`,
`src/cpu_regs.h`, `src/gxf.c`, `src/gxf_asm.S`,
`proxyclient/m1n1/hv/__init__.py` (the table of redirected names). T1 at
`91f1406b`: `docs/hw/cpu/sprr-gxf.md`, `system-registers.md`,
`system-register-dumps.md`. T3: `osfmk/arm64/proc_reg.h` of three tags
(no name of the group), and of `xnu-8796.141.3`
`osfmk/arm64/exception_asm.h`, `osfmk/arm64/locore.s` (the entry of the
PPL and its panic), `osfmk/arm64/machine_routines.c`
(`machine_lockdown`) and `osfmk/arm/pmap/pmap.c` (`pmap_lockdown_ppl`).
T4: `arch/arm64/include/asm/apple_m1_pmu.h` of the Asahi Linux tree.
Nothing was copied.

# MC6f: the refused PPL call is a dropped write of `SPRR_PERM_EL1`, and the next stop (MC6e Q10)

The report of card #2715. MC6e's next stop was the kernel's panic
`ppl_dispatch: failed due to bad arguments/state` at about 3.6 s. This
card lists what the open source says can print that text, names the check
that refused by a trace, finds the cause in our model, changes the model,
and boots the 13.5 image past the call on a scratch build. Every
*measured* fact is from helios on 2026-12-18, as the account vmlab, by
the checklist F5, in the work folder `b2715`, with the boot set and the
description of MC6.

By V6 and MD10 this section holds names, encodings, bit and field
numbers, counts, offsets and lines of the kernel's own output. It holds
no value of a register. No Apple binary was disassembled or changed (MD2,
MD3). The trace gives block addresses, loads, stores and the registers at
a block start. No word of the guest's code was read.

**The scratch builds.** A detached worktree under `b2715/src`, never
pushed and removed after the last run. Two changes that are not in this
card's commits: E4 of MC6c, used for `BNCH` of 48 bytes of zeros in
`/chosen/manifest-properties` (kept as `b2715/scratch.diff`, 24 lines),
and S1, one line on stderr for every access of a register of SPRR and GXF
that the core answers (its name, the level, the side, whether it is a
write, and the values, which stay on helios. Kept as
`b2715/tools/patch1.py`). Q8 is still the operator's.

## The result in short

- **F1. The check that refuses is the one that the open source leaves
  out.** The entry code of the PPL compares two registers, `x14` and
  `x21`, before it looks at the request number or the state of the CPU.
  In the published file an `#error` line stands where the two are
  loaded. At the refusal they differ in the 4-bit fields 1 and 8 and are
  equal in the other fourteen.
- **F2. One of the two is `SPRR_PERM_EL1` as the model holds it, the
  other is the value that the kernel wrote to `SPRR_PERM_EL1` in the
  guarded level.** The model had dropped that write.
- **F3. The cause is ours.** The model treated bit 5 of `SPRR_CONFIG_EL1`
  as a lock against every write of the permission register, a choice of
  `asahi:Z18` with the mark D. The kernel sets the bits 1, 4 and 5 from
  EL2 early in its start and writes `SPRR_PERM_EL1` in GL2 later. So on
  the chip the bit does not stop a write from the guarded level.
- **F4. The change.** A lock bit of `SPRR_CONFIG_EL1` now holds against a
  write from the normal level only. Two tests on code of our own.
- **F5. The call passes.** On the scratch build the guarded write is
  kept, 31 entries of the guarded level read the register, and no PPL
  call is refused.
- **F6. The next stop is a panic of AppleSEPManager** at about 3.52 s of
  kernel time: `REQUIRE fail: rom_endpoint == response.endpoint`, in the
  invalidation of the SIO HMAC. The machine has no SEP (Q12).

## What the open source says can print the text

T3, `osfmk/arm64/locore.s` of `xnu-8796.141.3`. The text is at two
places, and before each stands a list of conditions.

| Code | Where | The condition that refuses |
|---|---|---|
| K1 | `ppl_bootstrap_dispatch`, the path of a PPL call before `pmap_lockdown_ppl`: the call runs the handler directly, with no entry into the guarded level | the request number is not below the count of requests |
| K2 | `ppl_trampoline_start`, the entry of a PPL call after the lockdown | `x14` is not `x21`. The lines that load the two are replaced by `#error "XPRR configuration error"` |
| K3 | the same, next | the request number is not below the count of requests |
| K4 | the same, after the per-CPU data is found | the state of the PPL of this CPU is "kernel" and the caller's claim in `w10` is not "kernel" |
| K5 | the same | the state is "dispatch": a call from inside the PPL. It also puts the kernel's stack pointer back |
| K6 | the same | the state is none of "kernel", "dispatch" and "exception" |
| K7 | the same | the state is "exception" and the claim in `w10` is not "exception" |

K2 to K7 do not panic at once. They set the exit code "bad call", leave
the guarded level, and the code after the exit, back in the caller's
frame, prints the text. K1 is the only check of a call before the
lockdown, which is why the PPL work before 3.6 s passed: by the same file
and `osfmk/arm/pmap/pmap.c` the first calls after `pmap_lockdown_ppl` are
the first that enter the guarded level through this code.

## The trace

Three runs of the scratch build of `ae5ed81e6` with E4, stop mode on,
each 200 to 240 s of host time under the trace.

| Run | Trace | Result |
|---|---|---|
| t1 | `class=0,blocks=60000,loads=100000,stores=40000`: the trap inside `panic` | the path from the caller to the panic, 66 blocks |
| t2 | `at=__TEXT_EXEC+0x7e80e4,span=0xe4,count=64`: every block start of the first 0xe4 bytes of the entry | 3 triggers in each boot: the registers at three block starts |
| t3 | as t2, with S1 | the same, with the accesses of the SPRR and GXF registers |

**The path (t1).** Offsets are against `__TEXT_EXEC`.

| Blocks | Start | What |
|---|---|---|
| 1 | `+0x177604` | the block that ends in the call, 4 loads. The panic's caller is `+0x177644` |
| 1 | `+0x14910` | a branch to the enter stub |
| 13 | `+0x7e94` to `+0x7f0c` | the enter stub: 3 stores and 2 loads in its first block, none after. The last block ends in `genter` |
| 9 | `+0x7e8000`, `+0x7e8024`, `+0x7e80e4`, `+0x7e8128` to `+0x7e814c` | the guarded level. No load and no store in any of the nine |
| 9 | `+0x7f14` to `+0x7f94` | back in the stub after `gexit`: 5 loads, 1 store, then the branch to `panic` |
| 33 | `+0x7d2510` on | `panic`, to its trap at `+0x56954` |

The guarded level makes no load. K4 to K7 need a load of the state of the
CPU, so they are out. Left are K2 and K3.

**The registers (t2).** At the start of the third block, `+0x7e80e4`,
which K2 and K3 branch to: `x14` is not `x21`. They differ in the fields
1 and 8 of sixteen fields of 4 bits. `x15` is a small number and `w10` is
below 8. At the start of the second block, `+0x7e8024`, the two differ in
the same two fields, and between the two block starts field 9 of both
changes in the same way. So the comparison is in the second block, after
both operands lose one field, and it is K2. Whether K3 would pass was not
measured: the code does not reach it. The second boot of each run (the
kernel reboots after the panic) gives the same three triggers.

**The registers behind the operands (t3).** S1 gives every access of the
core's SPRR and GXF registers of one boot in order. Without the 9,663
reads of `GXF_STATUS_EL1`:

| No. | Register | Side | Access | In the model before this card |
|---|---|---|---|---|
| 1 | `SPRR_CONFIG_EL1` | EL2 | write, bit 0 | kept |
| 2 | `SPRR_PERM_EL1` | EL2 | write | kept |
| 3, 4 | `SPRR_CONFIG_EL1` | EL2 | write of 0, then of bit 0 | kept |
| 5 | `SPRR_PERM_EL0` | EL2 | write | kept |
| 6 | `SPRR_CONFIG_EL1` | EL2 | write, bits 0, 1, 3, 4, 5, 6, 7 | the model has the bits 0, 1, 4, 5 and keeps those |
| 7 to 9 | `GXF_CONFIG_EL1` (bit 0), `GXF_ABORT_EL1`, `GXF_ENTER_EL1` | EL2 | write | kept |
| 10 to 13 | `ASPSR_GL1` read, `GXF_ENTER_EL1`, `VBAR_GL1`, `TPIDR_GL2` written | GL2 | | kept |
| 14 | `SPRR_PERM_EL1` | GL2 | write. It differs from the value of no. 2 in the fields 1 and 8 | **dropped**: bit 5 of the configuration is set |
| 15 | `SPRR_CONFIG_EL1` | GL2 | write, bits 0 to 7 | dropped: bit 1 is set. The bits that the model has are the same as before |
| 16 | `GXF_CONFIG_EL1` | GL2 | write, bits 0, 2, 3, 5 | the model has bit 0 and keeps it |
| 17 to 26 | `ASPSR_GL1`, `ESR_GL1` twice, `SPSR_GL1`, **`SPRR_PERM_EL1`** read, `ELR_GL1`, `ASPSR_GL1` and `SPSR_GL1` written | GL2 | the entry of the refused call | |

No. 1 to 6 are at the kernel's start, no. 7 to 16 at the lockdown at
3.6 s, and no. 17 to 26 are the first PPL call through the guarded
entry. At the start of the second block of that entry, one operand
equals the result of the read no. 21, which is the value of no. 2, and
the other equals the value written in no. 14 and no result of any
access. So K2 compares `SPRR_PERM_EL1`, read in the guarded level, with
the value that the kernel's guarded code wrote to it, and the model
answered with the older value.

## The cause

`asahi:Z18` gave `SPRR_CONFIG_EL1` three lock bits by the names of T2
(`src/cpu_regs.h`: `SPRR_CONFIG_LOCK_CONFIG` bit 1, `SPRR_CONFIG_LOCK_PERM`
bit 4, `SPRR_CONFIG_LOCK_KERNEL_PERM` bit 5) and the rule that a set bit
makes its register keep its value against every write. The rule had the
mark D: T2 has the names and no code of m1n1 sets one, and T1's page
"SPRR and GXF" lists the names and no rule.

The kernel sets the three bits from EL2 at its start (no. 6) and, 3.6 s
later, writes the permissions of EL2 in GL2 (no. 14) and checks at every
PPL entry that the register holds that value. On the chip the write is
kept, or no PPL call of macOS would pass. So bit 5 does not stop a write
of `SPRR_PERM_EL1` from the guarded level. This is a fault of our model
(HM4, P4), and no value that a public text would have to give (not ST1):
the compared value is the guest's own write.

What the trace does not say:

- **A4.** Whether the bits stop a write from the normal level at all. No
  write of a permission register from EL2 follows no. 6 in the trace.
  The model keeps the rule there, by the names of T2.
- **A5.** Whether the guarded level also writes past bit 1 (the
  configuration) and bit 4 (the EL0 permissions). The model says yes:
  one rule for the three bits (D). The write no. 15 gives no evidence,
  since the bits that the model has do not change in it.
- **A6.** What the bits 2, 3, 6 and 7 of `SPRR_CONFIG_EL1` and the bits
  2, 3 and 5 of `GXF_CONFIG_EL1` do. The kernel writes them, the model
  does not have them, and they read as 0. The kernel sets bit 2 of the
  configuration only in GL2 (no. 15), after its last write of the
  permissions. A lock against the guarded level would fit that order. No
  listed text says so, and no check of the guest depends on it so far.

**The oddity of MC6e** (the caller printed with the bits 63 to 47 as 0)
showed again in run t3 and not in t1 and t2, all three with the stop mode
on. It belongs to the refused call, which the fixed model no longer
takes. Not explained, and not looked at further.

## The change

`vmlab_hv_tcg_aarch64::gxf::access`: a lock bit of `SPRR_CONFIG_EL1`
stops a write of its register from the normal level and not from the
guarded level. The module text has the rule and its marks under "The
locks".

| Property | Before | Now | By |
|---|---|---|---|
| A write of `SPRR_PERM_EL1`, `SPRR_PERM_EL12` with bit 5 set, from GL | dropped | kept | T8, the trace above (the `_EL1` name at EL2). The `_EL12` name by the same rule (D) |
| A write of `SPRR_PERM_EL0`, `SPRR_PERM_EL02` with bit 4 set, from GL | dropped | kept | Ours (D), A5 |
| A write of `SPRR_CONFIG_EL1` with bit 1 set, from GL | dropped | kept | Ours (D), A5 |
| The same writes from the normal level | dropped | dropped | T2 for the names, the rule ours (D), A4 |

The change turns no check of the guest off (ST5): the guest writes a
value, the model keeps it, and the guest's own check then compares the
true values. No new register, no new word of the snapshot.

Tests:
`the_names_reach_the_registers_of_the_level_under_their_conditions` in
`vmlab-hv-tcg-aarch64/src/gxf.rs` (with all locks set, a write of each
permission register and of the configuration is dropped from the normal
level, kept from the guarded level, read back on the normal side, and
still dropped there), and
`the_guarded_level_of_el2_writes_the_sprr_permissions_past_the_locks` in
`vmlab-hv-vmm/src/apple/cpu/tests.rs`: an image of our own at EL2 on each
core type of `apple-m1` with the machine's hooks and the stop mode on,
in the kernel's order. It turns SPRR on, writes the permissions, sets
the locks, turns GXF on, writes the permissions from EL2 (dropped),
enters GL2, writes them there (kept), and reads them in GL2 and after
`gexit`. Made-up values.

## The scratch runs with the change

The scratch build with the change of `e1d0e51f3` in `gxf.rs`, E4 and S1.

| Run | Stop mode | Result |
|---|---|---|
| e1 | on | 75 s. No stop line, no `ppl_dispatch` panic. A panic of AppleSEPManager at 3.525 s of kernel time |
| e2 | off | 75 s. The same panic, at 3.517 s |

In run e1 S1 has 10,058 accesses in one boot. The write no. 14 is kept.
`SPRR_PERM_EL1` is read 31 times in the guarded level, once at each
entry, with 31 writes of `ELR_GL1`, and no entry is refused. `TPIDR_GL2`
is read 33 times there.

The kernel log of run e1 after the three trust cache lines, with the two
addresses left out:

```
[3.493091]: CTRR (MMU) Begin: <address> End: <address>, setting lockdown
[3.494450]: Beginning SIO HMAC invalidation...
[3.494796]: SIO HMAC invalidation config = 0
[3.578204]: MACH Reboot
```

## The next stop: a panic of AppleSEPManager

```
panic(cpu 0 caller <address>): "REQUIRE fail: rom_endpoint == response.endpoint @ void invalidate_hmac_command_seprom():298:<path>/AppleSEPManager/SEPHibernation/InvalidateHmac.cpp: " @InvalidateHmac.cpp:298
```

The path of the build root in the text is left out.

- **When.** `mach_absolute_time` is 3.525 s in run e1 and 3.517 s in run
  e2. In run e1 the line of the read-only region is at 3.493 s, the two
  lines of the SIO HMAC at 3.494 s and 3.495 s, and the reboot line at
  3.578 s.
- **Where.** The caller is `Kernel text exec base + 0x2a79604` in both
  runs, with the upper bits of a kernel address. The thread is the same
  kernel thread as in MC6e (pid 0, tid 101), now with 13 frames. The
  panic lists 17 loaded kexts. The last started is still
  `com.apple.AppleSystemPolicy`. Only core 0 runs.
- **What the log of vmlab-hv has.** After the ten lines of the region
  lock registers, one read of an address that no device decodes, in the
  tree's node `/arm-io/sep`. Then the panic's trap and nine reads of
  addresses of `/arm-io/pmgr` by the panic code. No stop line: a read
  with no device is no stop of the stop mode.
- **By the names of the text.** The kernel is past the lock of the
  read-only region, starts to invalidate the HMAC of the SIO through the
  SEP's boot ROM, and requires that the answer names the endpoint of the
  ROM. Our machine has no SEP: the memory regions of the coprocessors
  are reserved and empty (V3m, KX2), and the read of the node's address
  gives 0. T3 does not have the kext. T1 has a page "SEP".

This is not a question of the CPU model any more. It is the first place
where the kernel needs an answer from the SEP, which the design puts
under KX2 (no Apple firmware runs).

## The rows (HM4)

No new register and no new row. One rule of the core changed: the locks
of `SPRR_CONFIG_EL1`, mark D before, now T8 for the write of
`SPRR_PERM_EL1` from GL2 and D for the rest (A4, A5). `gxf::REGISTERS`
has 25 names as before.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the scratch worktree and its build are removed, and no `vmlab-hv` of the
work folder runs. The same two checks after the work are in the card's
report beside `just ci::check`. The four files of the boot set (mode
0400, in a folder of mode 0700), the five runs with their traces, the
tools and the scratch diff stay under `/home/vmlab/src/stc/b2715`.

What left helios: vmlab-hv's own log lines, block offsets against
`__TEXT_EXEC`, counts of loads and stores, the names of the registers
accessed with bit and field numbers and whether two values were equal,
the lines of the kernel's log and panic text quoted above with every
address left out, and kernel times. No value of a register left helios.
One slip: the tool that prints the first line of a panic printed the new
panic's line with the path of Apple's build root in it, which holds an
identifier of the build. It is in the session of this card and is left
out here. The tools of the work folder now cut such a path.

## Questions for the operator (MC6f)

- **Q8** stays open. Every step past the kext's start is still reachable
  only with `BNCH` filled on a scratch build. *Answered since, on
  2026-12-17: O2, `BNCH` alone (section "MC6h" below).*
- **Q10** is answered: the check is K2, the register is `SPRR_PERM_EL1`,
  and the model keeps the guarded write.
- **Q11** stays open (`TPIDR_GL1` at EL2).
- **Q12. The SEP.** The kernel now panics where it asks the SEP's boot
  ROM to invalidate the SIO HMAC and gets no answer. KX2 says that no
  Apple firmware runs. The options that a card can weigh: O1, a model of
  the SEP's mailbox that answers the boot ROM's endpoint by what T1's
  page "SEP" and T2's tracers say. O2, find by T3 and the tree whether a
  property or a boot argument makes the kernel skip the step on a
  machine without one (it must not be a setting whose purpose is to turn
  a check off, ST5). A first card of size S can trace what the kext
  reads and sends before the panic, as MC6c did for AppleImage4, and
  recommend.
- **Q13. The lock bits (A4 to A6).** Whether the model should give
  `SPRR_CONFIG_EL1` its bits 2, 3, 6 and 7 and `GXF_CONFIG_EL1` its bits
  2, 3 and 5. No guest needs it today. It can wait for a check that
  depends on one.

## Sources read (MC6f)

T3, `xnu-8796.141.3`, for facts only: `osfmk/arm64/locore.s` (the two
places of the panic text, the entry of the PPL and its exit),
`osfmk/arm/pmap/pmap.c` (`pmap_ppl_locked_down`, `pmap_lockdown_ppl`).
T1: `docs/hw/cpu/sprr-gxf.md` (the lock bit names, no rule). T2, m1n1
v1.9.9: `src/cpu_regs.h` (the three lock names), `src/gxf.c`,
`src/memory.c` and `proxyclient/m1n1/hv/__init__.py` (none sets a lock
bit). One text outside the list of the design was read once and nothing
here rests on it: the article "Apple Silicon Hardware Secrets: SPRR and
Guarded Exception Levels (GXF)" by the author of T1's page. It says that
the PPL entry verifies the SPRR permissions and that the kernel's guarded
start code changes the EL1 permissions before a lockdown, which agrees
with the trace. Nothing was copied.

# MC6g: what the kernel asks of the SEP at the SIO HMAC stop, and options for a stand-in (MC6f Q12)

The report of card #2718. MC6f's next stop was the panic of AppleSEPManager
`REQUIRE fail: rom_endpoint == response.endpoint` at about 3.5 s. This card
measures and plans. It writes down what the public texts say of the SEP's
mailbox and of its boot ROM, traces every access of the guest to the range
of `/arm-io/sep` up to the panic, measures on scratch builds what the
kernel does with three other answers, and gives the options for a SEP
stand-in with a recommendation. It changes no code. Every *measured* fact
is from helios on 2026-12-18, as the account vmlab, by the checklist F5,
in the work folder `b2718`, with the boot set and the description of MC6.

By V6 and MD10 this section holds names, offsets, sizes, counts, bit
numbers, the header fields of a message in the public format, and lines of
the kernel's own output. It holds no other value. No Apple binary was
disassembled or changed (MD2, MD3), and no word of the guest's code was
read. The tools cut the path of Apple's build root out of every line they
print.

**The scratch builds.** A detached worktree under `b2718/src` at
`450895d39` (next with card-2715 merged), never pushed and removed after
the last run. Three changes that are not in this card's commits: E4 of
MC6c, used for `BNCH` of 48 bytes of zeros (kept as `b2718/scratch.diff`,
24 lines). S2, one line on stderr for every access of the first 0xc000
bytes of the range of `/arm-io/sep` (`b2718/tools/patch2.py`). S3, S2 with
a mailbox of a few lines in that range, whose answer an environment
variable selects (`b2718/tools/patch3.py`). Q8 is still the operator's.

## The result in short

- **F1. The kernel sends one message and reads one reply.** Between the
  last region lock register and the panic there are 11 accesses of the
  range, all to the mailbox at +0x8000: the control of the queue to the
  SEP read and written, one message written, the control of the queue from
  the SEP read once, one message read.
- **F2. The message is for the SEP's boot ROM.** In the format of T1 and
  T2: endpoint 0xff, tag 0, type 0x1b, parameter 0, data 0. The second
  half is 0.
- **F3. Type 0x1b is in no listed text.** T2 names the ROM's types 2, 5,
  6, 0x18 and 16, and the replies 0x66, 0x69, 0x6a, 0xd2 and 116.
- **F4. Why the panic names the endpoint.** No device decodes the range,
  so every read gives 0. A control of 0 has no "empty" bit: the kernel
  takes the queue as not empty, reads a reply of zeros, and endpoint 0 is
  not 0xff.
- **F5. What the kernel checks, measured on three scratch answers.** A
  mailbox that never answers: 272 reads of the control, then the panic `No
  response after 3 seconds`. A reply with endpoint 0xff and type 0: the
  panic `REQUIRE fail: invalidate_response == response.opcode ||
  announce_panic_opcode == response.opcode`. A reply with endpoint 0xff
  and type 0x7f: the kernel logs `Finished SIO HMAC invalidation.` and
  goes on.
- **F6. Type 0x7f is from a pattern, not from a text.** Each of the four
  request and reply pairs that T2 names differs by 100. 0x1b plus 100 is
  0x7f. The kernel's own check then accepted it on our model.
- **F7. Behind that answer the boot goes on for 0.3 to 0.5 s** of kernel
  time, to a fault in another kernel thread beside the PPL enter code
  (Q15). No further access of the range of the SEP comes before it.
- **F8. The recommendation is O1** (Q14): a SEP device of our own with the
  mailbox and a boot ROM endpoint that answers this one request, and that
  logs every other message and does not answer it. It needs the operator,
  because the reply is not in a text and because the device then speaks
  for a SEP. This card builds nothing: the condition of its step 5 is not
  met (F3, F6).

## What the public texts say

Facts only. Nothing was copied.

**The mailbox.**

| Code | Fact | Text |
|---|---|---|
| SP1 | The SEP is a coprocessor behind an ASC, with the mailbox at +0x8000 of its block, like the other coprocessors | T1 "SEP", T2 `src/asc.c`, `src/sep.c` |
| SP2 | The queue to the coprocessor (A2I): control at +0x8110, the two halves of a message written at +0x8800 and +0x8808. The queue from the coprocessor (I2A): control at +0x8114, the two halves read at +0x8830 and +0x8838 | T1 "ASC", T2 `src/asc.c`, T4 `drivers/soc/apple/mailbox.c` |
| SP3 | In a control, bit 17 is "empty" and bit 16 is "full" (T1's page calls bit 16 "not empty"). Bit 0 is "enable" in T2's client | T2 `src/asc.c`, `proxyclient/m1n1/hw/asc.py`, T4 |
| SP4 | A message is 128 bits. The second half is unused by the SEP's ROM and by AppleSEPManager | T1 "SEP" |
| SP5 | Four interrupts in a row at the AIC. m1n1 polls the control | T1 "ASC", T2 |

**The message.** The first half, by T2 (`src/sep.c`, `hw/sep.py`): the
endpoint in bits 7 to 0, a tag in bits 15 to 8, the type in bits 23 to
16, a parameter in bits 31 to 24, data in bits 63 to 32. T1's page gives
the same fields with the type as bits 16 to 24 and the parameter as bits
25 to 31, which overlaps by one bit: T2 and T4 (`drivers/soc/apple/sep.rs`
of the Asahi kernel, type as 8 bits from bit 16) agree with each other.

**The endpoints.** T1 lists 15: twelve services (0x00, 0x08 to 0x18),
0xfd for discovery, and 0xfe and 0xff for the boot. T2 and T4 use 0xff
for the boot ROM and 0xfe for the shared memory message.

**The boot ROM's conversation**, as m1n1's client and the Asahi kernel
hold it:

| Request (endpoint, type) | Reply type | Text |
|---|---|---|
| 0xff, 2 (get status) | 0x66 (status OK) | T2 `hw/sep.py` |
| 0xff, 5 (boot TZ0) | 0x69, then 0xd2 | T2, T4 |
| 0xff, 6 (boot IMG4, data: the firmware's address in pages) with 0xfe, 0x18 (set shared memory) | 0x6a | T2, T4 |
| 0xff, 16 (get random) | 116, data: 32 random bits | T2 `src/sep.c` |
| 0xfd, type 0 from the SEP: an endpoint announced, its number in the parameter, four letters in the data | | T2, T4 |

A reply of the ROM has endpoint 0xff. In each of the four pairs the
reply type is the request type plus 100. No text states that as a rule.

**The flow.** T1: iBoot leaves the firmware in RAM, the kernel sends boot
TZ0 and then the IMG4, the SEP checks the firmware and starts its own
system (not RTKit), and the endpoints are set up. The firmware is
encrypted with a key of the chip (M10).

**The kernel's side** (T3, `xnu-8796.141.3`). `machine_lockdown` in
`osfmk/arm64/machine_routines.c` calls `pmap_lockdown_ppl`, then
`rorgn_lockdown`, then a function that a kext registered through
`set_invalidate_hmac_function`, if one did. The function is exported to
kexts (`config/Private.arm64.exports`). So this stop is the last step of
the lockdown, in the kernel's main thread, and the kext only registers
the function. `iokit/IOKit/IOHibernatePrivate.h` has the hibernation
image's HMAC fields of 48 bytes, and `osfmk/arm64/pal_hibernate.h` a
field for the address of "the hmac block registers". T3 does not have
AppleSEPManager.

**What no listed text says.** A request of type 0x1b, a request to
invalidate an HMAC, the reply to it, an error reply of the ROM, and what
"SIO" is. So the texts do not say how the kernel's request at this stop
is answered.

## The node in the filled tree

From the copy of the tree in the RAM of run s1 (`b2718/tools/node.py`):
names, sizes and `reg` numbers.

| Node | What |
|---|---|
| `/arm-io/sep` | 17 properties, 1 child. `compatible` has two names, `iop-sep` and `ascwrap-v4`. `device_type` is `sep`. `reg` has two ranges against `/arm-io`: +0x4240_0000 of 0x6c000 bytes, which is 0x2_4240_0000 in the machine's map, and +0x4205_0000 of 0x60000 bytes. Four interrupts, 253 to 256. An `iommu-parent`. Further names: `iop-version`, `sika-support`, `role`, `clock-ids`, `cpu-ctrl-filtered`, `self-power-gate` |
| `/arm-io/sep/iop-sep-nub` | 5 properties, 3 children. `compatible` is `iop-nub,sep`. `rom-panic-bytes`, `function-wait_for_power_gate` |
| `/arm-io/dart-sep` | 17 properties, 1 child `mapper-sep`, which is the SEP's `iommu-parent`. `reg` +0x412c_0000 of 0x4000 bytes, one interrupt |

The accesses of this card are all in the first range. The second range
and the DART are not touched before the panic.

## The trace

Run s1: the scratch build with E4 and S2, stop mode on, 75 s. The panic
is the one of MC6f, with the same caller, `Kernel text exec base +
0x2a79604`, at 3.356 s of kernel time. All 11 accesses are of 4 bytes, in
this order, after the last line of the region lock registers and before
the panic's trap. Offsets are against the node's first range.

| No. | Offset | Register (SP2) | Access | What |
|---|---|---|---|---|
| 1 | +0x8110 | A2I control | read | reads 0: no device |
| 2 | +0x8110 | A2I control | write | the value of run s1 was not brought back. With a control that reads bit 17 (run v0) the write has the bits 0 and 17: the kernel sets bit 0 |
| 3 | +0x8800 | A2I send, first half, low word | write | endpoint 0xff, tag 0, type 0x1b, parameter 0 |
| 4 | +0x8804 | the same, high word | write | the data field: 0 |
| 5 | +0x8808 | A2I send, second half, low word | write | 0 |
| 6 | +0x880c | the same, high word | write | 0 |
| 7 | +0x8114 | I2A control | read | reads 0, which has no "empty" bit |
| 8 | +0x8830 | I2A receive, first half, low word | read | reads 0: the reply's endpoint, tag, type and parameter |
| 9 | +0x8834 | the same, high word | read | reads 0 |
| 10 | +0x8838 | I2A receive, second half, low word | read | reads 0 |
| 11 | +0x883c | the same, high word | read | reads 0 |

**The reply that the kernel compares** is the first half read in no. 8
and 9. Its endpoint field is 0, and the kernel requires 0xff
(`rom_endpoint == response.endpoint`).

What the trace shows beside the message:

- The kernel accesses each 64-bit register of the mailbox as two words of
  32 bits. m1n1 and Linux use 64-bit accesses, and the model's mailbox
  (`vmlab-hv-devices/src/apple/mailbox.rs`) was built for those.
- The kernel polls. It uses no interrupt at this stop: in run v0 it reads
  the I2A control 272 times in 3 s.
- It writes no register of the ASC's own block (CPU control at +0x44) and
  nothing of the second range. It does not start the SEP's CPU and sends
  no boot message before this one.

## What the kernel expects, on three scratch answers

The scratch change S3 puts a mailbox of our own into the range, for
measuring only. Its A2I control reads "empty". Each run is one boot of
75 s with E4.

| Run | The mailbox | Stop mode | Accesses | Result |
|---|---|---|---|---|
| s1 | absent, as the machine is today | on | 11 | the panic of MC6f, line 298 of the kext's file, at 3.356 s |
| v0 | there, and never answers: the I2A control always reads "empty" | on | 278: no. 1 to 6, then 272 reads of the I2A control | panic `No response after 3 seconds`, line 241, caller `+0x2a79930`, at 6.543 s. The two SIO lines are at 3.461 s |
| v1 | answers with endpoint 0xff, type 0, all else 0 | on | 11 | panic `REQUIRE fail: invalidate_response == response.opcode \|\| announce_panic_opcode == response.opcode`, line 300, caller `+0x2a795b8`, at 3.628 s |
| v2 | answers with endpoint 0xff, type 0x7f, all else 0 | on | 11 | `Finished SIO HMAC invalidation.` 1.4 ms after the line `config = 0`. The boot goes on (below) |
| v3 | as v2 | off | 11 | the same line. The boot goes on (below) |

So at this stop the kernel expects of the SEP, in order:

1. **X1.** A mailbox whose A2I control it can read and write (it sets
   bit 0).
2. **X2.** A reply within 3 s, seen by polling the I2A control for a
   cleared bit 17.
3. **X3.** The reply's endpoint is 0xff.
4. **X4.** The reply's type is one of two values that the kext calls
   `invalidate_response` and `announce_panic_opcode`. 0x7f is one of
   them. Which of the two it is was not measured. The log line
   `Finished SIO HMAC invalidation.` and the boot going on speak for
   `invalidate_response`. The second value is not known.
5. **X5.** The tag, the parameter and the data of the reply were 0 in v2 and v3
   and the kernel accepted that. Whether it reads them was not measured.

The kernel log of run v2 after the lockdown line, addresses left out:

```
[3.629781]: CTRR (MMU) Begin: <address> End: <address>, setting lockdown
[3.630881]: Beginning SIO HMAC invalidation...
[3.631193]: SIO HMAC invalidation config = 0
[3.632558]: Finished SIO HMAC invalidation.
[3.672691]: PMRD: PMTraceWorker <address>
```

## The next stop behind the answer (scratch only)

With the answer of v2 the kernel leaves the lockdown and starts IOKit:
24 log lines of the power management root domain follow. No access of
the range of the SEP follows in either run: the count stays at 11. Then
the kernel panics, in a different form in each run.

| | Run v2 (stop mode on) | Run v3 (stop mode off) |
|---|---|---|
| Panic | `Kernel data abort.` | `Invalid kernel stack pointer (probable corruption).` |
| Kernel time | 4.097 s | 3.542 s |
| `pc` | `Kernel text exec base + 0xc28` | `+ 0x77ec` |
| `lr` | `+ 0x7fac` | `+ 0x7ff840` |
| ESR | class 0x25, a write, fault status 0x5 | the same |
| FAR | below 0x4000 | below 0x4000 |
| Thread | tid 123 of 45, pid 0 | tid 123 of 44, pid 0 |
| Kexts listed | 74, the last started `com.apple.iokit.IOGraphicsFamily` | 59, the last started `com.apple.iokit.IOSCSIArchitectureModelFamily` |
| Panic's caller | `+ 0x7dccf8` | `+ 0x7dccf8` |

The backtrace of run v2 has 21 frames. Four of them, `+0x77f8`,
`+0x7fac`, `+0x177f24` and `+0xfd980`, lie beside the enter stub of the
PPL (`+0x7e94` to `+0x7f94` in MC6f) and the caller of MC6f's refused
call (`+0x177644`). So a second kernel thread, not the main thread of the
lockdown, faults with a write to a low address on its way into or out of
a PPL call. That is a question of the CPU model again. It was not traced:
it lies behind an answer that the model does not give (Q15).

## The options

What "the texts say the kernel then does" is thin for every option: T3
has no AppleSEPManager, and T1's page calls itself incomplete. Where a
row says "measured", it is a scratch run of this card.

| Code | The stand-in | What the kernel then does | Cost and limits |
|---|---|---|---|
| O1 | A SEP device of our own in the node's first range: the ASC's mailbox with 32-bit accesses and bit 0 of the control, and a boot ROM endpoint that answers type 0x1b with type 0x7f. Every other message gets a log line and no reply | Measured (v2, v3): the HMAC step finishes and the boot goes on past the lockdown. By T1 the kernel later sends boot TZ0 and the IMG4. With no reply to those, what it does is not in a text. The one measured case of a silent ROM is a panic after 3 s (v0) | S. The reply type is by a pattern and by the kernel's own check on our model, not by a text (F6): mark D, and KX1's item 2 does not cover it. The device then says "the HMAC is invalid" for a machine that has no hibernation image and no such key, which is true of our machine |
| O2 | The boot conversation of the texts as well: get status, boot TZ0, boot IMG4 with the shared memory message, and the discovery on 0xfd with no service (EM3's second case) | By T1 the kernel then sets up the endpoints: the xART store, the key store and the rest. No text has a format for one (M10, EO2) | M, and unknown after. A reply 0x6a says that the SEP accepted its firmware and runs its system. No firmware runs (KX2), so that reply is not true of our machine. This is EO2's ground and MQ6, which the operator has not answered. An RTKit-shaped stand-in, as the card names it, is not possible: by T1 the SEP does not speak RTKit, and the first message is in the SEP's own format |
| O3 | The tree without `/arm-io/sep` | By T3 the lockdown calls the function only if a kext registered one. Whether AppleSEPManager registers it without the node is not in a text. T1 and the design (S5, B5, ST4) name other users of the SEP: the key store and the data volume | S to try. It needs MQ4, which is not answered and whose recommendation is "devices outside the goal line only": the SEP is inside it. Removing a node so that a step of the lockdown does not run is close to ST5 |
| O4 | A mailbox that is there and silent (EM3's first case) | Measured (v0): panic `No response after 3 seconds` | None. It moves the stop by 3 s |
| O5 | Stop here (EO4) | The macOS path ends at the lockdown, 3.5 s into the kernel | None |

**The recommendation: O1, as one small card, if the operator agrees to
Q14.** The reasons:

- It is the smallest stand-in that the measurements support, and the
  only one whose single answer is true of our machine.
- It does not turn a check of the guest off (ST5). The kernel asks the
  SEP's ROM to invalidate a key and requires an answer from the ROM's
  endpoint with the type of a done invalidation. A device that has no
  such key answers that the key is not valid.
- It keeps KX1's item 3 for everything else: a message with no public
  meaning is logged and not answered, and the model does not guess. So
  the next message that the kernel sends to the SEP shows in the log by
  endpoint and type, which is what MS3 wants to measure (EM2, EM4).
- It decides nothing of DP2. O2 and EO2 stay open, and O1's device is
  the place where either would be built.

What a card for O1 has to build, by the trace: the node's first range
as a device (tier `asahi:T2` for the block, the mailbox at +0x8000), the
mailbox's registers under accesses of 4 bytes at both words (X1, no. 3
to 11), bit 0 of the A2I control kept, the reply in the same write that
sends the message (the kernel polls at once), no interrupt line until a
trace shows the kernel waiting for one, snapshot and reset, and tests
with made-up messages: the request of F2, a request of another type, a
message to another endpoint, a message written as two words and as one.

Not recommended: O2 before the operator answers MQ6, O3 before MQ4 and
because of ST5, O4.

## Why this card builds nothing

Step 5 of the card allows the smallest option to be built if it is "a
mailbox answer of a few words that the texts fully describe". The answer
is a few words, and the texts describe the mailbox and the format of the
message. They do not describe the request of type 0x1b or its reply
(F3). The reply type 0x7f is our inference from four pairs and from the
kernel's check (F6). So the condition is not met, and the code is
unchanged.

**An assumption of the card that is not exact.** O2 in the card is "an
RTKit-shaped stand-in for the endpoints the boot uses". By T1 the SEP
runs a system of its own and not RTKit, and the trace agrees: the first
message is a SEP message to endpoint 0xff, with no RTKit management
message before it. The O2 above is the SEP-shaped equivalent.

## The rows (HM4)

No new register, no new row, no change of the model.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the scratch worktree and its build are removed, and no `vmlab-hv` of the
work folder runs. The same two checks after the work are in the card's
report beside `just ci::check`. A copy of the four files of the boot set
(mode 0400, in a folder of mode 0700), the five runs, the tools and the
scratch diff stay under `/home/vmlab/src/stc/b2718`.

What left helios: vmlab-hv's own log lines, the offsets, sizes and
directions of the 11 accesses, the bit numbers of the control write, the
header fields of the one message that the kernel sent, whether its other
words are 0, the property names, sizes and `reg` numbers of three nodes,
offsets against the kernel text exec base, the class and status of an
ESR, counts, kext names, kernel times, and the lines of the kernel's log
and panic texts quoted above with every address and the path of Apple's
build root left out. No other value of a register, of a property or of
the guest's memory left helios.

## Questions for the operator (MC6g)

- **Q8** stays open. Every step past the kext's start is still reachable
  only with `BNCH` filled on a scratch build.
- **Q12** is answered as far as a trace can: F1 to F6, and the options
  above.
- **Q14. May the model get the SEP device of O1?** *Answered on
  2026-12-17 by the operator: O1 (section "MC6i" below, `DESIGN.md` S5
  "E5").* A mailbox at the
  node's address and a boot ROM endpoint that answers the request of
  type 0x1b with type 0x7f and nothing else. Two things make it the
  operator's: the reply type comes from a pattern and from the kernel's
  own check on our model, not from a text (KX1), and the device speaks
  for a SEP, which the design leaves to DP2 (E4, MQ6). Recommended: yes,
  with the reply marked D and every other message logged and not
  answered.
- **Q15. The stop behind it.** *Answered by card #2723 (section "MC6i"
  below): a fault of our model, an `ERET` in the guarded level, fixed.*
  With the answer of O1 the next stop is a
  fault of a second kernel thread beside the PPL enter code, at 3.5 to
  4.1 s (the table above). It can be traced only after Q14, or on a
  scratch build with S3. A card for it would use the register method of
  MC6f.
- **Q11** and **Q13** stay open.

## Sources read (MC6g)

T1, at `91f1406b`: `docs/hw/soc/sep.md` (the message format, the
endpoint table, the boot flow, the notes on the firmware) and
`docs/hw/soc/asc.md` (the ASC registers and the mailbox). T2, m1n1
v1.9.9: `src/sep.c`, `src/sep.h`, `src/asc.c`,
`proxyclient/m1n1/hw/sep.py`, `proxyclient/m1n1/hw/asc.py` (the names of
the control bits) and the head of `proxyclient/m1n1/trace/asc.py`. T4,
the Asahi kernel at tag `asahi-7.3.4-2`: `drivers/soc/apple/sep.rs` and
the register names of `drivers/soc/apple/mailbox.c`. T3,
`xnu-8796.141.3`, for facts only: `osfmk/arm64/machine_routines.c`
(`machine_lockdown`, `set_invalidate_hmac_function`),
`config/Private.arm64.exports`, `osfmk/kern/startup.c` (the call of
`machine_lockdown`), `iokit/IOKit/IOHibernatePrivate.h`,
`osfmk/arm64/pal_hibernate.h`, `osfmk/arm64/hibernate_ppl_hmac.c`. No
text outside the design's list was read. Nothing was copied.

# MC6h: the boot stage fills `BNCH` alone (Q8 = O2), and the real build reaches the SEP stop

The report of card #2721. The operator answered Q8 on 2026-12-17 with O2
in the narrowed form of MC6c: `BNCH` alone. This card builds that answer
and boots the real build, with no scratch change, for the first time past
the start of AppleImage4. Every fact is *measured* on helios on
2026-12-17/18, as the account vmlab, by the checklist F5, in the work
folder `b2721`, with the boot set and the description of MC6.

By V6 and MD10 this section holds node and property names, sizes, counts,
offsets and lines of the kernel's own output with every address left out.
It holds no value of a property of the user's tree. The one value named
is ours: 48 bytes of zeros. No Apple binary was disassembled or changed
(MD2, MD3). The runs stay on helios under `/home/vmlab/src/stc/b2721`
(F4, C2).

## The result in short

- **Q8 is answered and built.** The boot stage writes one property of the
  boot manifest: `BNCH` in `/chosen/manifest-properties`, 48 bytes of
  ours, mark TR (`DESIGN.md` V3q). It writes no property of the local
  policy and no other manifest property.
- **The real build passes 3.30 s.** The pushed commit of the card's
  branch, built with no scratch change, goes past the start of
  AppleImage4 in both runs.
- **It reaches the stop that MC6f recorded,** the panic of
  AppleSEPManager after `SIO HMAC invalidation config = 0`, with the same
  text and the same caller offset. Nothing new stops the boot between the
  kext's start and that panic.
- **Q12 (the SEP) is the next question.** It no longer needs a scratch
  build.

## The change

`macos_tree::FILLS` gains one row, class V3q: node
`/chosen/manifest-properties`, property `BNCH`, written where the tree
has the node, from `Source::BootNonceHash`. The value is the constant
`macos_tree::BOOT_NONCE_HASH`: 48 bytes of zeros, the size of a SHA-384
digest and of `/chosen` `boot-manifest-hash`.

**Why zeros, and not a digest of a nonce of ours.** MC6c suggested to
derive the value from a nonce of ours, so that zeros are not read as a
wildcard. This card does not do that, for three reasons. The boot stage
holds no boot nonce: `/chosen` `boot-objects-nonce` has no source (V3f,
pending MC11), and the answer to Q8 allows no second property. A digest
of a made-up nonce would look like the record of a verification, and our
stage verified no manifest. And every stop past the kext (MC6d, MC6e,
MC6f) was measured with zeros, so the real build is the build that was
measured. The constant's comment says this. The value is no wildcard by
what was measured: the kext stores it as the shadow that a manifest's
nonce is validated against (MC6c F3, T3), and no manifest that Apple
signed carries a nonce that hashes to it.

**The tests** (made-up trees only, F1), in `macos_tree/tests.rs`:

- `the_boot_nonce_hash_is_the_one_manifest_property_that_the_fills_write`:
  on a made-up tree with the five nodes of MC6c (`manifest-properties`
  and `manifest-object-properties` with placeholder slots,
  `boot-object-manifests`, `secure-boot-hashes`, `asmb`), the filled tree
  has `BNCH` with the 48 bytes. It is the only property that the fills add
  under those five nodes. No property whose name starts with `lp-`, and
  no `love`, is anywhere in the filled tree. The fills make no node, and
  a tree without the node gets no `BNCH`.
- `the_table_names_no_policy_property_and_one_manifest_property`: by the
  table alone, one row names a manifest or policy node, it is `BNCH`, and
  no row names `lp-smb0`, `lp-smb1`, `lp-spih` or `love`.
- `every_row_of_the_table_is_a_class_of_v3` now lists V3q.

`DESIGN.md` records the decision at V3 (the row V3q and the paragraph
"V3q, the decision"), with the date, the operator and the constraints.

## The runs

Two boots, r1 and r2, of the 13.5 boot set (the four files of MC6) on a
release build of the card's commit `99f60b5b3`, in a detached worktree
under `b2721/src` with an empty `git status --porcelain`. Eight cores,
8 GiB, the stop mode on, `-v serial=3`, no guest trace, 90 s of host time
each. Both ended by the tool's pause and quit, exit 0.

**The filled tree, read back from the guest's RAM** (names, sizes and
whether the bytes are all zero, by `b2721/tools/tree.py`):

| Node | Properties | Of four letters | `lp-*` or `love` |
|---|---|---|---|
| `/chosen/manifest-properties` | 53: the 50 slots as zeros, `name`, `AAPL,phandle`, and one new | `BNCH`, 48 bytes, all zero | none |
| `/chosen/manifest-object-properties` | 52: the 50 slots as zeros, `name`, `AAPL,phandle` | none | none |
| `/chosen/boot-object-manifests` | 2 | none | none |
| `/chosen/secure-boot-hashes` | 2 | none | none |
| `/chosen/asmb` | 2 | none | none |

So the real tree holds what the tests demand of the made-up one.

**The stop.** Both runs end in the panic of MC6f:

```
panic(cpu 0 caller <address>): "REQUIRE fail: rom_endpoint == response.endpoint @ void invalidate_hmac_command_seprom():298:<path>/AppleSEPManager/SEPHibernation/InvalidateHmac.cpp: " @InvalidateHmac.cpp:298
```

The path of the build root in the text is left out.

| | r1 | r2 | MC6f (scratch, e1 and e2) |
|---|---|---|---|
| `mach_absolute_time` of the panic | 3.715 s | 3.522 s | 3.525 s, 3.517 s |
| Caller | `Kernel text exec base + 0x2a79604` | the same | the same |
| Thread | pid 0, tid 101 | the same | the same |
| Loaded kexts in the panic | 17 | 17 | 17 |
| Last started kext | `com.apple.AppleSystemPolicy` | the same | the same |
| Lines of the panic text | 96 | 96 | |
| Reads that no device decodes, in the log of vmlab-hv | 10 | 10 | 1 and then 9 |
| Stop lines of the stop mode | 0 | 0 | 0 |

The kernel's log of run r1 before the panic:

```
[    3.673524]: initialized PPL provisioning profile data
[    3.674950]: attempting to load 1 external trust cache modules
[    3.676598]: loaded external trust cache module: 0
[    3.677827]: completed loading external trust cache modules
[    3.686838]: CTRR (MMU) Begin: <address> End: <address>, setting lockdown
[    3.688043]: Beginning SIO HMAC invalidation...
[    3.688419]: SIO HMAC invalidation config = 0
[    3.767796]: MACH Reboot
```

The times of r1 are about 0.19 s later than those of r2 and of MC6f. The
order of the lines, the caller and the counts are the same. The kernel's
clock follows the model's counter and the load of helios, which ran a
`just ci::check` at the same time, so the difference is not looked into.

The stop of the real build before this card, at 3.30 s on the missing
`BNCH`, is gone. Between the start of AppleImage4 and the panic the real
build passes, with no scratch change, each step that MC6d, MC6e and MC6f
measured on scratch builds: the trust cache table (one module loaded),
`TPIDR_GL2`, the guarded write of `SPRR_PERM_EL1`, and the lock of the
read-only region.

Not measured here: the nodes of the ten reads with no device were not
named again (MC6f names them: one of `/arm-io/sep`, nine of
`/arm-io/pmgr` by the panic code), and the runs had no guest trace.

## The rows (HM4)

No new register and no new device row. One value of the tree is new and
is marked TR: `BNCH` of V3q. It rests on the trace of MC6c (the kext
demands the name, reads 48 bytes, compares nothing at its start). What
may show it wrong: a later evaluation of a manifest against the shadow
(MS4, B4), which is expected to fail by ST3 with any value of ours.

## F5 step 2, and the handling of the files

Before the work: `git status --porcelain` of the card's checkout was
empty and `just ci::apple-assets` passed (38 tests). After the last run
the worktree `b2721/src` and its build are removed, and no `vmlab-hv` of
the work folder runs. The same two checks after the work are in the
card's report beside `just ci::check`. The four files of the boot set
(mode 0400, in a folder of mode 0700, copied on helios from `b2715/set`),
the two runs and the tools stay under `/home/vmlab/src/stc/b2721`.

What left helios: counts and sizes of properties with their names and
whether the bytes of `BNCH` are all zero (a value of ours), the first
line of the panic with the address and the path of Apple's build root
cut, the kernel version line of the panic text, the eight log lines
above with addresses cut, kernel times, the caller as an offset, and
counts. The tools of the work folder cut a build root path before they
print (`run.sh`, `sum.py`), as those of `b2715` do. No value of the
user's tree and no string of an Apple file left helios.

## Questions for the operator (MC6h)

- **Q8** is answered (O2, `BNCH` alone) and done.
- **Q12 (the SEP)** is the next stop of the real build, as MC6f states
  it. Its first card can now run on the real build.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6h)

None new. The names and sizes are those of MC6c, by T3
(`EXTERNAL_HEADERS/img4/nonce.h`, `bsd/kern/code_signing/ppl.c`) and the
trace. Nothing was copied.

# MC6i: a SEP device of ours answers the ROM's HMAC request (Q14 = O1), and the data abort behind it is an `ERET` in the guarded level

The report of card #2723. The operator answered Q14 on 2026-12-17 with
O1. This card builds that device, boots the real build past the SIO HMAC
stop, traces the stop behind it (Q15 of MC6g), finds its cause in our CPU
model, fixes it, and records the stop after it. Every *measured* fact is
from helios on 2026-12-17/18, as the account vmlab, by the checklist F5,
in the work folder `b2723`, with the boot set and the description of MC6.
The branch has card-2721 merged (`BNCH`, Q8 = O2), so the real build
reaches the stop with no scratch change.

By V6 and MD10 this section holds names, offsets, sizes, counts, bit
numbers, the header fields of a message in the public format, and lines
of the kernel's own output with every address left out. No Apple binary
was disassembled or changed (MD2, MD3), and no word of the guest's code
was read: the trace gives block start addresses, the sizes and the kinds
of loads and stores, and the accesses of the registers of SPRR and GXF.
The tools cut the path of Apple's build root out of every line they
print.

## The result in short

- **F1. The SEP device is in.** `vmlab_hv_devices::apple::sep`, at the
  first range of `/arm-io/sep` (0x2_4240_0000, 0x6c000 bytes): the
  mailbox under accesses of 32 bits and of 64 bits, bit 0 of the A2I
  control kept, and a boot ROM endpoint that answers type 0x1b with type
  0x7f and nothing else. Every other message gets a log line and no
  reply. `DESIGN.md` S5 "E5" records the decision and its limits.
- **F2. The real build logs `Finished SIO HMAC invalidation.`** at
  3.523 s of kernel time (run r1, commit `c292bcdca`, stop mode on, no
  scratch change), 1.5 ms after `SIO HMAC invalidation config = 0`. The
  device's log has one message of the kernel: endpoint 0xff, tag 0, type
  0x1b, parameter 0, data 0. No other message reaches the SEP in any run
  of this card.
- **F3. The stop behind it is the one of MC6g F7,** now on the real
  build: `Kernel data abort.` at 3.686 s, pc `Kernel text exec base +
  0xc28`, a write to an address below 0x4000, in a second kernel thread.
- **F4. Its cause is a fault of our CPU model.** An interrupt is taken
  while the kernel's guarded code (the PPL) runs. The kernel serves it at
  the normal level and enters the guarded level again, and there the
  guarded code writes `ELR_GL1` and `SPSR_GL1` and runs `ERET`. The model
  returned an `ERET` in a guarded level through `ELR_EL2` and `SPSR_EL2`
  (a choice of `asahi:Z18`, mark D), which held the address of an older
  interrupt. So the guarded code's registers went on in a zeroing loop of
  the kernel, which wrote to a small number.
- **F5. The fix:** an `ERET` in a guarded level returns through the
  guarded bank, `ELR_GL` and `SPSR_GL`, and stays guarded. Mark TR. Two
  tests on made-up code.
- **F6. With the fix the boot goes 1.6 s further,** to 5.3 s of kernel
  time, 97 to 99 kexts and 143 to 172 threads. The next stop of the real
  build is the panic `AppleARMWatchdogTimer: clock speed 0 does not match
  absolute time` (Q16). One scratch run stopped 0.4 s earlier at an
  assertion of `AppleT8103MemCacheController` (Q17).

## The device

What the card builds, by the trace of MC6g (X1 to X5):

| Part | What | Mark |
|---|---|---|
| The block | `apple::map::SEP`, the node's first range, 0x6c000 bytes. V4 checks `reg` 0 of `/arm-io/sep` of a user's tree against it (`model_map`). Our own tree of the m1n1 path does not name it | TR: the address is the `reg` of the J274's tree as MC6g measured it. No open tree has the node |
| The mailbox | `mailbox.rs` at +0x8000, the AP's side: the two controls, the send of A2I, the receive of I2A. `Mailbox::read_word` and `write_word` take each 64-bit register as two words of 32 bits. An access of 64 bits is the two words, low first, so m1n1's and Linux's accesses behave as before | E for the layout (T1, T2, T4). D: the high word of the second half queues a message and takes one off |
| Bit 0 of the A2I control | Kept as written, read back, cleared by a reset. It changes nothing else. On every ASC of the model, since the mailbox is shared | TR (MC6g X1) |
| The one answer | A message to endpoint 0xff of type 0x1b gets a reply from endpoint 0xff with the same tag, type 0x7f, parameter 0, data 0, second half 0, in the write that sends it | TR: the reply type is an inference (MC6g F6) |
| Every other message | One log line at `info`: endpoint, tag, type, parameter, data, second half. No reply. The SEP takes it off A2I, so A2I does not fill | by Q14 = O1 |
| The rest of the block | Reads 0, drops a write, the first access of an offset is logged. The ASC's own registers and the IOP's side of the mailbox are among it: the guest cannot put a message into I2A | by the trace: no access outside the mailbox |
| Interrupts | None | by the trace: the kernel polls |
| Snapshot and reset | The mailbox, in the section `apple/sep`. A snapshot from before the card has no section, and the device resets | |

Not built, by the limits of the decision: the boot conversation (get
status, boot TZ0, boot IMG4), the shared memory message, the endpoint
discovery, a reply that says the SEP accepted its firmware, a service.
MQ6 stays open. The node stays in the tree.

**The tests** (made-up messages, no value of an Apple file):

- `apple/mailbox/tests.rs`, 6 new: a message sent as four words, a
  message read as four words, words and whole registers mixed, an offset
  between two registers, bit 0 of the control with its snapshot and
  reset, a section from before the card.
- `apple/sep/tests.rs`, 12: the fields of the public format, the reset
  state, bit 0, the request as four words with the reply in the same
  write, the tag kept, the request as two registers of 64 bits, eleven
  other messages each logged and not answered (the ROM's four requests
  of the open texts, another type, the reply type as a request, the
  shared memory endpoint, the discovery endpoint, a service endpoint, a
  message of zeros), the rest of the block, a write of a part of a word,
  snapshot, reset, and I2A filled by replies that nobody reads.
- `vmlab-hv-vmm` `apple/tests.rs`, 1: the block in the machine's map and
  in `model_map`, not in our own tree, the request and a silent message
  through the machine's bus, the machine's reset.
- The S1 seam, `s1_apple_macos.rs`: the test kernel of F1 drives the
  mailbox in words as the kernel of macOS does (the bytes of
  `macos-test-kernel.S` assembled again), and the test holds the two
  controls, the reply and the silence after a request of type 2, and the
  two log lines of the device.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs. "Real" is
the pushed commit of the card's branch with no scratch change. S4 is a
scratch change that is in no commit: one line on stderr for each event of
the guarded level (an exception taken while guarded, `genter`, `gexit`,
an `ERET` while guarded) and for each access of a register of SPRR and
GXF, and the region lines of the trace without the trace
(`b2723/tools/patch4.py`, kept as `b2723/scratch.diff`, 78 lines, in the
worktree `b2723/scr`, never pushed).

| Run | Build | Stop mode | Trace | Result |
|---|---|---|---|---|
| r1 | real, `c292bcdca` | on | none | `Finished SIO HMAC invalidation.` at 3.523 s. Data abort at 3.686 s, tid 119, 20 kexts |
| t1 | real, `c292bcdca` | on | `class=0x25,pc=__TEXT_EXEC+0xc28` | the first match is a fault of the zeroing loop at a kernel address that the kernel serves. The panic's FAR is another small number than in r1 |
| t2 | real, `26b289f9c` | on | `class=0x25,far_below=0x4000`, rings of 6000, 8000 and 4000 | the fault, with the 6000 blocks before it |
| e1 | S4 on `26b289f9c` | on | none | the events of the guarded level up to the fault (below) |
| r2 | real, `b48e0916c` (the fix) | on | none | no data abort. The watchdog panic at 5.332 s, 97 kexts, 172 threads |
| r3 | real, `b48e0916c` | off | none | the same panic at 5.422 s, 99 kexts, 143 threads |
| e2 | S4 on `b48e0916c` | on | none | 12 interrupts taken while guarded, 12 `ERET` while guarded, each to the ELR of the guarded bank. The assertion of the memory cache controller at 4.957 s, 81 threads |

Each of r1 to r3 has 9 log lines of an access with no device, as the
runs of MC6h. Run e2 has 17.

The kernel log of run r1 from the lockdown on, addresses left out:

```
[3.519880]: CTRR (MMU) Begin: <address> End: <address>, setting lockdown
[3.521195]: Beginning SIO HMAC invalidation...
[3.521633]: SIO HMAC invalidation config = 0
[3.523087]: Finished SIO HMAC invalidation.
[3.945347]: MACH Reboot
```

## The stop behind the SEP: the trace

The panic of run r1: `Kernel data abort.`, cpu 0, at 3.686 s, pc `Kernel
text exec base + 0xc28`, ESR class 0x25, a write, fault status 0x5, FAR
below 0x4000, thread tid 119 of 20, pid 0, the panic's caller `+
0x7dccf8`, the last started kext `com.apple.driver.AppleARMPlatform`. It
is the stop of MC6g F7. The `lr` of the panic is in the PPL's code and
differs from run to run (`+0x7ff270` in r1, `+0x7fe0a4` in e1), and so
does the FAR (3 in r1, 0x49 in t1, 0x43 in t2, 1 in e1).

**What `+0xc28` is (t1).** Two blocks alternate before the first match,
`+0xc28` with four stores of 16 bytes of zeros each, and `+0xc2c` with no
access: a loop that zeroes 64 bytes per round. It is no exception vector.
The first match of t1 is a fault of that loop at a kernel address, which
the kernel serves and which is no stop.

**The path to the fault (t2).** The spec needed a new key: the FAR is a
small number that changes, so `far=` cannot name it. `far_below=0x4000`
matches a FAR below a bound (`vmlab_hv_tcg_aarch64::trace`, with tests).
The last blocks before the fault, as offsets against `__TEXT_EXEC`:

| Blocks | Start | What |
|---|---|---|
| many | `+0x180248` to `+0x18b40c`, `+0x189a48` to `+0x189aa8` | the kernel at the normal level. No block of the guarded level in the 700 blocks before |
| 6 | `+0x7900` to `+0x7948` | 3 loads and 2 stores, then into the enter stub of MC6f past its head |
| 9 | `+0x7ed4` to `+0x7f0c` | the enter stub, no access. The last block ends in `genter` |
| 12 | `+0x7e8000` to `+0x7e8094` | the guarded entry, 2 loads and 1 store |
| 10 | `+0x7edb18` to `+0x7edba8`, with `+0x11fd0` and `+0x11ff4` between | a guarded function that the entry jumps to. Its last block makes 48 loads from kernel addresses and no store: 45 of 16 bytes and 3 of 8 bytes |
| 1 | `+0xc2c` | the second block of the zeroing loop, entered from the block of 48 loads, not from the loop's head |
| 1 | `+0xc28` | the store of the loop faults: the register that holds its address holds a small number |

So the guarded function loads a whole register state and leaves to the
middle of a loop that it did not call, with registers that are not the
loop's: two of them hold places of the guarded function's own code, one a
place beside the PPL's state in `__DATA`, others small counts. The
registers and the address do not belong together.

**The events of the guarded level (e1).** One boot gives 193 `genter`,
193 `gexit`, 2 exceptions taken while guarded and 1 `ERET` while guarded.
The last events before the panic, in order:

| No. | Event | What |
|---|---|---|
| 1 | an interrupt is taken while guarded | at `+0x8046f8`, in the PPL's code, from GL2 to GL2 through the guarded bank (vector offset 0x100) |
| 2 | the guarded vector reads `ELR_GL1`, `SPSR_GL1`, `FAR_GL1`, `ESR_GL1`, `TPIDR_GL2` | `ELR_GL1` reads `+0x8046f8` |
| 3 | it writes `ELR_GL1` with `+0x78c4`, `SPSR_GL1`, and `ASPSR_GL1` with 0, and runs `gexit` | to `+0x78c4`, at the normal level: the kernel serves the interrupt |
| 4 | `genter` at `+0x7948` | the kernel enters the guarded level again, by the path of t2 |
| 5 | the guarded code reads `ASPSR_GL1` (0), `ESR_GL1`, `SPSR_GL1`, `SPRR_PERM_EL1`, `TPIDR_GL2` | the entry check of MC6f |
| 6 | it writes `ELR_GL1` with `+0x8046f8` and `SPSR_GL1` with the PSTATE that no. 2 read | the interrupted place and state. It does not write `ASPSR_GL1` |
| 7 | **`ERET` while guarded** | the model returns to `ELR_EL2`, which holds `+0xc28`, with `SPSR_EL2`. `ELR_GL1` holds `+0x8046f8` |
| 8 | a data abort is taken while guarded | at `+0xc28`, FAR 1: the fault of the panic |

## The cause

The kernel's guarded code goes back to guarded code that an interrupt
left by writing `ELR_GL1` and `SPSR_GL1` and running `ERET`, with
`ASPSR_GL1` at 0. On the chip that returns to the interrupted guarded
code, or no interrupt in the PPL would be survived. So an `ERET` in a
guarded level returns to ELR of the guarded bank with the PSTATE of its
SPSR, and it stays guarded without reading ASPSR (`gexit` is the
instruction that reads it).

The model had the rule "an `ERET` while guarded stays guarded" with the
registers of the normal level, `ELR_EL2` and `SPSR_EL2`. It was a choice
of `asahi:Z18` with the mark D: m1n1 runs no `ERET` in a guarded level,
and T1's page "SPRR and GXF" does not say. `ELR_EL2` held the place of
the last interrupt of the normal level, which in these runs is the
zeroing loop. This is a fault of our model (HM4, P4) and no value that a
public text would have to give (not ST1): the address that the return
must reach is the guest's own write.

Why MC6g saw two forms of the panic: the place that `ELR_EL2` holds and
the registers of the PPL depend on when the interrupt comes. With the
stop mode off the same wrong return ended in `Invalid kernel stack
pointer`.

What the trace does not say:

- **A7.** Whether an `ERET` in a guarded level with a set bit 0 of
  `ASPSR_GL1` behaves in another way. The model: no (TR). The kernel
  leaves the register at the 0 of the `genter`.
- **A8.** Whether `ERETAA` and `ERETAB` in a guarded level use the same
  bank. The model: yes (D). No guest runs one there.
- **A9.** What an `ERET` in a guarded level does when its SPSR names a
  lower level. The model keeps what it did before (D).

## The change

- `vmlab-hv-tcg-aarch64/src/gxf.rs`: `return_bank`, the bank that an
  exception return goes through while the level runs guarded. The header
  has the new paragraph "The return while guarded" with its mark TR and
  the trace, and the old choice is out of the list of D choices.
- `vmlab-hv-tcg-aarch64/src/exception.rs`: `return_address` gives ELR of
  the guarded bank while guarded, and `exception_return_to` takes SPSR
  from the same bank. `exec.rs`: the checked return (`ERETAA`, `ERETAB`)
  authenticates that address.
- Tests on made-up code: `gxf.rs`
  `an_eret_while_guarded_returns_through_the_guarded_bank_and_stays_guarded`
  (with ASPSR 0 and 1, the stack pointer of the guarded side, the PSTATE
  of the bank, the normal level's registers untouched, `gexit` and a
  normal `ERET` after it), and `vmlab-hv-vmm` `apple/cpu/tests.rs`
  `an_eret_in_the_guarded_level_of_el2_goes_to_elr_gl1_and_stays_guarded`,
  a flat image of our own at EL2 on each core type under the stop mode,
  in the order of the kernel: `genter`, `ELR_GL1` and `SPSR_GL1` written
  in GL2, `ERET`, with `ELR_EL2` pointing at a place that must not run.
- The trace's key `far_below`, with tests of the match and of the parse.

## The next stop

With the fix the real build takes every interrupt in the PPL and goes on
(run e2 counts 12 in 5 s, each returned to the ELR of the guarded bank).
Run r2, stop mode on:

- The panic `"AppleARMWatchdogTimer: clock speed 0 does not match
  absolute time"`, line 197 of the kext's file, cpu 0, at **5.332 s** of
  kernel time, caller `Kernel text exec base + 0x9bfda8`, thread tid 200
  of 172, the last started kext `com.apple.driver.AppleARMWatchdogTimer`,
  97 kexts listed. Run r3, stop mode off: the same text and caller at
  5.422 s, 99 kexts.
- Between `Finished SIO HMAC invalidation.` and the panic the kernel
  logs about 110 lines: the power management root domain, the
  graphics family, `AppleCredentialManager`, the BSD copyright, `MAC
  Framework successfully initialized`, the buffer headers, two lines of
  AMFI, and the first lines of drivers.
- No further message reaches the SEP: the device's log has the one
  request.

What the tree says of the watchdog's clock, from the filled tree of run
r2 (names, sizes, and whether all bytes are zero): `/arm-io/wdt` has 15
properties, among them `clock-ids` of 4 bytes, not zero, and no property
with a frequency. `/arm-io` has `clock-frequencies` of 384 bytes, **all
zero**. On a real machine the boot loader fills that table, as it fills
the nodes of V3. So the clock that the watchdog names has the speed 0
because the boot stage does not fill the table. That is a missing fill of
V3 and a question of which values (Q16). It was not traced: the reading
of the table by the kext is an inference from the panic text and the two
properties.

**A second stop that races the first.** Run e2, slowed by the lines of
S4, stops at 4.957 s at the panic `"Assert failed:
pDSIDLimits_T8103[dsidGroup] != 0"`, line 4083 of the file of
`AppleT8103MemCacheController`, caller `+ 0x170004c`, with 17 accesses
with no device against 9. The real build did not reach it in two runs.
Whichever comes first depends on the order in which the kernel's threads
start the drivers (Q17).

## The rows (HM4)

No new register of the CPU and no new row of `M1_ROWS`. The parts with a
mark that this card adds or changes:

| Part | Mark | What may show it wrong |
|---|---|---|
| The SEP's reply type 0x7f | TR | a kernel that reads the reply's type as another answer. The 13.5 kernel logs the invalidation as finished |
| Bit 0 of the A2I control, kept | TR | a driver that waits for the bit to do something |
| The address of the SEP's block | TR | V4 refuses a tree that says another |
| The word of a message that queues it and that takes it off | D | a guest that writes or reads the high word first |
| An `ERET` in a guarded level returns through the guarded bank and stays guarded | TR, in place of a D choice | A7 to A9 |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty at
its start, and it is empty after the last run. `just ci::apple-assets`
was not run before the work, which the checklist asks for: it ran after
the work, with the result in the card's report beside `just ci::check`.
After the last run the worktrees `b2723/src` and `b2723/scr` and their
builds are removed, and no `vmlab-hv` of the work folder runs. The four
files of the boot set (mode 0400, in a folder of mode 0700, copied on
helios from `b2721/set`), the seven runs, the tools and the scratch diff
stay under `/home/vmlab/src/stc/b2723`.

What left helios: vmlab-hv's own log lines of the SEP device with the
header fields of the one message, offsets against `__TEXT_EXEC` and the
kernel text exec base, the counts and sizes of loads and stores and
whether a loaded or stored word is zero, a place of a named region, a
number below 0x10000 or another word, the names of the registers of SPRR
and GXF with the order of their accesses and which access equals which,
the fields of a saved PSTATE (the level, the stack pointer selection, the
four mask bits), the class and status of an ESR, four FAR values below
0x4000, counts, kext names, kernel times, the property names and sizes of
`/arm-io/wdt`, whether seven clock properties are all zero, and the lines
of the kernel's log and panic texts quoted above with every address and
the path of Apple's build root left out. One slip: a tool printed the
first 17 events of run e2 with the written words of `SPRR_CONFIG_EL1` and
`GXF_CONFIG_EL1`, whose bit numbers MC6f already gives. No other value of
a register, of a property or of the guest's memory left helios, and no
string of an Apple file.

## Questions for the operator (MC6i)

- **Q14** is answered (O1) and built.
- **Q15** is answered: the stop was a fault of our model, and it is
  fixed.
- **Q16. The clock table of the tree.** The next stop of the real build
  is the watchdog's panic on a clock speed of 0, and `/arm-io`
  `clock-frequencies` (384 bytes) is all zero in the filled tree. A card
  would first trace which property the kext reads and which entries of
  the table the boot reads, and then look for a public text with the
  values (T2 and T4 give the rates of the M1's fixed clocks). A fill
  from a public text is a row of V3 and needs no decision. A fill that
  only a real machine's reading gives is the kind of V3p and is the
  operator's. Recommended: the card that measures.
- **Q17. The assertion of the memory cache controller.** Seen once, on a
  scratch run, 0.4 s before the watchdog's stop, with 8 more accesses
  with no device. It may show on the real build once Q16 is past, or
  before it by chance. Recommended: no card of its own until a real
  build stops there.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6i)

None new for the device: T1, T2 and T4 as MC6g lists them. For the
return while guarded: T1's page "SPRR and GXF" and T2's `src/gxf.c` and
`src/gxf_asm.S`, as `gxf.rs` lists them, which have no `ERET` in a
guarded level. No text outside the design's list was read. Nothing was
copied.

# MC6j: the watchdog's clock is `fixed-frequency` of the boot CPU, not the table of `/arm-io` (MC6i Q16), and the next stop is a register of the memory controller (Q17)

The report of card #2726. It traces what the watchdog's driver reads for
its clock speed, finds the value in the public texts, fills it in the
boot stage's tree, boots the real build past the watchdog's panic, and
traces the stop behind it. Every *measured* fact is from helios on
2026-12-18, as the account vmlab, by the checklist F5, in the work folder
`b2726`, with the boot set and the description of MC6 (copied on helios
from `b2723/set`). The base is `next` at `564f33ac9`, which has #2723.

By V6 and MD10 this section holds names, offsets, sizes, counts, reg
numbers, one clock number of the tree (the card asks for the entry by its
index), and lines of the kernel's own output with every address left out.
No Apple binary was disassembled or changed (MD2, MD3), and no word of
the guest's code was read. The tools cut the path of Apple's build root
out of every line they print, and print a loaded word only as zero, a
number below 0x10000, a place of a named region, or one of two numbers of
our own model (24,000,000, and the pair 125 and 3).

## The result in short

- **F1. The assumption of the card is wrong: the kext does not read
  `/arm-io` `clock-frequencies`.** `clock-ids` of `/arm-io/wdt` holds one
  number, 4. By T1 "Clocks" a number below 0x100 names a clock of the
  CPU's node, and only a number from 0x100 on is an entry of the table of
  `/arm-io`. The trace agrees: the driver asks for clock 4, a bound of 6
  is checked, and entry 4 of a table of six 8-byte entries is loaded. It
  reads 0.
- **F2. What it is compared with:** the kernel's timebase, the pair
  numer 125 and denom 3, which is 24 MHz, the rate of our model's counter.
  The kernel takes 24 MHz as its default where the CPU's node has no
  `timebase-frequency` (T3).
- **F3. Why the entry is 0:** the 13.5 kernel reads six frequencies from
  the node of the running CPU (T3), and the tree file of a restore image
  has none of the six on any CPU. iBoot adds them.
- **F4. The value and its source:** entry 4 is `fixed-frequency`, and its
  value is 24 MHz: the reference clock that T4's `t8103.dtsi` gives the
  watchdog, the UART and the I2C buses, the rate that T1 gives the
  watchdog's counter, and the rate of the model's own watchdog and
  counter. The value is E. That the number 4 is this property is TR.
- **F5. The fill:** class V3r, `fixed-frequency` of 8 bytes on the CPU
  that boots, and no other frequency. `/arm-io` `clock-frequencies` stays
  zeros. Four tests on made-up trees, and the seam test.
- **F6. The real build passes the watchdog's check.** With the fill,
  entry 4 reads 24,000,000 (run t3), `AppleARMWatchdogTimer` starts, and
  no run has the watchdog's panic.
- **F7. The next stop is the assertion of Q17,** in every run:
  `"Assert failed: pDSIDLimits_T8103[dsidGroup] != 0"`, line 4083 of the
  file of `AppleT8103MemCacheController`, caller `Kernel text exec base +
  0x170004c`, at 5.460 s, 6.000 s and 9.225 s of kernel time in three
  runs.
- **F8. Its zero is a register of ours, not a property:** the last new
  access before the panic is a read of the memory controller at
  `0x2_0000_a010`, offset 0xa010 of plane 0, which the model reads as 0
  because no property of `/chosen/lock-regs` and no public text names it.
  The method of this card does not fix it (Q18).
- **F9. A panic now restarts the machine.** With a working watchdog
  driver the kernel's panic path ends in the watchdog, and the machine
  resets and boots again. A run must be paused before that reset, or the
  panic text is gone.

## The trace of the watchdog's check

Run t1 is the base build with the block trigger of MC6b at the call of
the panic (`at=__TEXT_EXEC+0x9bfda4,span=0x80`). The last blocks before
the call, as offsets against `__TEXT_EXEC`, with what each loads:

| Block | Loads | What |
|---|---|---|
| `+0x9bb56c` | 3 | the driver's code. It calls the lookup |
| `+0x976e74` | 1 of 4 bytes: 1 | the number of clock numbers of the device |
| `+0x976e84` | 5, one of 4 bytes: **4** | the clock number, from an object of the heap: `clock-ids` of `/arm-io/wdt` as the registry holds it. A call through a table of `__DATA_CONST` follows |
| `+0x976398` | 1 of 4 bytes: 0 | |
| `+0x9763d0` | 1 of 4 bytes: **6** | the bound of the table |
| `+0x9763dc` | 2 of 8 bytes: an address of the heap, then **0** | the table's address and its entry 4, at offset 0x20 of six entries of 8 bytes |
| `+0x9bb5a4` | 0 | back in the driver |
| `+0x1921e4` | 1 of 8 bytes from `__DATA+0x10008`: **numer 125, denom 3** | a kernel function that copies the timebase to the caller. 1 store |
| `+0x9bb5b0` | 1 of 8 bytes: the same pair | the driver reads it |
| `+0x9bc370`, `+0x9bfd60` | 0 | to the call of the panic at `+0x9bfda4` |

So the clock speed is entry 4 of a table of six clocks, which holds 0,
and the absolute time is the timebase of 125 over 3 nanoseconds per
count: 24,000,000 counts per second. 0 is not 24,000,000, and the panic
text says so.

The tree of the same run (names, sizes, counts, and whether bytes are
zero):

- `/arm-io/wdt` `clock-ids`: 4 bytes, one number, 4.
- 29 nodes have `clock-ids`, with 30 different numbers. One number is
  below 0x100: the 4. Seven nodes name it: `wdt`, `uart0`, `uart2` and
  `i2c0` to `i2c3`. The largest number is entry 130 of the table of
  `/arm-io`.
- `/arm-io` has `clock-frequencies` of 384 bytes, all zero, and no
  `clock-frequencies-regs` and no `clock-frequencies-nclk`, which m1n1
  reads on a tree that iBoot filled (T2).
- `/cpus/cpu0` has 23 properties and none of `timebase-frequency`,
  `bus-frequency`, `memory-frequency`, `peripheral-frequency`,
  `fixed-frequency` and `clock-frequency`. No CPU has one.

Run t2 has the trigger at the lookup itself (`at=__TEXT_EXEC+0x9763dc`,
40 matches allowed). It matches twice, both with the number 4 against
the bound 6. No lookup of another number below 0x100 ran before the
stop.

## What the public texts say

| Text | What it says |
|---|---|
| T1 "Clocks" | `clock-ids` are clocks with a frequency. Numbers from 0x100 on are entries of `clock-frequencies` of `/arm-io`. Lower numbers, "probably only 6 or so", are clocks given in the `cpu0` node, such as `bus-frequency`, and "for now all seem to be set to 24 MHz". The clocks are set up by iBoot |
| T1 "Watchdog Timer (WDT)" | the watchdog's counter is a 32-bit timer at 24 MHz |
| T2 `proxyclient/m1n1/adt.py`, `hw/nco.py`, `tools/dump_pmgr.py` | `clock-frequencies` is a list of 32-bit numbers, entry `clock-ids` less 256. Beside it a filled tree has `clock-frequencies-regs`, whose top byte is a kind (one kind is a fixed rate, the others name a register), and `clock-frequencies-nclk` |
| T3 `pexpert/arm/pe_identify_machine.c` | the kernel reads `timebase-frequency`, `bus-frequency`, `memory-frequency`, `peripheral-frequency`, `fixed-frequency` and `clock-frequency` from the CPU node whose `state` is `running`, each in 4 or 8 bytes. The timebase is 24 MHz where the property is absent, and the others are 0 |
| T3 `pexpert/pexpert/pexpert.h` | the record of those rates has five 64-bit rates in the order bus, CPU, peripheral, memory, fixed: the fixed one is the fifth, number 4 from 0 |
| T3 `pexpert/arm/pe_serial.c` | the kernel's own UART driver takes its clock from the fixed frequency. In the tree the UARTs name clock 4 |
| T4 `t8103.dtsi` | one fixed reference clock of 24 MHz, `clkref`. It is the clock of `watchdog@23d2b0000`, of the I2C buses and of the UART |

The number 4 is `fixed-frequency` by three things that agree: the users
of clock 4 in the tree are the users of the 24 MHz reference in T4, the
kernel's UART driver takes the fixed frequency (T3), and the fixed rate
is the fifth of the record (T3). None of them is a statement of the
driver's table, so the mapping is marked TR, and run t3 holds it: with
the property, entry 4 reads 24,000,000.

What the texts name beyond this, and what stays unfilled:

- **The five other frequencies of the CPU's node.** T1 says they "seem"
  to be 24 MHz. No stop reads them, the kernel's default of the timebase
  is already the model's rate, and "seem" is no source for the bus, the
  memory, the peripheral and the CPU clock. Not filled.
- **The table of `/arm-io`.** T1 and T2 give its form and not its values.
  T2 reads the values from a tree that iBoot filled, and the kinds from
  `clock-frequencies-regs`, which the file of a restore image lacks. No
  guest was seen reading an entry. Not filled. A driver that reads an
  entry will stop on a 0, and the value will then be the kind of V3p
  unless T4 names the clock.

## The change

- `vmlab-hv-vmm/src/apple/macos_tree.rs`: the row V3r, `/cpus/*`
  `fixed-frequency`, with `Source::FixedFrequency`, which writes on the
  CPU that boots and on no other. `FIXED_FREQUENCY` is
  `wdt::FREQUENCY`, 24,000,000, with the sources and the marks in its
  comment: the value E, the mapping TR, the size D (8 bytes where the
  tree lacks the property, the tree's size where it has it in 4).
- `DESIGN.md` V3: the row V3r.
- Tests on made-up trees, `macos_tree/tests.rs`:
  `the_cpu_that_boots_gets_the_fixed_clock_of_24_mhz_and_no_other_frequency`
  (the value against the watchdog's and the counter's rate, the boot CPU
  only, none of the five other names, `/arm-io` `clock-frequencies` and
  the watchdog's `clock-ids` untouched, the tree written and read back),
  `the_fixed_clock_follows_the_cpu_that_boots_and_the_size_of_the_tree`,
  `the_table_has_one_row_of_a_clock_and_it_is_the_fixed_one`, and the
  class list of `every_row_of_the_table_is_a_class_of_v3`.
- The S1 seam, `s1_apple_macos.rs`: the test kernel prints
  `fixed-frequency` of `cpu0` as 8 bytes of 24,000,000, and `cpu1` has
  none.

It turns no check off (ST5): it says what the machine's reference clock
is, and the watchdog's driver then runs its check and passes it.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs, on the real
build of the named commit with no scratch change. This card has no
scratch build. "Paused at the trap" means that the tool pauses the
machine 0.25 s or 0.3 s of host time after vmlab-hv logs the panic's
undefined instruction (`STOPON` of `b2726/tools/boot.py`).

| Run | Build | Stop mode | Trace | Result |
|---|---|---|---|---|
| r1 | `564f33ac9` (next) | on | none | the watchdog's panic at 5.953 s, caller `+0x9bfda8`, 191 threads, 116 kexts |
| t1 | `564f33ac9` | on | `at=__TEXT_EXEC+0x9bfda4,span=0x80` | the path to the panic, above |
| t2 | `564f33ac9` | on | `at=__TEXT_EXEC+0x9763dc,count=40` | 2 lookups, both of clock 4 |
| r2 | `73207a251` (the fill) | on | none | no watchdog panic. Run for 80 s of host time: 6 boots, 5 resets by the watchdog, the panic text of the last boot is the assertion of F7 |
| r3 | `73207a251` | on | none, paused at the trap | the assertion at 9.225 s, 210 threads |
| t3 | `73207a251` | on | `at=__TEXT_EXEC+0x9bb5a4` | the lookup of clock 4 loads 24,000,000 |
| t4 | `73207a251` | on | `at=__TEXT_EXEC+0x1700048,span=0x80` | the block that the trigger names is the assertion's own cold path. Its loads are not in the rings |
| t6 | `73207a251` | on | `class=0` | the blocks before the assertion, below |
| r4 | `73207a251` | on | none, paused at the trap, the memory controller's log on | the assertion at 6.000 s, 194 threads. The accesses of F8 |
| r5 | `73207a251` | off | none, paused at the trap | the assertion at 5.460 s, 185 threads, the last started kext `com.apple.driver.AppleARMWatchdogTimer` |

A run t5 with a narrower span matched nothing and was stopped. The
commits after `73207a251` change tests and documents only.

The count of kexts in a panic text that was paused at the trap is not
given: the pause cuts the list.

## The next stop: a register of the memory controller

The panic of runs r3 to r5: `"Assert failed: pDSIDLimits_T8103[dsidGroup]
!= 0"`, line 4083 of the file of `AppleT8103MemCacheController`, cpu 0,
caller `Kernel text exec base + 0x170004c`, pid 0. It is the stop of
MC6i Q17, now on the real build and in every run. The kernel time
differs with the order in which the kernel's threads start the drivers:
5.460 s, 6.000 s, 9.225 s. The kernel log of run r3 has 438 lines from
the SIO HMAC lines on, against 207 in run r1.

**The trace (t6).** The trigger is the panic's own trap. The block at
`+0x1700014` makes three stores and calls the panic: it is the cold path
of the assertion and loads nothing. The blocks before it:

| Block | Loads | What |
|---|---|---|
| `+0x16f3f58` to `+0x16f4030` | 4, one of 4 bytes from `__DATA+0x1a51e0` | the kext's function. It takes a lock or a count of its data |
| `+0x16f07a4` | 2, one of 1 byte from `__DATA+0x14eb78` | a helper that reads one word |
| `+0x16f0828` | 3, the first **of 4 bytes: 0**, from an address in no region | the word |
| `+0x16f403c` | 0, 1 store to `__DATA+0x1a51e0` | the lock or count given back |
| `+0x16f4150` | 0 | to the cold path |

So the value that the assertion tests is a word of 4 bytes that a helper
loads from an address outside the kernel's image, and it is 0.

**The address (r4).** With the log of the memory controller's block on,
the last access that vmlab-hv logs for the first time before the panic's
trap is: the guest reads the lock block at offset **0xa010**, which no
property of `/chosen/lock-regs` names. It is `0x2_0000_a010`, in plane 0
of the planes (`reg` 1 of `/arm-io/mcc`, whose three entries are the
global block at `0x2_0010_0000`, the planes at `0x2_0000_0000` and the
DCS block at `0x2_0020_0000`, by T2's `src/mcc.c`). The model reads 0
there: it makes up no register that the reading of V3p does not name.
That this read is the helper's load is an inference from the order of
the two logs, not a match of addresses: the trace has the guest's
virtual address and the device's log the offset.

**Does the method of this card fix it? No.**

- It is a register of ours and no property of the tree. `/arm-io/mcc`
  has 8 properties, none with `dsid` in its name, and no property of the
  tree has. Nothing here is a missing fill of V3.
- No text of the design's list names the offset. T2's `src/mcc.c` has
  the planes, their stride, the cache enable and status registers and
  the TZ registers at 0x6a0 to 0x6a8, and no register at 0xa010. T1 has
  no page of the memory controller's cache. T3 does not have the kext.
- So the value is one that only the chip gives: the kind of ST1 and of
  V3p. It is Q18.

Run r3 has 20 more first accesses with no device than run r1 (29
against 9): 8 of `/arm-io/error-handler`, at +0xdc4 of 8 blocks 0x40000
apart from `0x2_0020_0000` on, in the DCS block of the memory
controller, 6 of `/arm-io/event-log-handler`, 4 of `/arm-io/pmp`, and
one each of `/arm-io/aop-spmi1` and `/arm-io/nub-spmi1`. Each reads 0
and the boot goes on. They come before the read of 0xa010 and none is
the assertion's word.

## The rows (HM4)

No new register and no new row of `M1_ROWS`.

| Part | Mark | What may show it wrong |
|---|---|---|
| `fixed-frequency` is 24 MHz | E | T4, T1 and the model's counter agree |
| Clock number 4 of the tree is `fixed-frequency` | TR | a driver of clock 4 that reads another rate. The watchdog reads 24,000,000 |
| 8 bytes where the tree lacks the property | D | a reader of the CPU node's property that takes 4 bytes only. The kernel takes both (T3) |
| The property on the CPU that boots only | E | T3: the kernel reads the running CPU's node |

## Risks

- **R1. A panic restarts the machine (F9).** vmlab-hv logs `the watchdog
  bit: the machine resets`, the kernel is loaded again, and the panic
  region is empty after it. The tools of `b2726` pause at the panic's
  trap. A later card must do the same, or read the panic text before the
  reset.
- **R2. The kernel's clock does not start at 0 after such a reset:** the
  kernel times of the sixth boot of run r2 start at 44 s. Times of this
  report are from first boots.
- **R3. The UART's divider.** The kernel's UART driver computes its
  divider from the fixed frequency (T3). It was computed from 0 before.
  The runs do not show an effect: the serial log of the description is
  empty (0 bytes) in the runs before the fill and after it.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty at
its start, and `just ci::apple-assets` passed there before the work
(exit 0). Both are checked again after the last run, with the result in
the card's report beside `just ci::check`. After the last run the
worktree `b2726/src` and its build are removed and no `vmlab-hv` of the
work folder runs. The four files of the boot set (mode 0400, in a folder
of mode 0700), the runs, and the tools stay under
`/home/vmlab/src/stc/b2726`.

What left helios: offsets against `__TEXT_EXEC`, `__DATA` and
`__DATA_CONST`, the counts and sizes of loads and stores, whether a
loaded word is zero, a number below 0x10000, 24,000,000 or the pair 125
and 3, the clock number 4 and the counts of the nodes that name clock
numbers with the names of the seven that name 4, the property names and
sizes of `/cpus/cpu0` and `/arm-io/mcc`, the `reg` numbers of
`/arm-io/mcc`, whether the clock properties are all zero, vmlab-hv's own
log lines (the first access of an offset or of a page with no device,
the node names of HM2, the SEP's one message), counts, kext names, kernel
times, and the lines of the kernel's log and panic texts quoted above
with every address and the path of Apple's build root left out. No other
value of a register, of a property or of the guest's memory left helios,
and no string of an Apple file. vmlab-hv's log line of the panic's trap
holds the word of the undefined instruction that the kernel traps with,
which MC6b's document already describes: it is the one word of guest
code that a tool of this card printed, and no tool decoded it.

## Questions for the operator (MC6j)

- **Q16** is answered: the watchdog's clock is `fixed-frequency` of the
  boot CPU, filled from public texts. The table of `/arm-io` is not
  read.
- **Q17** is answered as far as the trace goes: the assertion is the
  next stop of the real build, and its zero is the register of Q18.
- **Q18. The memory controller's register at offset 0xa010 of plane 0.**
  The 13.5 kernel's `AppleT8103MemCacheController` reads it and asserts
  that it is not 0. No public text of the design's list names it. The
  options:
  - **O1.** A card that traces what the kext does with the word and with
    the registers beside it (which offsets it reads, in which order,
    what it writes back), as MC6g did for the SEP, and then asks for a
    reading.
  - **O2.** A reading of a real M1: the value of the register, as V3p
    took the lock block's layout from one. The operator's, by ST1.
  - **O3.** A value of ours marked TR that is not 0. It is a guess of a
    limit that the kext then uses, and no trace says what a wrong limit
    does.
  Recommended: O1, then O2 with the offsets that O1 finds.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6j)

T1 at `91f1406`: "Clocks" and "Watchdog Timer (WDT)". T2, m1n1 v1.9.9:
`proxyclient/m1n1/adt.py`, `proxyclient/m1n1/hw/nco.py`,
`proxyclient/tools/dump_pmgr.py`, `src/mcc.c`. T3, `xnu-8796.141.3`:
`pexpert/arm/pe_identify_machine.c`, `pexpert/pexpert/pexpert.h`,
`pexpert/arm/pe_serial.c`. T4: `arch/arm64/boot/dts/apple/t8103.dtsi` of
Linux v6.12. No text outside the design's list was read. Nothing was
copied.

# MC6k: the zero of the DSID limits assertion is the register at +0xa010 of plane 0, matched by address (MC6j Q18)

The report of card #2728. It measures and fills nothing: no code of the
model changed, and the operator's answer to Q5 (the limit registers of the
lock block stay 0) stands. It matches the word that the assertion of MC6j
F7 tests to its source by address, records what the kext reads of the
memory controller before it, says how the group and the offset are
formed, and writes down what the public texts say. Every *measured* fact
is from helios on 2026-12-18, as the account vmlab, by the checklist F5,
in the work folder `b2728`, with the boot set and the description of MC6
(copied on helios from `b2726/set`) and the release build of `next` at
`971b3ce13`, which has #2726.

By V6 and MD10 this section holds names, offsets, sizes, counts, reg
numbers, whether a loaded word is zero, numbers below 0x10000 that a
register holds, and the kernel's own panic line with every address left
out. No Apple binary was disassembled or changed (MD2, MD3), and no word
of the guest's code was read.

## The result in short

- **F1. The asserted word is the register at offset 0xa010 of plane 0 of
  the memory controller, `0x2_0000_a010`, and the match is by address.**
  The helper's load of 4 bytes, three blocks before the assertion's cold
  path, is at a virtual address that the paused machine's own MMU places
  at `0x2_0000_a010`. The model answers 0 there. The inference of MC6j F8
  is now a measurement.
- **F2. It is `reg` 1 of `/arm-io/mcc`** (the planes, by T2), plane 0.
  The source is a register. No property of the tree is loaded between
  the entry of the asserting function and the load.
- **F3. `dsidGroup` is 4.** The asserting function is entered once in the
  boot, with 4 in its second argument register. The block before the call
  loads a 4 from a cell of the kernel collection's data
  (`__DATA+0x19a4e4`), and no code stores to that cell during the boot:
  the group is a constant of the image.
- **F4. The offset 0xa010 is computed by the kext's code,** in one block
  that loads no table. It fits a table of 32-bit words at +0xa000 of the
  plane with the group as its index (0xa000 + 4 × 4). That formula rests
  on one sample and is an inference.
- **F5. Of the planes the kext reads this one word and nothing else.**
  The kext's read helper runs 17 times in the whole boot: 16 reads of the
  DCS block and this one. The device's own log of the boot has no other
  offset of the planes besides the CTRR registers of MS1b.
- **F6. The 16 reads before it are the two registers that T2 names
  `DRAMCFG0` and `DRAMCFG1`,** at +0xdc4 and +0xdbc of 8 DCS blocks
  0x40000 apart. No device answers there: each reads 0, and the kext goes
  on.
- **F7. No text of the design's list names +0xa010 or gives a value for
  it.** T2 and T4 name another set of DSID registers of the same planes,
  at +0x14000, which the camera's firmware is told about. No text says
  what a DSID limit is.
- **F8. So Q18 is a value that only the chip gives** (ST1). The options
  are below, and the recommended one is a reading of the J293 Mac.

## The method: the physical place of a traced address

The guest trace of MC6b records virtual addresses, and the model's log
records offsets. MC6j could set the two side by side only by their order.
This card closes the gap with what vmlab-hv already has, and changes no
code:

1. The trace writes its rings at the block trigger.
2. The tool pauses the machine a moment after the line `end of the
   trace` (or after the panic's trap) while the kernel's page tables are
   as the traced code used them.
3. For each 16 KiB page that a load or a store of the rings names
   outside the kernel collection, and for each register of a trigger
   that holds a kernel address, the tool asks the debug protocol for one
   byte at that virtual address on the vCPU that trapped
   (`read_memory` with the space `virtual`). vmlab-hv translates with the
   vCPU's own MMU. RAM answers with a byte, which the tool drops. A page
   of a device answers with the error `<physical> is not guest RAM or
   firmware ROM`, and that error is the physical address.

The page map stays in the run (`pages.json`). The tools print a place of
the memory controller as plane and offset, global block or DCS block, by
the three `reg` entries of `/arm-io/mcc` (MC6j). `hv/docs/guest-trace.md`
has the method under "The physical place of an address".

## The trace

**Run m1: the load.** The trigger is the assertion's cold path
(`at=__TEXT_EXEC+0x1700014`), with rings of 30,000 blocks, 200,000 loads
and 40,000 stores. The page map has 244 pages: 235 of RAM and 9 of a
device, which are plane 0 and 8 pages of the DCS block. The rings hold 17
loads from a device page and no store to one:

| Blocks before the cold path | Block | Access | Place | Value |
|---|---|---|---|---|
| 11,645 to 11,579 | `+0x16f0828` | 16 loads of 4 bytes | DCS +0xdc4, then +0xdbc, of each of the 8 blocks at DCS +0, +0x40000, to +0x1c0000 | 0 |
| 3 | `+0x16f0828` | 1 load of 4 bytes | **plane 0 +0xa010** | **0** |

The last blocks, with what the page map adds to MC6j's table of run t6:

| Block | Loads | What |
|---|---|---|
| `+0x16f4764` | 2: 4 bytes from `__DATA+0x19a4e4`, **4**. 8 bytes from the heap | the caller. The 4 is the group |
| `+0x16f4794` | 1 of 8 bytes from `__DATA_CONST+0x4b1e30` | the call |
| `+0x16f3f58` | 0, 5 stores of 16 bytes | the asserting function's entry |
| `+0x16f3fec` | 1 of 4 bytes from the heap, not 0 and not below 0x10000 | a field of the kext's object |
| `+0x16f4000` | 1 of 8 bytes from the heap: a kernel address | a field of the kext's object |
| `+0x16f400c` | 1 of 4 bytes from `__DATA+0x1a51e0`: 0. 1 store | the lock or count. The offset is made here |
| `+0x16f4030` | 1 of 8 bytes from the heap: a kernel address | the base of the mapping |
| `+0x16f07a4` | 2: `__DATA_CONST+0x4b1510`, then 1 byte from `__DATA+0x14eb78` | the read helper |
| `+0x16f0828` | 3, the first of 4 bytes: **0, from plane 0 +0xa010** | the register |
| `+0x16f403c` | 0, 1 store of 0 to `__DATA+0x1a51e0` | the lock or count given back |
| `+0x16f4150` | 0 | to the cold path at `+0x1700014` |

**Run m2: every run of the read helper.** The trigger is the helper's
loading block (`at=__TEXT_EXEC+0x16f0828`, 400 matches allowed for each
vCPU). It matches 17 times, all on vCPU 0. At each match the register x1
holds the address to read, and the page map places it:

| Matches | Reached from | Place of the address in x1 |
|---|---|---|
| 8 | `+0x16effb8` | DCS +0xdc4 of block 0 to block 7 |
| 8 | `+0x16effcc` | DCS +0xdbc of the same block, right after |
| 1 | `+0x16f4030` | plane 0 +0xa010 |

So the caller hands the helper a whole address, and the helper reads 4
bytes. The 16 reads come from code at `+0x16eff98` to `+0x16f0000`, which
shares the helper. The model's log names those addresses with the tree's
node `/arm-io/error-handler` (HM2), and the last line of the kernel's log
in run t6 of MC6j is the start of `AppleT8101PlatformErrorHandler`.

**Run m3: the group and the offset.** The trigger covers the five blocks
of the asserting function before the helper
(`at=__TEXT_EXEC+0x16f4030,span=0xd8`), with a watch on five cells of the
data. Each block matches once: the function runs once before the stop.

| Before the block | Registers that hold a number below 0x10000 (of those that change) |
|---|---|
| `+0x16f3f58` (the entry) | x1 is **4** |
| `+0x16f3fec`, `+0x16f4000`, `+0x16f400c` | x1 is 4, x20 is 4. x22 is 0 |
| `+0x16f4030` | x20 is 4, x21 is 4, **x22 is 0xa010** |

The watch has one line: the store of 0 to `__DATA+0x1a51e0` at
`+0x16f403c`. The cells `__DATA+0x19a4e4`, `+0x19a4e8`, `+0x19a4ec` and
`+0x19a4f4`, which the caller's path loads, get no store in the boot.

**How the index is formed, in order:**

1. The group, 4, is a constant of the image's data
   (`__DATA+0x19a4e4`), loaded by the caller and passed as the second
   argument. That the argument is that load is an inference from the two
   being next to each other and equal.
2. The function keeps the group in x20 and x21 and makes the offset
   0xa010 in the block at `+0x16f400c`, whose only load is the lock or
   count. No table of the data and no property gives the offset.
3. The address is the base of a mapping that the kext's object holds,
   plus the offset. Its physical place is `reg` 1 of `/arm-io/mcc`,
   plane 0.
4. The word is tested against 0, and the name in the panic's text is
   `pDSIDLimits_T8103[dsidGroup]`.

**Every access of the memory controller in the boot** (run m4, no trace,
the model's own log, which names each offset of the lock block at its
first read and its first write, and each address with no device):

| Order | Place | Access | By | The model answers |
|---|---|---|---|---|
| 1 | planes 0 to 3, +0x680 and +0x684 (the CTRR limits) | 8 reads | the kernel (MS1b), not the helper | 0 (Q5) |
| 2 | planes 3 to 0, +0x688 and +0x68c (enable and lock) | 8 writes | the kernel (MS1b) | keeps them |
| 3 | DCS blocks 0 to 7, +0xdc4 and +0xdbc | 16 reads of 4 bytes | the helper | 0, no device |
| 4 | plane 0, +0xa010 | 1 read of 4 bytes | the helper, the kext | 0, no register |

No access of the global block, of the cache enable and status registers
(+0x1c00, +0x1c04) or of the TZ registers (+0x6a0 to +0x6a8) is in the
log. The rings of run m1 hold no store to a page of a device, and the
lock block's log has no write besides those of row 2.

## What the public texts say

| Text | What it says |
|---|---|
| T1, the whole documentation at `91f1406b` | no page of the memory controller, of its cache or of a DSID. One line of "AGX" says that a part of the GPU's initialisation data points at registers of the MCC |
| T2 `src/mcc.c` | the T8103: `reg` 0 is the global block, `reg` 1 the planes, `reg` 2 the DCS block. 4 planes 0x40000 apart. The DCS blocks are 0x40000 apart and their count is the property `dcs_num_channels`. In a plane: the cache enable at +0x1c00 and the cache status at +0x1c04, with a count of data ways in bits 14 to 10 and of tag ways in bits 9 to 5, 16 ways. Four TZ regions of three registers each from +0x6a0, 0x10 apart. In a DCS block: `DRAMCFG0` at +0xdc4 and `DRAMCFG1` at +0xdbc, each with a default value and a fast value that m1n1 can write. No register at +0xa010 and no DSID |
| T2 `proxyclient/m1n1/fw/isp/isp_cmd.py`, `isp_opcodes.py`, `isp_vid.py` | the camera's firmware takes a command that sets "DSID clear register" bases: four bases, at +0x14000 of each of the four planes, each with a range of 0x1000. It is sent when the camera starts |
| T4, the Asahi kernel's camera driver (`drivers/media/platform/apple/isp/isp-drv.c`, `isp-cmd.c`, `isp-drv.h`, branch `asahi`) | the same four bases and ranges for the T8103, with a DSID count of 4 for the T8103 and of 1 for the other chips |
| T4, the drivers | neither Linux v6.12 nor the branch `asahi` has a driver of the memory controller or of its cache under `drivers/soc/apple`, `drivers/memory`, `drivers/cache` or `drivers/edac`. `t8103.dtsi` of v6.12 has no node of it |
| T3 `pexpert/arm/pe_init.c`, `osfmk/arm/model_dep.c` | some targets have a memory cache, an L3. A panic calls the registered platform panic actions, one of which turns the memory cache off |
| T3 `osfmk/kern/ecc.h` | the record of an ECC event of the memory controller names an AMCC, a plane, a bank, a way and an index of the memory cache |
| T3, the whole tag | no DSID and no file of the kext |

So the texts agree with the trace on the layout (F2, F6) and are silent
on the word:

- **The planes have DSID registers.** T2 and T4 name one set, the clear
  registers at +0x14000 of each plane. The asserted word is at +0xa010.
  They are not the same register, and no text ties them.
- **No text says what a DSID is,** what a DSID limit counts, how many
  groups there are, or what iBoot writes. T4's DSID count of 4 for the
  T8103 and the group 4 of the trace are both the number 4, and nothing
  says that they are the same thing.
- **The two DCS registers do have public values.** T2 gives a default
  and a fast value for `DRAMCFG0` and `DRAMCFG1`. The kext reads them as
  0 here and goes on, so no stop needs them, and this card fills
  nothing.

## The options

Q5 was: the CTRR limits of the lock block read 0, and its answer O1 was
to keep 0 "until a trace shows a check that depends on them". The
asserted word is another register of the same block. The CTRR limits are
still read as 0 and still pass.

- **O1. A reading of the J293 Mac** (the operator's step, ST1): the words
  of the planes from +0xa000 to +0xa0fc, in all four planes, as iBoot
  leaves them, and with them the two DCS registers of F6 as a check of
  the method against T2's defaults. The range costs nothing more than
  the one word and covers the groups beside group 4. A card then adds
  the registers to the lock block's model as rows of a reading, as V3p
  did for the layout. *Q5:* this is the "ask again" of its answer, for a
  register that the answer did not name. It leaves the CTRR limits at 0.
- **O2. A value of ours from a text.** Not open: no text gives a value
  (F7). A number that is only not 0 would be made up, the kext uses the
  word as a limit, and no trace says what a wrong limit does. *Q5:* it
  is Q5's O2, which was not chosen, for another register.
- **O3. Stop here.** The real build stops at this assertion in every
  run. *Q5:* nothing changes.
- **O4. A scratch answer on helios, never committed,** as MC6g did for
  the SEP: a scratch build whose lock block answers a word that is not 0
  at plane 0 +0xa010, to trace what the kext does with it, which other
  groups it reads and where the next stop is. It gives the list of
  registers for one visit to the Mac. *Q5:* the model of the repo stays
  as it is. It needs the operator's word, because this card was told to
  fill nothing.

**Recommended: O1,** with the range. The trace has said what it can
without an answer, the texts are read, and the value is the chip's. O4
before O1 is worth its card only if a visit to the Mac is costly: the
range of O1 most likely covers what O4 would find in the planes.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on, on the release build of `971b3ce13` with no scratch change.

| Run | Trace | Pause | Result |
|---|---|---|---|
| m1 | `at=__TEXT_EXEC+0x1700014,blocks=30000,loads=200000,stores=40000` | 0.5 s after `end of the trace` | 244 pages mapped. The table of run m1 above. The panic's first line is the assertion |
| m2 | `at=__TEXT_EXEC+0x16f0828,count=400,blocks=12,loads=24,stores=4` | 0.3 s after the panic's trap | 17 matches on vCPU 0. The panic's first line is the assertion |
| m3 | `at=__TEXT_EXEC+0x16f4030,span=0xd8,count=40,blocks=12,loads=24,stores=4` and five `watch` | at the end of the run | 5 matches, 1 watch line |
| m4 | none | 0.3 s after the panic's trap | the assertion at 6.574 s, cpu 0, caller `Kernel text exec base + 0x170004c`, 186 threads |

Two earlier tries of m1 are not counted. Their rings were longer than
the 64 MiB of the log hold (MC6c). In the first the lines of the rings
were cut. In the second the cut log lacked the line that the tool waits
for, the pause came at the end of the run, and the page map of that late
state placed no page of a device. The rings of m1 are sized below the
limit for that reason. In run m3 the pause also came at the end of the
run and its page map was not used: its facts are registers and watch
lines.

## The rows (HM4)

No new register, no new row of `M1_ROWS`, no change of the model.

| Part | Mark | What may show it wrong |
|---|---|---|
| The asserted word is plane 0 +0xa010 | measured (T8) | nothing short of a fault of the model's MMU: the address is translated by the vCPU that made the load |
| The group is 4 and comes from `__DATA+0x19a4e4` | the 4 measured, the cell an inference | a trace of the argument's register between the load and the call |
| The offset is 0xa000 + 4 × group | an inference from one sample | a second group. The kext asks for one before the stop |
| The 16 reads are `DRAMCFG0` and `DRAMCFG1` | the offsets measured, the names T2's | T2 |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty at
its start, and `just ci::apple-assets` passed there before the work
(exit 0, 38 tests). Both are checked again after the last run, with the
result in the card's report beside `just ci::check`. After the last run
the build under `b2728/target` is removed and no `vmlab-hv` of the work
folder runs. The four files of the boot set (mode 0400, in a folder of
mode 0700), the runs with their page maps, and the tools stay under
`/home/vmlab/src/stc/b2728`.

The tools are those of `b2726` and three new ones: `mboot.py` (the boot
of `boot.py` with the page map), `mcc.py` and `mcc2.py` (the device
accesses of the rings and the registers of each match, as places). They
print a place, a size, a count, whether a value is 0, and a register's
number where it is below 0x10000.

What left helios: offsets against `__TEXT_EXEC`, `__DATA` and
`__DATA_CONST`, counts and sizes of loads and stores, whether a loaded
word is zero, numbers below 0x10000 of registers and loads (among them
the group 4 and the offset 0xa010), the places of the memory controller
above, counts of mapped pages, vmlab-hv's own log lines (the first
access of an offset of the lock block and of an address with no device,
the node names of HM2, the SEP's one message), kernel times, thread
counts, and the panic's first line with every address and the path of
Apple's build root left out. One listing of the model's log showed the
eight writes of the kernel to the enable and lock registers with their
value: it is the value 1 of the reading that `amcc::M1` holds in the
repo, and no other written value was printed. No other value of a
register, of a property or of the guest's memory left helios, and no
string of an Apple file. The page maps hold virtual addresses of the
guest and stay in the runs.

## Questions for the operator (MC6k)

- **Q18** is answered as far as a trace and the texts go: the word is
  the register at +0xa010 of plane 0, the group is 4, and no text gives
  its value.
- **Q19. The value of the DSID limits register.** O1 to O4 above.
  Recommended: O1, a reading of the planes from +0xa000 to +0xa0fc on
  the J293 Mac.
- **Q11** and **Q13** stay open as MC6f leaves them.

Other work seen and not done: the two DCS registers of F6 have public
values in T2 and read 0 in the model with no device behind them.

## Sources read (MC6k)

T1 at `91f1406b`: a search of the whole documentation for the memory
controller, its cache and DSID, and the line of "AGX". T2, m1n1 v1.9.9:
`src/mcc.c`, `proxyclient/m1n1/fw/isp/isp_cmd.py`, `isp_opcodes.py` and
`isp_vid.py`, and a search of the whole tree. T3, `xnu-8796.141.3`: a
search of the whole tag, `pexpert/arm/pe_init.c`,
`osfmk/arm/model_dep.c`, `osfmk/kern/ecc.h`. T4: the directory listings
named above of Linux v6.12 and of the branch `asahi` of the Asahi
kernel as it was on 2026-12-18, `arch/arm64/boot/dts/apple/t8103.dtsi`
of v6.12, and `drivers/media/platform/apple/isp/isp-drv.c`, `isp-cmd.c`
and `isp-drv.h` of the branch `asahi`. No text outside the design's list
was read. Nothing was copied.

# MC6l: macOS on the J293 Mac publishes no word of the planes from +0xa000 to +0xa0fc, nothing is filled (Q19 = O1, step 3)

The report of card #2730. The operator's answer to Q19 is O1: read the
planes of the memory controller from +0xa000 to +0xa0fc on the real M1
and fill them. The card allows a reading only by a way that changes no
boot or security setting of the Mac and needs no step at the Mac, and
says to stop and change no code if there is none. There is none. No code
of the model changed, no value was filled, the real build was not booted
again, and the stop of MC6k stands: the assertion on
`pDSIDLimits_T8103[dsidGroup]`, on the zero at plane 0 +0xa010.

The Mac is the connection `m1`: MacBookPro17,1, board J293, macOS 26.6
(25G72), the account `vmlab`, read over ssh on 2026-12-18. Nothing was
changed on it and nothing was installed.

## The result in short

- **F1. No property of the registry holds the words.** `/arm-io/mcc` has
  9 properties (`device_type`, `compatible`, `IODeviceMemory`,
  `dcs_num_channels`, `dramcfg-data`, `config-data`, `reg`,
  `AAPL,phandle`, `name`). `config-data` is 200 bytes: 5 records of 10
  words of 4 bytes, and no word of it is an offset of the range.
  `dramcfg-data` is 8 bytes. The driver's entry
  (`AppleT8103MemCacheController`) has 19 properties: matching keys, the
  platform action flags and a report legend, no register.
- **F2. No property anywhere names a DSID limit.** A search of the
  property names of the planes `IOService`, `IODeviceTree` and `IOPower`
  for `dsid`, `amcc`, `limit`, `memcache`, `mcc`, `dcs`, `plane`,
  `aperture`, `tz` and `ctrr` finds the lock block's properties of V3p,
  `MemCacheState`, `enablePowerGateDCS`, `dcs-tvm`, `mcc-power-gating`,
  `mcc-configs`, `function-mcc_ctrl` and `function-mcc_dataset`. None
  holds a word of a plane. A search of every property's data for the
  offsets 0xa000 and 0xa010 as 4-byte words finds only three properties
  of other devices, by chance. `/chosen/lock-regs` has the five nodes of
  V3p and no new one.
- **F3. `sysctl` has two names of the controller,** `debug.mcc_debug`
  and `debug.mcc_clampwaycount`. Neither is a register of the range.
- **F4. The kernel's log of the boot has no value.** The log names, for
  each of the four planes, three mappings of
  `AppleT8101PlatformErrorHandler`: `cntrl`, `debug` and `dsid`. Their
  addresses are printed as `<private>`. One line of the same kext says
  that a DSID group 65535 is not valid. No line prints a limit.
- **F5. No other way is open to the account.** macOS has no device for
  physical memory. System Integrity Protection is on. `sudo` asks for a
  password, and root would not help: a read of a register needs code in
  the kernel or below it. The driver has a user client
  (`AppleMCCUserClient`). It was not tried: no text of the design's list
  describes its calls, and finding them would need the disassembly of an
  Apple binary (MD2).
- **F6. So the question of the card's step 2, whether the published
  values are iBoot's, does not arise:** macOS publishes none.
- **F7. One new fact for the layout, from the log (F4): each plane has a
  mapping that the kext calls `dsid`.** It agrees with MC6k F1 and F4
  and gives no offset and no size.

## What a reading needs

Each way below needs a decision of the operator and a step at the Mac.

- **O1. m1n1 on the Mac (T2).** m1n1 is installed as the custom boot
  object of a boot volume. That needs the volume's security policy set
  to permissive and the command `kmutil configure-boot`, both from the
  recovery system started by holding the power button (a step at the
  Mac, with the owner's password). m1n1 then runs right after iBoot, and
  its proxy over a USB cable to a second machine reads any register.
  This reads the words as iBoot leaves them, before any kext runs. It
  can also read the two DCS registers of MC6k F6 as a check against
  T2's defaults. The macOS volume of the Mac keeps its own policy if
  m1n1 gets a volume of its own, which is what the Asahi installer
  (T1) makes.
- **O2. Code in the running kernel** (a kernel extension of ours that
  maps the planes). It needs reduced security and the approval of the
  extension in the recovery system, so the same kind of step at the Mac,
  and it changes the policy of the macOS volume itself. It reads the
  words after the kext has run, which may not be iBoot's state.
- **O3. A scratch answer on helios, never committed** (O4 of MC6k): a
  scratch build that answers a word that is not 0 at plane 0 +0xa010, to
  find which other groups the kext reads and where the next stop is. It
  needs no Mac and gives no value for the repo.
- **O4. Stop here** until a Mac can be visited.

**Recommended: O1,** on a volume of its own, with one visit. O3 before
it is worth a card if the visit is costly, because it gives the full
list of registers to read in that one visit.

## The handling of what was read

The reading used `ioreg`, `sysctl`, `sw_vers`, `csrutil status`, `id`,
`nvram boot-args` (empty) and `log show` on the Mac. What came into the
session: property names, the lengths of property values, the values of
the 9 properties of `/arm-io/mcc` (register tuning words, no identity
value), the short values of the `mcc` and `dcs` properties named in F2,
the two `sysctl` values, and lines of the boot's log. The log search was
written too wide (it matched `DSID` and `MCC` in any message) and
returned lines of other subsystems beside the kext's, about 60 lines of
which were shown. None was copied into the repo, and this report takes
from them only the four facts of F4. No serial number, ECID, MAC address
or UUID of the machine was read on purpose or is in this report. No file
was copied from the Mac.

On helios: `git status --porcelain` of the card's checkout was empty and
`just ci::apple-assets` passed before the work (exit 0, 38 tests). No
work folder `b2730` was made, no build of the card ran besides the
checks, and no VM was started.

## The rows (HM4)

No new register, no new row of `M1_ROWS`, no change of the model or of
DESIGN.md. The CTRR limits stay 0 (Q5).

## Questions for the operator (MC6l)

- **Q20. How to read the DSID limits, now that macOS does not publish
  them.** O1 to O4 above. Recommended: O1, m1n1 on a volume of its own
  on the J293 Mac, with a reading of the planes from +0xa000 to +0xa0fc
  of all four planes and of the two DCS registers.
- **Q19** stays answered O1 and not yet carried out.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6l)

No text was read for this card besides the report's own earlier
sections. What O1 says of m1n1's installation is from T1 and T2 as read
for earlier cards, and was not read again or tried.

# MC6m: m1n1 for the J293 Mac and its proxy host are prepared up to the operator's steps (Q20 = O1)

The report of card #2732. It changes no code and reads no register. The
operator's answer to Q20 is O1: m1n1 on a boot volume of its own on the
Mac, with a permissive policy for that volume only, as a proxy over the
USB-C cable to zeus, so that the reading of Q19 = O1 (the planes from
+0xa000 to +0xa0fc) runs from zeus. The method, the state of both
machines, the operator's steps and the undo are in `M1N1-SETUP.md`, and
its codes (`MP`, `MZ`, `MA`, `MC`, `S`, `MR`, `D`) are used here. Every fact
is *measured* on 2026-12-18 over the connections `m1` and `zeus`.

## The result in short

- **F1. Both sides are prepared without root, and nothing of the Mac's
  disk is changed.** On m1 the folder `~/m1n1-stub` holds the Asahi
  installer v0.9.2 with m1n1 v1.9.9 as its boot object and a script that
  starts it. On zeus the folder `~/m1n1-2732` holds m1n1 v1.9.9 built
  from the tag (the build names itself `v1.9.9`, the same SHA-256 on both
  machines), its proxy client, and the read script `mccplanes.py`.
- **F2. The first step that changes the Mac is S1, the installer's
  first step, and the operator runs it** (D2, mail 1840). It needs root
  and comes before the Recovery step (S4). Root on m1 was allowed to the
  factory, and the first pass of this card wrote that a password blocked
  S1: that was wrong. The note that asked the factory to run S1 was
  withdrawn before it was done.
- **F3. The Mac has no free space outside the macOS container, and the
  volume `Ventura` cannot be the stub** (MA1, MA2). The stub needs a
  container of its own, and that needs a shrink of the macOS container by
  3.4 GB of its 448.7 GB of free space. The overseer allowed the shrink
  (D1, mail 1834): verify the container first, record the map before and
  after, and stop on a failure with no forced retry. S1 carries these
  conditions, and the map before is in the worklog of the card.
- **F4. The read script is tested as far as it goes without the Mac:**
  it refuses a missing device and a device that it may not open, and
  m1n1's client starts and times out on a port that nobody answers. A
  read through a running m1n1 is not tested.
- **F5. On zeus the proxy's serial ports need one command as root** (S6):
  the account is not in the group that owns serial ports.
- **F6. The reading needs no visit, and the way back to macOS 26.6 does**
  (MA4): the power button, once, after the reading (S8).

- **F7. The cable stays on port 1 of the Mac, and no port change is
  needed** (MC1 to MC4). m1n1 v1.9.9 offers its proxy on every USB-C port
  of the Mac, as a USB 2.0 device. The attached cable's CC wires work,
  and its data wires show only when m1n1 runs. If zeus then sees no
  device, the sure cable is USB-C to USB-A with data wires, into a USB-A
  port of zeus.

## The operator's steps

S1 to S8 of `M1N1-SETUP.md`, in short: S1, as root in macOS 26.6, `sudo
diskutil verifyVolume disk3` and then `sudo
~/m1n1-stub/stub-install.sh` with the answers listed there (expert mode,
resize `disk0s2` to `491GB`, install `Tethered boot (m1n1, for
development)` as `m1n1 proxy` with the boot firmware 13.5). S2 to S5, at
the Mac: one long press of the power button, `m1n1 proxy`, and the
installer's second step, which runs `bputil -nc` for the stub's volume
group and `kmutil configure-boot` for `/Volumes/m1n1 proxy`. S6: the
cable stays on port 1, and `sudo setfacl -m u:wil:rw /dev/ttyACM0 /dev/ttyACM1` on zeus.
S7: the reading from zeus. S8: back to macOS 26.6 by the startup options.

## Risks

MR1 to MR5 of `M1N1-SETUP.md`. The one that bears on the reading is MR2:
m1n1 reads the state that iBoot leaves for a boot object that is not a
kernel, under a permissive policy with the kernel's CTRR off, with the
boot firmware of macOS 13.5. Zeros in the range would not say that a
booted macOS has zeros there.

## The rows (HM4)

No new register, no new row of `M1_ROWS`, no change of the model.

## The handling of the files

No Apple file was downloaded, opened or handled. The installer of S1
downloads parts of the macOS 13.5 restore image from Apple to the Mac's
own disk, and none of it leaves the Mac. What left m1 and zeus: names
and sizes of partitions and volumes, versions, the hash of our own m1n1
build, and the output of our own script's refusals. MR4 names the one
listing that showed identifiers in the worker's session.

## Questions for the operator (MC6m)

- Nothing of this card is open: the shrink is allowed (D1), and the
  operator runs S1 (D2).
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6m)

T2, m1n1 v1.9.9, and the Asahi installer at `0259acb983e7` (MIT, not in
the design's list): the files that `M1N1-SETUP.md` names. Nothing was
copied but the two command lines of S4.

# MC6n: the DCS registers `DRAMCFG0` and `DRAMCFG1` answer m1n1's default values, and the boot stops where it did (MC6k F6)

The report of card #2736. It models the two registers of MC6k F6 and
nothing else of the memory controller. The register of the DSID limits
(Q19) is not touched: its value waits for the reading of the J293 Mac
(card #2730). Every *measured* fact is from helios on 2026-12-18, as the
account vmlab, by the checklist F5, in the work folder `b2736`, with the
boot set and the description of MC6 (copied on helios from `b2728/set`)
and the release build of the card's commit `206e44491`.

By V6 and MD10 this section holds names, offsets, sizes, counts, whether
a loaded word is zero, and the kernel's own panic line with every address
left out. The two values that it names are m1n1's own constants (T2,
MIT), and no value of the guest. No Apple binary was disassembled or
changed (MD2, MD3), and no word of the guest's code was read.

## The result in short

- **F1. The model answers the 16 reads.** `DRAMCFG0` at +0xdc4 and
  `DRAMCFG1` at +0xdbc of each of the 8 DCS blocks read the default
  values of m1n1 v1.9.9, marked TR
  (`vmlab_hv_devices::apple::amcc::M1_DCS`, row H9 of `DESIGN.md`).
- **F2. The kext reads them as before.** In every run: `DRAMCFG0`, then
  `DRAMCFG1`, of block 0 to block 7, 16 reads of 4 bytes on vCPU 0, from
  the same two callers as in MC6k, each now not 0. It writes neither
  register.
- **F3. Nothing else changes before the assertion, and the boot stops at
  it.** The read helper still runs 17 times, the 17th read is plane 0
  +0xa010, it is 0, and the panic is the DSID limits assertion of MC6j
  F7 in all five runs. No new offset of the memory controller is
  accessed.
- **F4. T2 does not say that the registers are read-only, and no code of
  the tag uses them.** MC6k wrote "a default value and a fast value that
  m1n1 can write". The tag v1.9.9 only defines the four values: no
  function of it reads or writes either register. So that a real M1
  holds the default values after iBoot is an inference from the name
  "default", and the mark is TR.

## What the texts say of the DCS blocks of the T8103

| Fact | Value | Source |
|---|---|---|
| The base | `reg` 2 of `/arm-io/mcc`. T2 reads it from the tree and gives no number. `0x2_0020_0000` is the place of the traced reads | T2 `src/mcc.c` (`mcc_init_t8103`), MC6j and MC6k (the trace) |
| The stride | 0x40000 | T2 `src/mcc.c` (`T8103_DCS_STRIDE`) |
| The count | the tree's property `dcs_num_channels`. T2 gives no number for the T8103. 8 is the count of blocks that the kext reads | T2 `src/mcc.c`, MC6k (the trace) |
| `DRAMCFG0` | +0xdc4, default `0x0813057f`, fast `0x133` | T2 `src/mcc.c` (`T8103_DCC_DRAMCFG0` and its two values) |
| `DRAMCFG1` | +0xdbc, default `0x01800180`, fast `0x55555340` | T2 `src/mcc.c` (`T8103_DCC_DRAMCFG1` and its two values) |
| Read-only or not | not said. The fast values suggest that the registers can be written. No code of the tag writes or reads them | T2, a search of the whole tag |
| The same pair in each block | not said | |

T2's `src/startup.c` uses `dcs_num_channels` for another chip (the T8012),
as a count of memory channels. T1 at `91f1406b` has no page of the memory
controller (MC6k). T3 has no file of the kext (MC6k). No other text was
needed, and none outside the design's list was read.

## The change

- **The registers.** `amcc::M1_DCS` is the layout: the base, 8 blocks,
  the stride, and the two registers with T2's default values.
  `amcc::DramCfg` is one register: it reads its value, drops a write as
  the address did with no device, and logs its first read and its first
  write. It has no state, so nothing is snapshotted or reset.
- **Only the two words of each block are decoded.** The machine places
  16 devices of 4 bytes (`apple.rs`). Every other address of the DCS
  blocks stays with no device: it reads 0, drops a write, and the machine
  logs it with the tree's node (HM2). The 16 are placed after the devices
  that a guest uses often, because the bus searches in the order of
  placement.
- **The rows.** H9 of `DESIGN.md`, and the module text of `amcc.rs`, name
  the source and the mark.
- **Tests** (`amcc/tests.rs`): each block's two registers at their
  addresses on a made-up layout. A write is dropped, and an access past
  the word reads 0 there. The 16 reads of `M1_DCS` give T2's values at
  the 16 addresses of the trace, before and after a write.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on, on the release build of `206e44491`, paused after the panic's
trap (MC6j F8).

| Run | Trace | Result |
|---|---|---|
| n1 | none | the assertion at 4.837 s, cpu 0, caller `Kernel text exec base + 0x170004c`, 85 threads. 16 first reads of the DCS registers, in the order `DRAMCFG0`, `DRAMCFG1` of block 0 to 7. No write. 9 first accesses with no device, none in the memory controller's ranges |
| n2 | `at=__TEXT_EXEC+0x16f0828,count=400,blocks=12,loads=24,stores=4` | 17 matches, all on vCPU 0: 8 from `+0x16effb8` with DCS +0xdc4 of block 0 to 7, 8 from `+0x16effcc` with DCS +0xdbc, 1 from `+0x16f4030` with plane 0 +0xa010. The loads of the DCS registers that the rings hold (14 of the 16) are not 0. The panic's first line is the assertion |
| n3 | `at=__TEXT_EXEC+0x1700014,blocks=30000,loads=200000,stores=40000` | 261 pages mapped, 9 of a device. 17 loads from a device page and no store to one: the 16 DCS loads at `+0x16f0828`, not 0, from 18,639 to 18,573 blocks before the cold path, and plane 0 +0xa010, 0, 3 blocks before it |
| n4 | as n3 | 188 pages mapped, 9 of a device. The same 17 loads, the DCS loads from 11,828 to 11,762 blocks before the cold path. The panic's first line is the assertion |
| n5 | none | the assertion at 7.886 s, 205 threads. The same 16 first reads, no write. 20 first accesses with no device, none in the memory controller's ranges |

What the runs say against MC6k:

- **The reads.** The same 16 addresses, the same order, the same two
  callers, the same helper, vCPU 0. The only difference is the value.
- **Between the reads and the assertion.** The 16 loads span 66 blocks in
  n3 and in n4, as in run m1 of MC6k (11,645 to 11,579): the code that
  reads them takes the same path with the values as with 0. The distance
  from the last DCS load to the cold path differs between n3 and n4 on
  the same build (18,573 and 11,762, against 11,579 in m1), so it varies
  from run to run and says nothing of the values. No store to a device
  page is in the rings, the helper runs 17 times and not more, and the
  device's log has no first access of the memory controller that MC6k
  did not have.
- **The stop.** The assertion of MC6j F7, in every run, on cpu 0, from
  the same caller. The kernel time (4.837 s and 7.886 s) and the count of
  threads vary with the order in which the kernel's threads start the
  drivers, as MC6j saw (5.460 s to 9.225 s).
- **The first accesses with no device.** Run m4 of MC6k had 27, 8 of them
  the pages of the DCS blocks. Those 8 are gone, as they have a device
  now. n5 has 20 and n1 has 9, with the earlier stop.

## The rows (HM4)

No new row of `M1_ROWS`. One device part:

| Part | Mark | What may show it wrong |
|---|---|---|
| `DRAMCFG0` and `DRAMCFG1` read T2's default values in each of the 8 blocks | TR: the offsets and the count measured, the names and the values T2's, that a real M1 holds them an inference | the reading of the J293 Mac with `mccplanes.py --dcs` (`M1N1-SETUP.md`), which reads these 16 words |
| A write of them is dropped | TR: no trace has a write | a trace with a write. The device logs the first one |

## Risks

- **R1. The values may not be what iBoot leaves.** If the real words
  differ, a later check of the kext or of the error handler could take
  another path than on a Mac. No such check is seen up to the assertion.
  The reading at the visit to the Mac settles it.
- **R2. The reading under m1n1 has the limit of MR2** (`M1N1-SETUP.md`):
  it is the state for a boot object that is not a kernel.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty at
its start, and `just ci::apple-assets` passed there before the work
(exit 0, 38 tests, at `e76bb60d1`). Both are checked again after the last
commit, with the result in the card's report beside `just ci::check`.
After the last run the build under `b2736/target` is removed and no
`vmlab-hv` of the work folder runs. The four files of the boot set (mode
0400, in a folder of mode 0700), the runs with their page maps, and the
tools stay under `/home/vmlab/src/stc/b2736`.

The tools are those of `b2728` and one new one: `dcs.py` (of the model's
log: the lines of the DCS registers by name and block, and the count of
first accesses with no device by range). They print a place, a size, a
count, and whether a value is 0.

What left helios: offsets against `__TEXT_EXEC`, counts and sizes of
loads, whether a loaded word is zero, numbers below 0x10000 of registers
at the helper's matches, the places of the memory controller above,
counts of mapped pages, vmlab-hv's own log lines (the first read of each
DCS register, the first access of plane 0 +0xa010, the SEP's one
message), kernel times, thread counts, the name of the last started
kext, and the panic's first line with every address and the path of
Apple's build root left out. No value of a register, of a property or of
the guest's memory left helios, and no string of an Apple file. The page
maps hold virtual addresses of the guest and stay in the runs.

## Questions for the operator (MC6n)

- Nothing new. **Q19** stays as MC6k and MC6m leave it: the reading of
  the J293 Mac, which with `--dcs` also checks the two values of this
  card.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6n)

T2, m1n1 v1.9.9: `src/mcc.c`, the lines of `src/startup.c` that use
`dcs_num_channels`, and a search of the whole tag for the two register
names and for the DCS fields. `MC6-REPORT.md` (MC6j, MC6k, MC6m) and
`M1N1-SETUP.md` of this repo. No text outside the design's list was read.
Nothing was copied but the six numbers of the table above.

# MC6o: m1n1's proxy USB does not show on the J293 Mac, the texts do not name the cause, and the reading goes over the Mac's screen

The report of card #2737. It changes no code of vmlab and reads no
register of the Mac: the Mac is in m1n1 with no ssh, and the worker had
no lease of zeus. The facts of the Mac's screen and of zeus are the
operator's (mail 1846). The method, the sources and the operator's steps
are in `M1N1-SETUP.md`, section "The USB fault, and the reading on the
screen", and its codes (`U`, `K`, `P`, `V`, `MR`) are used here.

## The result in short

- **F1. The cause is not named by any text, and no newer m1n1 is a
  fix** (U3 to U8). m1n1 v1.9.9 sets up both ports, asks the port
  controller only for its power state 0 and never for a data role, and
  its screen line `USBn: initialized` shows that the USB controller of
  the SoC runs. From the tag to the main branch (121 commits, v2.0.0 and
  v2.0.1) nothing of that path changes. No m1n1 issue and no Asahi page
  names a USB fault with the system firmware of 26.x, and the tag's own
  firmware table has 26.6. The card's two leads (a known fault with the
  newer system firmware, a fixed release) are not in the texts.
- **F2. What is left is on the Mac between the USB controller and the
  connector:** the port controller's power state, what it sees on the
  cable, its USB 2.0 switch, and the PHY (K1 to K5). Only a reading on
  the Mac decides, and the texts cannot.
- **F3. The fallback is one page on the Mac's screen, and it also reads
  the cause** (P1 to P3). A patch of ours to m1n1 v1.9.9,
  `hv/scripts/m1n1-screen/vmlab-screen-page.patch`, build option
  `VMLAB_SCREEN=1`: the state of both port controllers before and after
  `usb_init()`, three registers of each USB controller and PHY, the 256
  words +0xa000 to +0xa0fc of the four planes and the 16 DCS words, each
  under the exception guard, 42 lines of at most 91 columns, no write,
  no identity value. m1n1 then runs its proxy as before.
- **F4. It is built on helios and proven in the model, not built on
  zeus and not run on a Mac** (P4, P5). `m1n1.bin`, 3,866,624 bytes,
  SHA-256 `3598a840`, in `/home/vmlab/src/stc/b2737`. In the Apple M1
  machine of vmlab-hv the page prints its 42 lines, the port
  controllers go from the power state 3 to 0, the planes read 0 and the
  DCS words read the values of row H9. The commands for zeus are in P5,
  and are not needed (Q21 = O1).
- **F5. The operator's steps are V1 to V9:** one start of macOS 26.6 by
  the startup options without `Always Use`, the factory copies the boot
  object, one visit to the stub's Recovery with one `kmutil
  configure-boot` command, a reboot, and one photo of the screen, which
  may be sent as an image because the page holds offsets and register
  values only. A second photo with the cable in the other port helps
  the cause.
- **F6. V1 and V2 are done, by the overseer and not by this card**
  (mail 1855). The Mac is in macOS 26.6 again. The build of F4, SHA-256
  `3598a840e4a50cfa10329ac2c4d46fa7388454fa8ba309e73b7dda8e61ce20f4`,
  is on the Mac at `/Users/Shared/m1n1-screen.bin` and at the root of
  the volume `m1n1 proxy - Data`, both hashes checked. The stub's
  System volume is read-only from macOS, so V5 names the copy on the
  stub's Data volume. FileVault is off. The overseer gives the operator
  V3 to V9, and the photo goes into card #2730.

## The rows (HM4)

No new register, no new row of `M1_ROWS`, no change of the model. The
page is the check of row H9's two DCS values and gives the word of Q19
(plane 0 +0xa010) with the 255 words around it.

## Risks

MR6 to MR9 of `M1N1-SETUP.md`. The page build has not run on a Mac
(MR6), and the reading keeps the limit of MR2: it is the state for a
boot object that is not a kernel.

## The handling of the files

No Apple file was downloaded, opened or handled, and no Apple binary
was disassembled. The folder `/home/vmlab/src/stc/b2737` on helios holds
the source archive of m1n1 v1.9.9, its patched tree and build, a cargo
target folder of the model run, and the logs. No `vmlab-hv` of the card
runs. Nothing of the Mac was read by this card, so no value of it is in
the repo, the card or the session.

## Questions for the operator (MC6o)

- **Q21. Who builds and copies the boot object. Decided: O1** (the
  overseer, mail 1855, see F6). O1: the factory
  copies the helios build of F4 to the Mac in V2 (helios and m1 are
  both connections of the factory). O2: a worker with a lease of zeus
  builds it there first with the commands of P5, as the card asked.
  Recommended: O1. The two builds come from the same source and patch,
  and the build of helios is the one that ran in the model.
- **Q19** stays as MC6k and MC6m leave it: the photo of V7 answers it.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6o)

The list of `M1N1-SETUP.md`, "Sources", for card #2737: m1n1 v1.9.9 to
`1c6e5d89`, three m1n1 issues, the Asahi documentation at `91f1406`,
two files of the Asahi installer, and the register numbers and bit
positions of the Linux driver of the port controller. The card allowed
these beside the design's list. Nothing was copied but one command
line, and the patch holds the context lines of m1n1 that its hunks
need.

# MC6l, second part: the planes from +0xa000 to +0xa0fc hold the J293 reading, the DSID limits assertion passes, and the boot ends 60 s after the kernel starts the watchdog

The second report of card #2730. The first part (above, before MC6m)
found no way to read the words under macOS. The reading then came by the
way of MC6o: m1n1 v1.9.9 with the screen page of card #2737
(`VMLAB_SCREEN=1`) on the J293 Mac, a photo of the page by the operator
on 2026-12-18, transcribed by the overseer and handed to this card by
the leader. This part fills the words, and boots the 13.5 image on the
real build. Every *measured* fact is from helios on 2026-12-18, as the
account vmlab, by the checklist F5, in the work folder `b2730`, with the
boot set and the description of MC6 (copied on helios from `b2736/set`).

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
bit numbers, and lines that the kernel printed with every address masked.
The 34 values that it names are the reading of the Mac's registers, which
the card says to fill: no identity value and no calibration value. No
value that the guest writes is named. No Apple binary was disassembled or
changed (MD2, MD3).

## The result in short

- **F1. The words.** All four planes read the same 64 words from +0xa000
  to +0xa0fc. The first 32 are not 0 (the table below), the last 32
  (+0xa080 to +0xa0fc) are 0. The word of the assertion, +0xa010, is
  `0x00020040`.
- **F2. The two DCS registers of the same page agree with MC6n.** All 8
  blocks read `0x0813057f` at +0xdc4 and `0x01800180` at +0xdbc: m1n1's
  default values, which card #2736 filled. Nothing changes there. R1 of
  MC6n is settled for this Mac.
- **F3. The model answers the words, and the DSID limits assertion
  passes.** No run has a panic. The kext reads plane 0 +0xa010 first at
  5.2 s to 7.0 s of host time and goes on.
- **F4. The kext writes the words.** Past the assertion it reads 14 of
  the words of plane 0 (+0xa004 to +0xa014, +0xa01c, +0xa020, +0xa028 to
  +0xa040) and writes the same 14: 10 with the value read, 4 with
  another value (+0xa030 differs in bit 5, +0xa038 in bits 5 and 6,
  +0xa03c and +0xa040 in bit 6). It touches no word of planes 1 to 3 and
  none from +0xa044 on. So the first version of the change, which
  dropped a write, was replaced: a word keeps what is written (TR).
  The runs l1 to l8 are of the first version and m1 to m6 of the second,
  and they do not differ in what the kernel does.
- **F5. The kext then accesses 221 words of the lock block that no
  register answers,** and 3 addresses of the memory controller with no
  device (the table below). They read 0 and drop a write, and the boot
  goes on.
- **F6. The next stop is a reset of the machine by the watchdog, with no
  panic.** The kernel writes the system watchdog (set 1: +0x10, +0x14,
  +0x1c, +0x10) once, at 5.40 s of host time in run m6, and never again.
  The set expires 60.001 s later and the machine resets (65.4 s to
  69.5 s of host time in five runs). The boot stage then starts the
  kernel again.
- **F7. What the kernel does in those 60 s.** Its log runs normally up
  to 8.4 s. Then `AppleGen1SPMIController` of `aop-spmi1` and of
  `nub-spmi1` each print one line, "Rsp queue: 0", about 950 times a
  second in sum, from 16 ms and 17 ms to 34 ms after their "Start" line
  until the reset. Beside them only the temperature sensor's "sensor
  off" line and a few lines of the power manager appear, until 64.18 s:
  there the kernel prints that the RTC did not show up, and starts the
  BSD part (`mcache`, `mbinit`, `bsd_autoconf`, the interfaces `lo0` and
  `gif0`). The last line seen is at 65.780 s of the kernel's log, in a
  run paused at 66 s of host time. The reset follows.
- **F8. Only vCPU 0 has run.** At 62 s and at 66 s of host time the
  vCPUs 1 to 7 have executed 0 instructions, and vCPU 0 about 35 to 37
  thousand million. The kernel's `mcache` line counts 8 CPUs.

## The reading

Source: the J293 Mac (MacBookPro17,1), m1n1 v1.9.9 with the patch of
card #2737, right after iBoot (boot firmware 13.5 under the 26.6 system
firmware, MR2 of `M1N1-SETUP.md`), the screen page, the operator's photo
of 2026-12-18. The aperture is `0x2_0000_0000` and the planes are 0x40000
apart (V3p). All four planes are the same.

| Offset in a plane | The 8 words from there on |
|---|---|
| +0xa000 | `00010040 002b0020 00010040 00010020 00020040 00010040 00010020 00010010` |
| +0xa020 | `00030008 00400040 00030040 00010040 00010020 00010040 00010020 00010040` |
| +0xa040 | `00010040 00400040 00400040 00400040 00400040 00400040 00400040 00400040` |
| +0xa060 | `00400040 00400040 00400040 00400040 00400040 00400040 00400040 00400040` |
| +0xa080 to +0xa0fc | all 0 |

Limits of the reading: it passed through a photo and a transcription by
hand, it is of one Mac, and it is the state for a boot object that is
not a kernel (MR2). The words are those of the 13.5 boot firmware, which
is the firmware of the image that the model boots.

## The change

- **The words.** `amcc::M1_PLANE_WORDS` holds the 64 words, and
  `amcc::M1` names them (`Layout::plane_words`). The lock block
  (`AmccLock`, card #2684) answers them in each of its planes. A word
  keeps what is written, in its plane only. A reset puts the reading
  back. The words are part of the block's snapshot, and a snapshot from
  before this card, which has none, restores the reading.
- **Nothing outside the range is filled.** +0x9ffc and +0xa100 read 0
  and are logged as before. The CTRR limits stay 0 at reset (Q5), and
  the lock of a plane's CTRR registers does not hold these words.
- **The texts.** The module text of `amcc.rs` and row H9 of `DESIGN.md`
  name the source, the method and the mark.
- **Tests** (`amcc/tests.rs`): on a made-up layout, each plane reads its
  words, keeps a write of one in that plane only, merges a byte write,
  keeps them over a snapshot, and gets the layout's values back at a
  reset. A snapshot without the words restores the layout's values, and
  one whose words do not fit is refused. On `M1`, each of the four
  planes answers the 64 words of the reading, +0xa010 is not 0, the
  words outside the range read 0, and the CTRR rules of card #2684 hold
  beside them.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on, paused after the given time of host time or at the panic's trap
(MC6j F8), which no run reached. l1 to l8: the release build of
`06eeea84b` (a write of a word dropped). m1 to m6: the release build of
`039141ec4` (a write kept). The card's last commit differs from
`039141ec4` in comments, texts and the layout of one expression.

| Run | Pause | Result |
|---|---|---|
| l1 | 75 s | no panic. The reset at 68.523 s. The second start of the kernel reaches the SEP's request at 72.5 s. The accesses of F4 and F5 |
| l2 | 62 s | no panic. vCPU 1 to 7 at 0 instructions. The log lines of the SIO HMAC are no longer in RAM (the log's ring has turned) |
| l3, l4, l5 | 20 s, 12 s, 12 s | the same, with two more search texts: none found, for the same reason |
| l6 | 12 s, the ring dumped | 1,899 lines from 10.239 s to 11.800 s: 992 of `nub-spmi1`, 894 of `aop-spmi1`, 12 "sensor off" |
| l7 | | lost: a mistake in my command started it twice. I stopped the one `vmlab-hv` of the work folder that it left |
| l8 | 9 s, the ring dumped | 855 lines from 0.031 s to 8.798 s. `aop-spmi1`: "Start" at 8.371 s, the first repeated line at 8.387 s. `nub-spmi1`: 8.519 s and 8.536 s |
| m1 | 75 s | no panic. Plane 0 +0xa010 first read at 5.248 s. The reset at 68.119 s. The same counts of accesses as l1 |
| m2 | 9 s, the ring dumped | `aop-spmi1`: 8.384 s and 8.401 s. `nub-spmi1`: 8.428 s and 8.462 s. The 14 writes of F4, the same 4 that differ |
| m3 | 66 s, the ring dumped | 1,888 lines from 64.001 s to 65.780 s: 1,034 of `aop-spmi1`, 790 of `nub-spmi1`, 61 others, among them the RTC line at 64.177 s and the BSD lines after it (F7). vCPU 1 to 7 at 0 instructions |
| m4 | at the reset's log line | the pause came at 69.52 s, after the reset: the RAM is written again, no log |
| m5 | 67 s | the reset had come at 66.411 s: no log |
| m6 | 75 s, the watchdog's writes logged | 4 writes at 5.402 s (+0x10, +0x14, +0x1c, +0x10), no other before the reset. Set 1 expires at 65.403 s. The second start writes the same 4 at 73.975 s |

The times of the rows l6, l8, m2 and m3 are the kernel's own time stamps.
The other times are host time from the first line of vmlab-hv's log. The
two differ by about 0.2 s at 66 s.

The first accesses of the memory controller after the assertion (run l1,
the same in m1 and m2):

| Place | Read or written | Count |
|---|---|---|
| Plane 0 +0xa004 to +0xa014, +0xa01c, +0xa020, +0xa028 to +0xa040 | read, then written | 14 words (F4) |
| Plane 0 +0x1c00 (the cache status of V3p) | written | 1 |
| Plane 0 +0x1c04 | read | 1, no register |
| Plane 0 +0x10010 | written | 1, no register |
| Plane 0 +0x24000 to +0x2400c, +0x25000 to +0x2510c | read | 72 words, no register |
| Plane 0 +0x24058 to +0x24164 | written | 68 words, no register |
| Planes 0, 1 and 2, +0x27000 and +0x27004 | written | 2 words each, no register |
| Planes 0, 1 and 2, +0x27008 to +0x270ac | read | 34, 32 and 6 words, no register. Plane 3 is not reached |
| The aperture +0x100014 (the word after the broadcast register +0x10000c, which is written 32 times) | written | 1, no register |
| `0x2_0015_8050`, `0x2_0020_058c`, `0x2_0020_4000` | written, written, read | no device. The machine's log names the tree's nodes `/arm-io/pmp`, `/arm-io/error-handler` and `/arm-io/pmp` |

The first accesses with no device outside the memory controller, after
the assertion (run m1): `/arm-io/pmp` (3 addresses),
`/arm-io/event-log-handler` (1), `/arm-io/nub-spmi1` (`0x2_3d0e_1300`, at
8.815 s), `/arm-io/aop-spmi1` (`0x2_4a82_9300`, at 8.837 s), `/arm-io/pmgr`
(2) and `/arm-io/mtrtempsensor17` (1, the last one, at 10.277 s). No
device is accessed for the first time after that.

## The rows (HM4)

No new row of `M1_ROWS`. One device part:

| Part | Mark | What may show it wrong |
|---|---|---|
| Each plane holds the 64 words of the reading at reset | TR: read on one real M1, through a photo and by hand, for a boot object that is not a kernel | a second reading (`mccplanes.py`, `M1N1-SETUP.md`), or a reading under a 13.5 kernel |
| A word keeps what is written, in its plane | TR: the trace has the writes and no read after one | a trace with a read after a write, or a text of the registers |

## Risks

- **R1. A typing mistake in the transcription** would not show in any
  test: the tests hold the same words. The kext accepts all 14 words
  that it reads.
- **R2. The 221 words with no register read 0.** The kext reads 145 of
  them. If a real M1 holds values there, the kext may take another path
  than on a Mac. No check of them is seen in 60 s.
- **R3. The second start after the reset** runs with the words as the
  reset leaves them (the reading), which is what a real reset through
  iBoot would give.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (first part). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the last run the build under
`b2730/target` is removed and no `vmlab-hv` of the work folder runs. The
four files of the boot set (mode 0400, in a folder of mode 0700), the
runs with their dumps of the kernel's log ring, and the tools stay under
`/home/vmlab/src/stc/b2730`.

The tools are those of `b2736` and seven new ones: `planes.py` (the first
accesses of the lock block by plane and offset), `wr.py` (for each write
of a word: whether it is the value of the reading, else the bit numbers
that differ), `times.py` and `rest.py` (vmlab-hv's own log lines with
their times), `wdt.py` (the watchdog's writes: time and offset),
`ring.py` and `ring2.py` (the kernel's own log lines in a dump of its log
ring, addresses masked, the path of Apple's build root cut), and a
`DUMP` option of `mboot.py` that keeps a range of physical memory in the
run.

What left helios: the places, counts and times above, bit numbers,
vmlab-hv's own log lines (among them the names of the system registers
that each core first reads or writes, with no value, and the addresses of
first accesses with no device), counts of executed instructions, and
about 150 lines of the kernel's own log with addresses masked. In some of
them the mask left the digits of a device's physical address of the tree
after a doubled `0x`. They are in no file of the repo. No value that the
guest writes left helios, and no string of an Apple file.

## Questions for the operator (MC6l, second part)

- **Q22. What to work on next.** The boot now ends at the watchdog (F6),
  and three things lie before it.
  - O1. The two SPMI controllers `nub-spmi1` and `aop-spmi1` (F7): find
    with a trace what their driver waits for, and model it. The RTC that
    does not show up at 64.18 s may be behind one of them. Recommended
    first, because it is the first thing that goes wrong in the log.
  - O2. The watchdog (F6): find who pings it on a Mac and why nothing
    does here. If it is a part of the system that starts after the BSD
    part, the 60 s are used up by the wait of F7, and O1 comes first
    anyway.
  - O3. The vCPUs 1 to 7 that never run (F8): find where the kernel
    starts them and whether it has tried.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6l, second part)

`MC6-REPORT.md` (MC6k, MC6n, MC6o), `M1N1-SETUP.md` and `DESIGN.md` of
this repo, and the code of the model (`amcc.rs`, `wdt.rs`). The reading
came by the card's hand-off. No text of T1 to T3 was read for this part,
and none outside the design's list.

# MC6p: the SPMI controllers `nub-spmi1` and `aop-spmi1` answer, the "Rsp queue" loop is gone, and the kernel sends no SPMI command and unmasks no line of the AIC (Q22 = O1)

The report of card #2738. Q22 was answered as a technical order: O1, the
two SPMI controllers, first. This card traces what the kernel does with
them, models the controller's registers from the public texts, and boots
the 13.5 image on the real build. Every *measured* fact is from helios on
2026-12-18, as the account vmlab, by the checklist F5, in the work folder
`b2738`, with the boot set and the description of MC6 (copied on helios
from `b2730/set`).

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
bit numbers, numbers of `reg` and `interrupts` of the tree, and lines
that the kernel printed with every address masked. No value that the
guest writes is named. No Apple binary was disassembled or changed (MD2,
MD3).

## The result in short

- **F1. The loop is gone.** With a controller at the first `reg` of
  `nub-spmi1` and of `aop-spmi1` that says its receive FIFO is empty, no
  run has a "Rsp queue" line: 0 of 805 lines of the kernel's log in the
  first 64.8 s (run r2). Each of the three controllers prints its "Start"
  line and nothing after it.
- **F2. Why it looped** (*est.*, from the fields of T1). With no device
  the status read 0. In the status, bit 24 set means the receive FIFO is
  empty and bits 23 to 16 are its count. A status of 0 says "not empty,
  0 words", and the kext printed that count for as long as the FIFO was
  not empty.
- **F3. The kext does one thing with each controller.** It reads the
  status, +0x00 of the first `reg`, once, as 4 bytes. It writes nothing:
  no command, no word of the interrupt areas, not the action register.
  It accesses neither of the two other `reg` entries of the node. This
  holds for all three controllers, `nub-spmi` included, up to the reset.
  So no slave is addressed, and the trace names no register of a PMU.
- **F4. The RTC still does not show up.** The kernel prints that line at
  64.156 s of its log (r2), then starts the BSD part as before.
- **F5. The next stop is the one of MC6l F6: the watchdog resets the
  machine.** The kernel writes the watchdog once, 4 writes (+0x10, +0x14,
  +0x1c, +0x10) at 6.080 s of host time, and never again. The set expires
  at 66.080 s and the machine resets (r1). The last line of the kernel's
  log before it is at 64.762 s (r2). There is no panic.
- **F6. vCPUs 1 to 7 still execute nothing** (r2, at 65 s of host time:
  vCPU 0 about 15.9 thousand million instructions, the others 0).
- **F7. The kernel unmasks no line of the AIC.** Its interrupt
  controller driver accesses the AIC in 27 ms (6.115 s to 6.142 s of host
  time in r1): it reads +0x0000 and +0x0004, masks the IPIs of CPU 0
  through its view (+0x5024), writes all 896 target words, sets all 28
  mask words, reads and writes +0x0010 (bits 20, 21 and 22), and last
  writes +0x6000 (bits 6, 7 and 31). The model has no register at +0x0000
  and none at +0x6000, and neither T1 nor T2 names one there. After that
  the kernel does not access the AIC again before the reset: no write of
  a mask-clear word in 66 s. So no driver has enabled an interrupt, among
  them the AIC lines of the three SPMI controllers.
- **F8. Which devices of the model the kernel uses in the 66 s** (the
  new first-access log, r1): the nodes `uart0`, `dockchannel-uart`,
  `error-handler`, `pmp`, `sep`, `nub-gpio`, `smc-gpio`, `aop-gpio`,
  `aic`, `wdt` and the three SPMI controllers. The last new one is
  `smc-gpio` at 8.790 s. The SMC's coprocessor block is not accessed.

## The trace

The method is the register method on the model's own log, with three new
log lines that hold no Apple content (see "The change"): every access of
an SPMI controller, every access of the AIC, and the first read and the
first write of each page of a device with the tree's node that names it.
The guest trace of MC6b was not needed: the question was which registers
are accessed, and no exception is involved.

The nodes (HM2, run m1 of `b2730`):

| Node | `reg` 0, the registers | `reg` 1 | `reg` 2 | Second interrupt | Children, with the slave id of `reg` |
|---|---|---|---|---|---|
| `nub-spmi` | `0x3d0d9300`, 0x100 | `0x3d0d8e00`, 0x100 | `0x3d0d8400`, 0x78 | `0x157` (343) | `spmi-pmu` (`hw-name` `sera`, slave 0xf), `btm` (slave 0xf) |
| `nub-spmi1` | `0x3d0e1300`, 0x100 | `0x3d0e0e00`, 0x100 | `0x3d0e0400`, 0x78 | `0x161` (353) | `spmi-simetra` (slave 0xf) |
| `aop-spmi1` | `0x4a829300`, 0x100 | `0x4a828e00`, 0x100 | `0x4a828400`, 0x78 | `0x13f` (319) | `stockholm-spmi` (slave 0xc) |

Each node is `spmi,gen1` and an interrupt controller. `interrupts` has 27
entries and `interrupt-parent` three: the first entry's parent is the
node itself, the second's is the AIC, and the parent of the other 25
(`#num-fault-irqs`) is the node itself. The node of the RTC is
`spmi-pmu`: it has the properties `info-rtc`, `info-rtc_alarm_*` and
`info-clock_offset`. Its `function-external_standby` names the node
`/arm-io/smc/iop-smc-nub/smc-pmu`, and its `function-suspend_helper`
names `/arm-io/pmgr`.

What the kext does, by run r1 (80 s, two boots: the counts are twice
those of one boot):

| Controller | Accesses | First at (host time) |
|---|---|---|
| `nub-spmi` | 2 reads of +0x00, 4 bytes: empty, counts 0 | 6.428 s |
| `nub-spmi1` | the same | 8.006 s |
| `aop-spmi1` | the same | 8.741 s |

No access with no device falls in the pages of the three nodes, so the
`reg` entries 1 and 2 are not accessed. The kernel's "Start" lines of the
three controllers are at 5.752 s, 7.784 s and 7.804 s of its log (r2).

What the kext waits for is not in the trace: after the one read it does
nothing with the controller. Two facts limit the answer. The slaves'
drivers send no command, so they have not started or they wait for
something before their first command. And no line of the AIC is unmasked
(F7), so a driver that waits for an interrupt, or for the interrupt
controller to take its registration, cannot go on. Which of the two holds
for the SPMI drivers is *not measured*: it needs the reason why the
interrupt controller driver stops after its write of +0x6000.

## What the public texts say

| Source | What it says |
|---|---|
| T1, the Asahi documentation at `91f1406b`, page "SPMI" | The first of the 3 areas of the ADT holds the registers: the status at +0x00, the push of the transmit FIFO at +0x04, the pull of the receive FIFO at +0x08, the mask area from +0x20, the flag area from +0x60, `CONFIG1` at +0xa0, the action register at +0xa4, the cursors and the peek registers from +0xb0 to +0xbc. `spmi,gen1` is the M1's. A batch is a command or a reply word and 0 to 16 data bytes in words of 4. The fields of a command (opcode, slave, the notify bit 15, the parameter) and of a reply (opcode as sent on the bus, slave, acknowledge, one parity bit for each byte). The basic forms carry the register and the value in the parameter. Each FIFO holds 64 words, with a count, an empty bit and a full bit in the status. Bit 0 of the action register clears both FIFOs. 256 lines of the bus and the lines of the controller: notify (bit 0), the read failures (bits 6 and 11), the acknowledge failure (bit 7), and the fail line (bit 27) after a read of the empty receive FIFO, which no write clears. A masked line still triggers. Of the AIC lines of the node only the second is of interest. |
| T1, page "Apple Interrupt Controller (AIC)" | The registers that the model has. Nothing at +0x0000 and nothing at +0x6000. |
| T2, m1n1 v1.9.9, `src/spmi.c` | The first generation's three registers and their masks, the opcodes, the order of a command: status, command, data words, a wait for the receive FIFO, the reply. |
| T2, `proxyclient/m1n1/hw/spmi1.py`, `spmi.py`, `trace/spmi.py` | The same registers with their fields, the names of the controller's lines, the full bits, the basic forms with the value in the parameter. |
| T2, `src/aic_regs.h` | The AIC's register names. None at +0x0000 of a version 1 AIC and none at +0x6000. |
| T4, the Asahi fork of Linux at `asahi-7.3.4-2`, `drivers/spmi/spmi-apple-controller.c` | The mask area at +0x20 and the flag area at +0x60 with 256 lines of the bus and 32 of the controller, line 256 after a command with bit 15, a write of 1 to clear a flag, the flush of the FIFOs at +0xa4 bit 0, polling when the node has no interrupt. |
| T4, `Documentation/devicetree/bindings/spmi/apple,spmi.yaml`, the node `spmi@23d0d9300` of `t8103.dtsi` | One `reg`, one optional interrupt. The Linux tree gives the M1's controller no interrupt and the PMIC at slave 0xf. |

The texts give no register of the slaves `simetra` and `stockholm`. The
PMU registers that the kernel needs at this point are none: it sends no
command (F3). The registers of the `sera` PMIC that Linux uses are in the
model since card Z12.

## The change

- **The controller** (`vmlab-hv-devices/src/apple/spmi.rs`, mark TR with
  the sources in the module text). New: the mask and the flag areas (9
  words each) with the controller's five named lines and an AIC line
  that is high while a line is unmasked and triggered. The notify line
  after a command with bit 15. The failure lines when no slave answers.
  The fail line after a read of the empty reply register. The action
  register's clear of the FIFOs. The full bit of the status. The basic
  register forms now take the register and the value from the parameter
  and need no data word, as T1, T2 and T4 say (the model of card Z12
  waited for a data word after a register write, which no guest sent).
  A read that no slave answers has its data words, as T1 says, with no
  parity bit.
- **Three controllers.** `nub-spmi` keeps the PMIC at slave 0xf and gets
  its AIC line, 343. `nub-spmi1` (`0x2_3d0e_1300`, line 353) and
  `aop-spmi1` (`0x2_4a82_9300`, line 319) are new, with no slave: a
  command gets a reply with no acknowledge and no parity bit, the failure
  line triggers, and the first command to each slave is logged. V4 checks
  the three nodes of the user's tree: `reg` 0 and the second interrupt.
- **Not built** (D7, no guest accesses them): `CONFIG1`, the cursors and
  the peek registers, the two other `reg` entries of the node, a slave of
  `nub-spmi1` or `aop-spmi1`. A register with no model reads 0, drops a
  write, and its first access is logged.
- **Three debug logs**, off unless their target is turned on:
  `vmlab_hv_devices::apple::spmi` and `vmlab_hv_devices::apple::aic` at
  trace give a line for each access, the AIC at debug a line for each
  write that unmasks lines, and `vmlab_hv_vmm::apple::touch` at debug
  gives the first read and the first write of each page of a device, with
  the tree's node (`hv/docs/guest-trace.md`).
- **Tests.** `spmi/tests.rs`, on made-up commands: 9 new tests (a
  controller with no slave, the acknowledge failure, the notify line, the
  words of the bus lines, the fail line up to a reset, the action
  register, the basic forms, the full bit, a snapshot with the areas and
  one from before them). The test of an absent slave of card Z12 now
  expects the data word. `apple/tests.rs`: the three controllers on the
  machine's bus, each raising and lowering its AIC line, in the map that
  V4 checks, as sections of a snapshot, masked again by a reset. The
  made-up tree has the three nodes.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on, paused after the given host time. No run reached the panic's
trap. p1 to p3: the release build of `3b4f543bf` (the first model). p5,
p6 and p7: builds of `19ef3144d`, `229ae7c55` and `cb60ff1d0`, which add
the debug logs. r1 and r2: the build of `7324bd2f7`, the card's last
code. The commits after it change texts only.

| Run | Pause | Result |
|---|---|---|
| p1 | 20 s | each controller: one read of the status, nothing else. No access with no device in their pages. 4 writes of the watchdog |
| p2 | 12 s, the ring dumped | 513 lines to 11.628 s, no "Rsp queue" line. "Start" of `aop-spmi1`, `nub-spmi1`, `nub-spmi` at 9.198 s, 9.271 s, 9.289 s |
| p3 | 66 s, the ring dumped | 779 lines to 65.794 s, no "Rsp queue" line. The RTC line at 65.409 s, then the BSD lines. vCPU 1 to 7 at 0 instructions |
| p4 | 14 s, every device module of the model at debug | lines of the DockChannel and the SEP only |
| p5 | 30 s, the first-access log | the nodes of F8. The last new one at 7.871 s |
| p6 | 30 s, the AIC's unmask log | no line unmasked |
| p7 | 20 s, the AIC's accesses | the accesses of F7 from 6.521 s to 6.611 s, none after |
| r1 | 80 s, all logs | F3, F5, F7, F8. The reset at 66.080 s. The second boot does the same from 74.2 s on |
| r2 | 65 s, the ring dumped | 805 lines to 64.762 s, no "Rsp queue" line. The RTC line at 64.156 s. vCPU 1 to 7 at 0 instructions. 4 writes of the watchdog |

The times of the kernel's lines are its own time stamps, the others are
host time from the first line of vmlab-hv's log.

## The rows (HM4)

No new row of `M1_ROWS`. The device parts:

| Part | Mark | What may show it wrong |
|---|---|---|
| The registers of a `spmi,gen1` controller: status, command, reply, the mask and flag areas, the action register | TR: T1, T2, T4. T1 is written from the third generation and says the older ones seem to be compatible | a trace of a command of macOS, or a text of the first generation |
| The AIC line is the second interrupt of the node | TR: T1 | a kext that takes another entry |
| Every bit of a mask word keeps what is written | D | a kext that reads a mask back |
| A read that no slave answers has data words of 0 | D for the bytes, TR for the count | a trace of a real bus |
| `nub-spmi1` and `aop-spmi1` have no slave | D: no text of the slaves | a driver of a slave that needs an answer |

## Risks

- **R1. The slaves that do not answer.** When the kernel does send
  commands, the drivers of `spmi-simetra` and `stockholm-spmi` get no
  acknowledge. A real Mac mini has the first. What its driver then does
  is not known.
- **R2. The changed basic forms and the data words of an unanswered
  read** change what card Z12 built. The Asahi Linux guest uses the
  extended forms on a slave that answers, and the tests of Z12 pass.
- **R3. The check of V4 now names three more nodes.** A tree of another
  machine whose SPMI nodes differ is refused by name. The J274 tree
  passes.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work. Both are checked again
after the last commit, with the result in the card's report beside `just
ci::check`. After the last run the build under `b2738/target` is removed
and no `vmlab-hv` of the work folder runs. The four files of the boot set
(mode 0400, in a folder of mode 0700), the runs with their dumps of the
kernel's log ring, and the tools stay under `/home/vmlab/src/stc/b2738`.

The tools are those of `b2730` and six new ones: `spmi.py` (the SPMI
controllers' accesses by offset and size, the commands by the fields of
the public format, the bit numbers written to an interrupt area),
`acc.py` (a device's accesses by offset and size, with bit numbers on
request), `tg.py` (vmlab-hv's own log lines by target), `ring3.py` (the
kernel's own log lines in a dump of its log ring: every hex number and
every run of 6 or more hex digits masked, the path of Apple's build root
cut), `irq.py` and `fn.py` (the interrupt cells of a node, and the node
that a `function-` property names).

What left helios: the places, counts, times and bit numbers above,
vmlab-hv's own log lines, the names of nodes and properties of the tree
with the numbers of `reg` and `interrupts`, and about 200 lines of the
kernel's own log with addresses masked and paths cut. Three of those
lines hold the date and time at which a kext was built, and one the
version of the file system kext. `rest.py` of `b2730` printed 4 lines of
the watchdog's log with the values written, which are the kernel's
timeout and control words of MC6l F6 and no identity value. They are in
no file of the repo. No string of an Apple file left helios.

## Questions for the operator (MC6p)

- **Q23. The next step.** O1 is done as far as the trace reaches: the
  controllers answer and the kernel does not use them yet. Before O2 (who
  pings the watchdog) and O3 (the vCPUs that never start), F7 is the
  earliest thing that differs from a working boot.
  - O1. The AIC first: find from the texts and a trace what the kernel's
    interrupt controller driver does at +0x0000 and +0x6000 and why no
    line is unmasked after it. Recommended: a kernel in which no driver
    has an interrupt explains the wait for the RTC, and may explain O2
    and O3.
  - O2. The watchdog as Q22 O2 has it.
  - O3. The vCPUs as Q22 O3 has it.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6p)

`MC6-REPORT.md` (MC6l, second part) and `DESIGN.md` of this repo, the
code of the model (`spmi.rs`, `pmic.rs`, `aic.rs`, `apple.rs`). T1 at
`91f1406b`: the pages "SPMI" and "Apple Interrupt Controller (AIC)". T2,
m1n1 v1.9.9: `src/spmi.c`, `src/aic_regs.h`,
`proxyclient/m1n1/hw/spmi1.py`, `proxyclient/m1n1/hw/spmi.py` and
`proxyclient/m1n1/trace/spmi.py`. T4, the Asahi fork of Linux at
`asahi-7.3.4-2`: `drivers/spmi/spmi-apple-controller.c`,
`Documentation/devicetree/bindings/spmi/apple,spmi.yaml` and the SPMI
node of `arch/arm64/boot/dts/apple/t8103.dtsi`. The Asahi documentation
of the PMU and the RTC was not read: no command reaches a slave. No text
outside the design's list and the card's.

# MC6q: the kext of the memory cache never ended its start, so the power manager's driver, the other CPUs and every interrupt waited. Fixed. The next stop is a panic of the power manager's driver: `voltage-states1` (Q22 O2 and O3)

The report of card #2739. Q23 was answered as a technical order: the AIC
first, then the other vCPUs (O3) and the watchdog (O2), as one card. Every
*measured* fact is from helios on 2026-12-18, as the account vmlab, by the
checklist F5, in the work folder `b2739`, with the boot set and the
description of MC6 (copied on helios from `b2738/set`).

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
bit numbers, numbers of `reg` of the tree, names of properties and of
kernel classes, and lines that the kernel printed with every address and
every number masked. No value that the guest writes is named. No Apple
binary was disassembled or changed (MD2, MD3).

## The result in short

- **F1. One cause for F6 and F7 of MC6p.** The 13.5 kext of the memory
  cache (`AppleT8103MemCacheController`, the driver of `/arm-io/mcc`)
  never came back from its start. It sets bit 0 of the memory
  controller's broadcast register, writes the register at +0x1c00 of
  plane 0 once (bit 4), clears the broadcast bit, and then reads +0x1c04
  of plane 0 again and again. The model had no register at +0x1c04, so it
  read 0 for ever: 1384 reads in the last 118 thousand blocks of one
  trace window, with no end.
- **F2. Who waited for it.** The power manager's driver
  (`AppleT8103PMGR`) prints its start line, reads 113 names, the last of
  them `function-mcc_ctrl` of `/arm-io/pmgr` (8 bytes: the node of the
  memory controller and a function), and then does nothing more: it
  waits for the driver that offers that function. It had not accessed one
  register of the power manager in 66 s.
- **F3. Why vCPUs 1 to 7 never start (O3).** T3,
  `iokit/Kernel/arm/AppleARMSMP.cpp`: the kernel thread `cpu_boot_thread`
  waits for the interrupt controller to register with the CPU's pass-through
  controller, then for a service of the class `IOPMGR`, and only then
  registers and starts each CPU through it. The power manager's driver
  never became a service (F2), so no CPU was started. Nothing of the CPU
  start block of the model is involved: the kernel never wrote it.
- **F4. Why the kernel unmasks no AIC line** is *not measured* directly.
  What is measured: the AIC's driver ends its own start (two log lines,
  then the accesses of MC6p F7 in 27 ms), and its last write, +0x6000,
  is to a place that no listed text names (T1's page, T2's
  `aic_regs.h`, T4's driver). The kernel's line right before it counts
  "Shared Timestamps". The model needs nothing there: the write is
  dropped and nothing reads it back. *est.*: the drivers that would
  enable a line wait for the power manager (their clocks and power
  domains), as the CPUs do. A boot past the power manager's start will
  show it.
- **F5. The fix.** Three parts of the model, all marked TR (see "The
  change"): the enable of the memory cache and the counts of its ways
  (T2), the broadcast write (the trace), and three properties on the
  power manager's node (the trace). With the first two the kext of the
  memory cache ends its start and the power manager's driver goes on.
- **F6. The next stop: a panic of the power manager's driver**, at 9.02 s
  of the kernel's log (run r1, 9.07 s of host time), with no reset:
  `ApplePMGR::initDriver`, line 1261, "voltage-states1 not found". The
  node `/arm-io/pmgr` of the restore image's tree has `voltage-states0`
  (24 bytes), `voltage-states2` (32) and `voltage-states9` (8), and no
  `voltage-states1`: iBoot writes it. Its content is the table of
  voltages of a performance domain, which is a calibration of one chip.
  No listed text gives its values for the T8103 (Q24).
- **F7. At the next stop:** the kernel has unmasked 0 lines of the AIC,
  vCPU 0 has run about 3.0 thousand million instructions and vCPUs 1 to 7
  none, the kernel has not accessed the power manager's registers, and
  the watchdog has 5 writes (the 4 of MC6p F5 and one of +0x0c right
  after them), all from the watchdog driver's start.
- **F8. The watchdog (O2)** is not settled, and the report says why. In
  the 60 s before the reset of MC6p the kernel's timers ran (its waits
  ended at 25 s, 45 s and 64 s of its log) and nothing wrote the watchdog
  a second time, so no kernel timer pings it in that state. T3 has the
  open base class (`IOWatchDogTimer.cpp`): it is set from a property that
  a client writes, and it has no timer of its own. The driver of the M1
  (`AppleARMWatchdogTimer`) is closed. Whether a kernel thread or a user
  process pings it is *not measured*: the new stop comes 0.9 s after the
  watchdog is armed, 59 s before it would expire. The reset of MC6p F5
  was a consequence of F1: the boot stood still for 60 s.

## The trace

**The method.** The register method could not answer "what does a driver
wait for": the driver touches no register while it waits. The guest
trace of MC6b got two keys (see "The change"): `read=<place>` matches a
load of a place, and `after=<n>` writes the rings n blocks after the
match. A line that the kernel prints gives the place: the text of its
format is searched in the guest's memory through the MMU of vCPU 0, and
its place in a segment of the kernel collection is the same in every
run. The load ring after the match then holds what the kernel read. A
tool on helios puts the loaded bytes together by address and prints only
texts of name characters that end at a zero byte: the names of
properties, classes and bundles that the kernel reads. No instruction is
read or decoded.

**The power manager's driver** (run pm2: `read` on the format of
"ApplePMGR: Starting", `after=150000`, 250000 loads). After the match
the kernel reads 113 names in 44602 blocks: its own class name, then
about 100 property names of `/arm-io/pmgr` in the order of the driver's
text (`cpu-apsc`, `soc-tvm`, ... `die-count`, `perf-counter-version`),
and last `function-mcc_ctrl`. In the 105 thousand blocks that follow, no
name of the driver and no device access (0 loads from a device page).

**The memory cache's kext** (runs ds2 to ds7: `read` on the format of
"Invalid DSID group", a line that this kext prints, with `after` from
30000 to 500000). Before the line it reads its class name and the names
`mcache-pmp`, `pmp_ptd_reg_idx`, `disable-mcc`, `dcs-enable-thermal-loop`
and `config-data`. Its accesses, by the device pages of the trace:

| Blocks from the line | Accesses |
|---|---|
| -21760 to -21694 | 16 loads: `DRAMCFG0` and `DRAMCFG1` of the 8 DCS blocks (MC6n) |
| -6272 to -1282 | 14 words of plane 0 from +0xa004 to +0xa040, each read once and written once, each write between two writes of +0x10000c (the broadcast) and of +0x100014 |
| 0 | the line "Invalid DSID group" (the kext goes on after it) |
| +271101 to +276054 | 1454 loads of 8 bytes at `reg` 3, 4, 8 and others of `/arm-io/pmp` (the kext reads `mcache-pmp`), and of +0x584 of `reg` 2 of `/arm-io/mcc` |
| +381782 to the end of the window (+500000) | 1384 loads of 4 bytes of +0x1c04 of plane 0, one after the other |

The order of the writes around the last row, by the model's own log of a
boot with no trace (run m1): the broadcast with bit 0, a write of
+0x10010, the broadcast with no bit, the broadcast with bit 0, +0x1c00
with bit 4, the broadcast with no bit. The broadcast register is written
32 times in the kext's start, always as a pair around one write of plane
0. The lockdown of the CTRR registers at 3.4 s (XNU, not the kext)
writes each plane by itself, with no broadcast.

**After the first fix** (run b1: the enable and the counts, no
broadcast). The kext reads +0x1c04 of plane 0 once and then +0x41c04, of
plane 1, where the counts were still 0, and stays there. So it expects
the write of plane 0 under the broadcast to reach each plane. With the
broadcast (run b2) it reads +0x1c04 of the four planes, once each, and
ends its start.

**The power manager's driver, past its wait** (run b2). It panics at
7.87 s of the kernel's log: `AppleT8103PMGR::initDriver`, line 397,
"REQUIRE failed: data". The trace at the block that calls `panic` (run
pn2, `at` on the caller): the driver looks up `/chosen`, reads its
`chip-id`, makes a new symbol of the name `tunableh-board-id` and looks
it up in a table of 68 entries, which is the size of the registry entry
of `/arm-io/pmgr` (67 properties in the tree) and not of `/chosen` (84).
The name is in no node of the restore image's tree. The kernel's text
holds two more names of the form, `tunableh-major-rev` and
`tunableh-minor-rev`, beside the symbols of a library `tunableh` in its
link table (`tunableh_init`, `tunableh_apply` and 19 more): the kernel's
own table of register settings, chosen by chip, board and revision. With
the three properties on the node (run b3) line 397 passes, which
confirms the node, and the driver reaches F6.

## What the public texts say

| Source | What it says |
|---|---|
| T1 at `91f1406b`, page "Apple Interrupt Controller (AIC)" | The registers the model has, the counter at +0x8020 and +0x8028, "TODO" for the per-core offsets. Nothing at +0x0000 and nothing at +0x6000. |
| T1, page "Symmetric Multiprocessing (SMP)" | The CPU start block at +0x54000 of the power manager on the M1, the system word at +0x4 and the cluster words from +0x8, the reset vector at `cpu-impl-reg`. The model has all of it (card Z2). |
| T1, page "Watchdog Timer (WDT)" | The counter, the alarm and the control of the reset set at +0x10, +0x14 and +0x1c, and a second set at +0x0, +0x4 and +0xc that reboots into recovery. |
| T1, page "ADT" | No name of F6 or of V3s. |
| T2, m1n1 v1.9.9, `src/aic_regs.h` | No register at +0x6000 of a version 1 AIC. |
| T2, `src/mcc.c`, `mcc_enable_cache` | For the T8103: `PLANE_CACHE_ENABLE` is +0x1c00 of a plane and takes the count of ways, 16. `PLANE_CACHE_STATUS` is +0x1c04, with the count of data ways in bits 14 to 10 and of tag ways in bits 9 to 5. m1n1 writes the enable of each plane and waits at most 10 ms until both counts are 16. |
| T2, `proxyclient/m1n1/adt.py` | `voltage-states*` is a list of 32-bit integers. No value. |
| T3, `iokit/Kernel/arm/AppleARMSMP.cpp` | `cpu_boot_thread`: waits for the platform expert, makes the pass-through controller, waits for its child controller (the AIC), waits for a service `IOPMGR`, then registers and starts each CPU with `PE_cpu_start`, which calls the power manager's `enableCPUCore`. |
| T3, `iokit/Kernel/PassthruInterruptController.cpp`, `IOPlatformExpert.cpp` (`lookUpInterruptController`) | The AIC registers with the pass-through controller, and a driver that registers an interrupt sleeps until the controller of that name is registered. |
| T3, `iokit/Families/IOSystemManagement/IOWatchDogTimer.cpp` | The open base class of a watchdog: set from a property, set to 0 at stop and at sleep, no timer of its own. |

The tree gives the memory controller's lock block the name
`cache-status-reg-offset` for +0x1c00 (card #2684). T2 calls that word
the enable and the next one the status. The model follows T2 for the
meaning and keeps the tree's mask.

## The change

- **The guest trace** (`vmlab-hv-tcg-aarch64/src/trace.rs`,
  `hv/docs/guest-trace.md`): the key `read=<place>`, a load that covers
  the place, and the key `after=<n>`, which writes the rings n blocks
  after a match of `at` or `read`. With `read`, as with `at`, an
  exception writes only when the spec gives a part of the exception
  trigger. 2 new tests on the made-up guest, with the interpreter and the
  JIT, and the spec test.
- **The memory controller's lock block**
  (`vmlab-hv-devices/src/apple/amcc.rs`, mark TR, sources in the module
  text). The register of `cache-status-reg-offset` now keeps the ways
  written under the tree's mask, in each plane, and reads the tree's
  value at reset as before. The word `CacheCounts` (+0x1c04 on the M1)
  reads that count in the fields of the data ways and of the tag ways at
  once, and drops a write. While the broadcast register holds its value
  under its mask, a write of a register of plane 0 goes to the same
  register of every plane, a locked plane's CTRR registers left out. A
  snapshot keeps the enables, and one from before restores the layout's
  value. 3 new tests on the made-up layout and on the M1's. The test of
  the cache status of card #2684 no longer expects a write of it to be
  dropped, and the test kernel of F1 (`s1_apple_macos.rs`), which writes
  that register, now reads the ways it wrote.
- **V3s** (`vmlab-hv-vmm/src/apple/macos_tree.rs`, mark TR): three rows
  on `/arm-io/pmgr`: `tunableh-board-id` is `/chosen` `board-id`, and
  `tunableh-major-rev` and `tunableh-minor-rev` are the high and the low
  four bits of the low byte of `/arm-io` `chip-revision`, 4 bytes each,
  as the fills leave those two. One new test on the made-up tree.
  `DESIGN.md` has the row, and H9 has the memory cache.
- **Not built** (D7): a register of the AIC at +0x0000 or +0x6000,
  `voltage-states1` (Q24), any register of the pages of `/arm-io/pmp`
  that the memory cache's kext reads (they read 0, and the kext goes on).

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on. a1 and the trace runs pm1, pm2 and ds1 to ds7: the release
build of `d66a4ccdd` and `8a901ac7f` (next, and the trace keys). b1:
`ad0ea30c4` (the enable). b2, pn1, pn2: `2167c5428` (the broadcast). b3:
`7c6b02033` (V3s). r1 and r2: `e037c3588`, the last code of the model.
The commits after it change texts, the formatting of two lines, and the
expectation of one test.

| Run | What | Result |
|---|---|---|
| a1 | 30 s, the logs of MC6p | as MC6p r1: no line unmasked, 4 writes of the watchdog |
| pm2 | the trace after the power manager's start line | F2 |
| ds2, ds4 to ds7 | the trace around the line of the memory cache's kext | F1, the table above |
| m1 | 25 s, every write of the lock block | the order of the broadcast and the enable. The enable written once, at 5.306 s |
| b1 | 40 s | the kext reads the counts of plane 1 and stays. No panic. 653 lines of the kernel's log to 39.571 s |
| b2 | to the panic | the panic of line 397 at 7.870 s of the kernel's log |
| pn2 | the trace at the caller of that panic | the name `tunableh-board-id`, looked up in 68 entries |
| b3 | to the panic | the panic of line 1261 at 7.509 s of the kernel's log |
| r1 | to the panic | F6 and F7. The start line of the power manager at 7.906 s, the line of the memory cache's kext at 8.303 s, the last line at 9.018 s, the trap at 9.067 s of host time. 488 lines |
| r2 | to the panic | the same panic. The last line at 7.706 s, the trap at 7.981 s of host time. 456 lines |

The trace slows the guest: the start line of the power manager comes
after about 64 s of host time with it, and after about 7 s without. The
order of the two drivers' starts differs between runs (in r1 the power
manager's driver starts first and waits 0.4 s for the kext).

## The next stop

- **What:** a panic. `ApplePMGR::initDriver`, line 1261,
  "voltage-states1 not found".
- **Where:** the power manager's driver, after the three properties of
  V3s, before its first access of a register.
- **The boot time of the kernel's log:** 9.018 s (r1), 7.706 s (r2).
- **The lines of the AIC that the kernel unmasks:** none.
- **vCPUs that run:** 1 of 8.
- **The watchdog:** written 5 times in the driver's start, not pinged.
  The stop is 0.9 s after the first write.

## The rows (HM4)

No new row of `M1_ROWS`. The parts:

| Part | Mark | What may show it wrong |
|---|---|---|
| The enable at +0x1c00 keeps the ways, the counts at +0x1c04 follow at once | TR: T2 for the registers and fields, one trace for the kext's use | a reading of a real M1 before and after the enable, or a kext that needs a delay |
| Under the broadcast a write of plane 0 goes to every plane | TR: one trace and the name of the tree's property | a kext that reads a plane word of plane 1 to 3 back and expects another value |
| A write of another plane under the broadcast stays in that plane | D | a trace with such a write |
| V3s: the three names on `/arm-io/pmgr` | TR: one trace | a tree of a real M1 after iBoot |
| V3s: 4 bytes each, the board of `/chosen`, the halves of `chip-revision` | D for the size and the halves, TR for the board | the same tree. A kext that reads more than 4 bytes |

## Risks

- **R1. The three properties of V3s are zeros today.** The restore
  image's tree holds zeros in `/chosen` `board-id` and in `/arm-io`
  `chip-revision`: iBoot fills them, and V3d keeps what the tree has. So
  the kernel chooses its register settings for board 0 and revision 0.
  What it then writes to the power manager is not known yet (Q25).
- **R2. "Invalid DSID group".** The memory cache's kext prints the line
  once, right after its 14 writes of the plane words, and goes on. Which
  of the words it means is not traced. The words are the reading of a
  real M1 (MC6l).
- **R3. The pages of `/arm-io/pmp`.** The kext reads about 1450 words
  there, and the model answers 0 for most of them. It goes on.
- **R4. The cache status of card #2684 changed.** A write of +0x1c00 is
  now kept. The lockdown of XNU reads it before any write, and that read
  is as before.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the last run the build under
`b2739/target` is removed and no `vmlab-hv` of the work folder runs. The
four files of the boot set (mode 0400, in a folder of mode 0700), the
runs with their traces and dumps, and the tools stay under
`/home/vmlab/src/stc/b2739`.

The tools are those of `b2738` and these new ones: `ring4.py` (as
`ring3.py`, and every digit and every date masked), `names.py` and
`win.py` (the names that a trace's loads hold, as described above),
`dev.py` (the device accesses of a trace by physical address, no value),
`who.py` and `props.py` (the nodes of the tree with a `reg` that holds
an address, or with a property of a name), `amcc.py` and `sumq.py` (the
model's own log lines of the memory controller, the AIC, the watchdog
and the vCPUs, bit numbers only), `caller.py` (the caller of a panic as
a place of the trace), and two additions to `mboot.py`: a search of a
text through the MMU that prints the place only, and one that prints
the name around a hit when it is a name.

What left helios: the places, counts, times and bit numbers above,
vmlab-hv's own log lines, names of nodes and properties of the tree
with sizes and the numbers of `reg`, names that the kernel reads
(properties, classes, bundle identifiers, the symbols of the `tunableh`
library), the first line of the two panics, and about 600 lines of the
kernel's own log with addresses masked and paths cut. Three slips, none
in a file of the repo: the first 330 of those lines were printed before
the tool masked dates, with every digit masked but the name of a month
left in 4 lines. One print of a panic's first line held the caller's
address of that run, a slid kernel address. One listing of the model's
own first-access lines was about 250 lines long where a count by page
was enough. No string of an Apple file other than the names above left
helios, and no identity or calibration value.

## Questions for the operator (MC6q)

- **Q24. `voltage-states1`.** iBoot writes it on `/arm-io/pmgr`, and the
  restore image's tree lacks it. The kext builds the names by number, so
  more than one table is likely asked for (*est.*).
  - O1. A trace card first: write a table of our own, marked D, of the
    form of the three that the tree has, learn from the trace which
    numbers the driver asks for, the size of each and how it reads them,
    and report before any value is chosen. Recommended: it costs one
    card and tells what the values must satisfy.
  - O2. Read the tables of the J293 Mac with m1n1 (`M1N1-SETUP.md`). They
    are calibration values of one chip, so MD10 keeps them out of a
    report, and a decision is needed on whether they may be constants of
    the model.
  - O3. Build the tables from the frequencies of T4's `t8103.dtsi` with
    voltages of our own. This needs the form of O1 first.
- **Q25. The board and the chip revision.** The file holds zeros in
  `/chosen` `board-id` and `/arm-io` `chip-revision` (R1).
  - O1. Leave them until a stop names them. Recommended only together
    with Q24 O1, whose trace will show what the settings library does
    with a board of 0.
  - O2. A row that writes the J274's board and a chip revision of a real
    M1 from a public text, if one gives them.
- **Q23** is answered by this card: the AIC needs nothing, the cause was
  the memory cache.
- **O2 of Q22** (who pings the watchdog) stays open (F8): it needs a boot
  past the power manager's start.
- **Q11** and **Q13** stay open as MC6f leaves them.

## Sources read (MC6q)

`MC6-REPORT.md` (MC6p) and `DESIGN.md` of this repo, `hv/docs/guest-trace.md`,
the code of the model (`aic.rs`, `amcc.rs`, `pmgr.rs`, `wdt.rs`,
`apple.rs`, `macos_tree.rs`, the trace of `vmlab-hv-tcg-aarch64`). T1 at
`91f1406b`: the pages "Apple Interrupt Controller (AIC)", "Symmetric
Multiprocessing (SMP)", "Watchdog Timer (WDT)" and "ADT". T2, m1n1
v1.9.9: `src/aic_regs.h`, `src/mcc.c`, and a search of the tree for
three names. T3, XNU `xnu-8796.141.3`:
`iokit/Kernel/arm/AppleARMSMP.cpp`,
`iokit/Kernel/PassthruInterruptController.cpp`,
`iokit/Kernel/IOPlatformExpert.cpp` (`lookUpInterruptController`) and
`iokit/Families/IOSystemManagement/IOWatchDogTimer.cpp`. The Asahi Linux
driver `irq-apple-aic.c` (T4) was not opened: T1 and T2 give the same
register list. One web search for the name `tunableh-board-id` was
refused by the model's safeguards and was not repeated, so no text
outside the design's list and the card's was read.

# MC6r: four tables of operating points on `/arm-io/pmgr` from public texts, and the next stop: the power manager's driver calls a function that the T8103 does not have (MC6q Q24)

The report of card #2744. Q24 was answered as a technical order: first a
trace, then a table of our own from public texts, with no value of a real
chip. Every *measured* fact is from helios on 2026-12-18, as the account
vmlab, by the checklist F5, in the work folder `b2744`, with the boot set
and the description of MC6 (copied on helios from `b2739/set`).

**The base.** MC6q (card #2739, pull request 2382) was not in `next` when
this card started. This card needs its fixes, so the branch merges its tip
`b49ce46a47` after `origin/next`. The assumption is that #2739 lands as it
is.

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
bit numbers, numbers of `reg` of the tree, names of properties and of
kernel classes, the first line of a panic with every address masked, and
values of our own made-up tables. No value that the guest writes is
named, and no value of an Apple file. No Apple binary was disassembled or
changed (MD2, MD3).

## The result in short

- **F1. The driver demands four tables, not one.** `ApplePMGR::initDriver`
  panics at line 1261 with "voltage-states<n> not found" for `1`, then
  `5`, then `8`, then `11`, each time the one before is there (runs e1,
  e2, e4, e5 on a scratch build). The file of the restore image has
  `voltage-states0` (24 bytes), `voltage-states2` (32) and
  `voltage-states9` (8) and none of the four.
- **F2. The form.** A table is a list of entries of two 32-bit words. The
  driver takes entries of a frequency in Hz and a voltage in mV, the form
  of T2's `struct perf_state`. For each table it reads the second word of
  the first entry and then the first word of every entry, 8 bytes apart:
  twice for the tables 1 and 5, once for 8 and 11. It reads no other
  second word before the next stop, and it stores nothing into a table.
  A table of 0 bytes ends in a kernel data abort.
- **F3. What the three tables of the file hold** (classes of the words
  only): every second word is 0, and the first words are 0 and numbers
  below 4 that rise. They are placeholders, with no frequency and no
  voltage: iBoot fills them too.
- **F4. The names it also asks for.** For 0, 1, 2, 5, 8 and 11 the driver
  makes the name `voltage-states<n>-sram`. The tree has none of them, and
  the driver goes on.
- **F5. The change: V3t.** The fills write the four tables where the tree
  lacks them (`macos_tree::VOLTAGE_STATES`). Tables 1 and 5 hold the 5 and
  the 15 operating points of the E and the P cluster of Linux's
  `t8103.dtsi` (mark E), with voltages of our own rule (mark D, the value
  of no chip). Tables 8 and 11 hold one entry of zeros each (mark D). See
  "The change" and "The rows".
- **F6. The driver gets past `initDriver`'s tables and reads the CPU
  cluster for the first time.** With V3t it reads the names
  `energy-counters` and `clocks`, makes the names `ECPU0` to `ECPU3` and
  `PCPU0` to `PCPU3`, reads two 32-bit words of `reg` 5 of `/arm-io/apcie`
  (+0x70 and +0x74 of that page, which lies at +0x3c000 of `reg` 1 of
  `/arm-io/pmgr`), and reads five 64-bit words of the E cluster's block,
  +0x70028 and then every 0x20 to +0x700a8. T2 (`src/cpufreq.c`) has the
  table of p-states of the T8103 at +0x70000 of a cluster with entries of
  0x20 bytes, so these are the second words of the p-states 1 to 5. From
  them it builds a property `DVFMStates` with five entries of `StateID`,
  `Frequency`, `Voltage` and `MaxDVMRWeight`.
- **F7. The next stop: a panic of the power manager's driver**, at 7.93 s
  (run m1) and 7.87 s (run m2) of the kernel's log, with no reset:
  `AppleT8103PMGR::getTunedDVMRWeightType(UInt32, UInt8)`, line 355,
  "ASSERT failed: 0". The function's first block calls `panic`: the block
  ring shows the caller's block, then one block of the function, which
  ends in the call. So on the T8103 this function is a stub that always
  asserts, and the real question is why the base class calls it.
- **F8. Where the call comes from.** The caller (the base class, blocks at
  `__TEXT_EXEC`+0x17bfe8c to +0x17bffcc) runs a loop. Each pass reads one
  64-bit word of the E cluster, walks it in 16 steps, and then decides.
  Pass 1 reads +0x206a8 and goes on. Pass 2 reads +0x206e0 and calls the
  stub. At the deciding block the registers of the two passes differ in
  one register only, which holds 1 in pass 1 and 2 in pass 2: the pass
  number. T2 names +0x206b8 of a cluster `CLUSTER_DVMR`
  (`proxyclient/experiments/cpu_pstates.py`), between the two. No listed
  text names +0x206a8 or +0x206e0.
- **F9. What does not change the stop** (scratch runs, each to the same
  panic): the two words +0x206a8 and +0x206e0 as zeros, all ones and ten
  other bit patterns, alone and together. The five p-state words as all
  ones. The two words of `reg` 5 of `/arm-io/apcie` as five patterns. The
  board 0x22 and the revisions 1.1, 1.0, 0.1 and 2.0 in the three
  properties of V3s. Table 1 with 1, 2, 3, 4 and 6 entries, with other
  frequencies, with other voltages and with voltages of 0. Table 5 with 3
  entries. So the pass number decides, and not a value that this card
  could change. Why a real M1 does not reach pass 2 is *not measured*
  (Q26).
- **F10. At the next stop:** the kernel has unmasked 0 lines of the AIC.
  vCPU 0 has run about 3.1 thousand million instructions (m1) and vCPUs 1
  to 7 none. The watchdog has 5 writes, all from its driver's start, the
  last 0.3 s (m1) and 0.1 s (m2) before the stop. The driver is no
  `IOPMGR` service yet, so O2 and O3 of Q22 stay as MC6q leaves them.

## The trace

**The method** is MC6q's: the load trigger of the guest trace on the
place of a text that the kernel reads, and the block trigger on the
caller of a panic. New here: a scratch build, kept on helios and never
committed, with three hooks read from the environment: properties written
into the filled tree, words of a CPU cluster's block that read a given
value while the block holds 0, and words of an address that no device
decodes. With them a table of made-up words, each one different, is put
on the node, and a tool finds the loads whose value is one of those words
(`vsread.py`, `vsuse.py`). It prints the table, the index of the word,
the size of the load and the block, which are all ours. A second tool
gives the registers at a trigger by class (zero, a number below 65, one
of our words, a kernel address, other) and names the registers that
differ between two triggers (`regs2.py`).

**The tables** (run u3: `read` on the third of four places of the text
"voltage-states" in `__PRELINK_TEXT`, `after=60000`, 230000 loads, 120000
stores). The names after the trigger, by block: `voltage-states0-sram`
(+420), `voltage-states1-sram` (+6817), `voltage-states2-sram` (+12329),
`voltage-states5-sram` (+15512), `voltage-states8-sram` (+23387),
`voltage-states11-sram` (+26777), then `energy-counters` (+29739),
`ECPU0` to `PCPU3` (+31623 to +38503) and `clocks` (+43598). The loads
inside our tables:

| Table | Blocks from the trigger | Loads of 4 bytes, by offset in the table |
|---|---|---|
| 1 (10 words) | +7527 to +7774 | 4, then 0, 8, 16, 24, 32, then 0, 8, 16, 24, 32 again |
| 5 (30 words) | +16236 on | 4, then 0 to 112 in steps of 8, twice |
| 8 (6 words) | +24109 to +24324 | 4, then 0, 8, 16 |
| 11 (6 words) | +27509 to +27736 | 4, then 0, 8, 16 |

No store into a table. No store or later load of the trace holds a plain
function of one of our frequencies (the word itself, divided by 1000 or
by 1000000) in more than a chance hit. So what the driver makes of a
frequency before the next stop is *not measured*.

**The stop** (runs t2 and t3: `at` on the caller of the panic,
`__TEXT_EXEC`+0x1828624 with a span of 0x80, 30000 loads, 3000 blocks).
The device loads before it, by the block less the trigger's:

| Blocks | Loads |
|---|---|
| -7626, -7609 | 4 bytes each at +0x70 and +0x74 of `reg` 5 of `/arm-io/apcie` |
| -6063 to -1020 | 8 bytes each at +0x70028, +0x70048, +0x70068, +0x70088 and +0x700a8 of the E cluster, about 1230 blocks apart, with the names `StateID`, `Frequency`, `Voltage` and `MaxDVMRWeight` between them |
| -726, -548 | the name `DVFMStates` |
| -425 | 8 bytes at +0x206a8 of the E cluster, then a path of general kernel code |
| -105 | 8 bytes at +0x206a8 again, then 16 passes of two blocks, then the deciding blocks, and the loop goes on |
| -38 | 8 bytes at +0x206e0, then the same 16 passes and the same deciding blocks, then the call |
| 0 | the block at `__TEXT_EXEC`+0x18285e4, which calls `panic` |

The deciding blocks load nothing: they work on registers. With both
words as all ones (run r7) four registers at the deciding block change
with the value (one holds 15, the largest of 16 fields of 4 bits), and
the pass register still holds 1 and then 2.

## What the public texts say

| Source | What it says |
|---|---|
| T2, m1n1 v1.9.9, `proxyclient/m1n1/adt.py` | `voltage-states*` of the power manager's node is a list of 32-bit integers. No value. |
| T2, `src/kboot_gpu.c` | An entry of the tree's operating points is `struct perf_state { u32 freq; u32 volt; }`: m1n1 divides the frequency by 1000000 for MHz and the voltage by 1000 for volts. It reads `perf-states` of the GPU's node, not a table of the power manager. |
| T4, Linux's `t8103.dtsi` (Asahi kernel) | `opp-table-0`, the E cluster: 600, 972, 1332, 1704 and 2064 MHz, levels 1 to 5. `opp-table-1`, the P cluster: 600, 828, 1056, 1284, 1500, 1728, 1956, 2184, 2388, 2592, 2772, 2988, 3096, 3144 and 3204 MHz, levels 1 to 15. A latency and a power for each. No voltage of a CPU point. The GPU's table has voltages. |
| T2, `proxyclient/experiments/cpu_pstates.py` | The same two lists of frequencies. `CLUSTER_PSTATE` at +0x20020 and `CLUSTER_DVMR` at +0x206b8 of a cluster's block, with bit 63 set for both clusters and bits 32 and 31 for the P cluster. |
| T2, `src/cpufreq.c` | The blocks of the two clusters of the T8103. The p-state table at +0x70000 with entries of 0x20 bytes, two 64-bit words each. Nothing at +0x206a8 or +0x206e0. |
| T4, `t8103.dtsi` and the tree | The page that the driver reads two words of is `reg` 5 of `/arm-io/apcie` and `reg` 2 of `/arm-io/atc-phy0` in the tree. The copy of the Linux tree on helios has no node for it. |

No listed text says which domain a table number names, what the tables 8
and 11 hold, or what a voltage of a CPU point is.

## The change

- **V3t** (`vmlab-hv-vmm/src/apple/macos_tree.rs`): four rows on
  `/arm-io/pmgr` and the constant `VOLTAGE_STATES`, with the sources and
  the marks in its text. A row writes its table only where the tree lacks
  it, so a tree that has one keeps it. The voltage is the rule
  `voltage_of_ours`: 500 mV and 1 mV for every 8 MHz. Two new tests on
  the made-up tree and on the tables themselves, and the test of the
  classes names V3t. `DESIGN.md` has the row.
- **Not built** (D7): the six `-sram` names (F4), any register of a CPU
  cluster beyond what the block already keeps, the page of `reg` 5 of
  `/arm-io/apcie`.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on. r0: the release build of `c6d943751` (next and MC6q). The runs
e, t, u, v, x, y, z, w, f, c, d and r5 to r9: the scratch build of the
same commit with the hooks. m1 and m2: the release build of `8d83c4441`,
the commit of V3t, with no hook.

| Run | What | Result |
|---|---|---|
| r0 | to the panic | the panic of MC6q F6, the last line at 6.873 s |
| e1, e2, e4, e5 | made-up tables added one by one | F1, then the panic of F7 |
| v1 to v4 | the load trigger on each of the four places of the text | places 3 and 4 match, places 1 and 2 are not read in 280 s |
| u3 | the trace after place 3 | F2, F4, the table of the loads |
| t2, t3 | the trace at the caller of the new panic | F6, F7, F8 |
| x1 to x7, z1 to z12, f1 to f5, w1 to w4, y1 to y4, d1, d2 | one input changed in each | F9 |
| r5 to r9, d3 | the registers at the deciding block, two or three triggers | F8, F9 |
| c1 to c4 | the tables of V3t as scratch properties, and three variants | c1 and zero voltages reach F7. Empty tables 8 and 11: a kernel data abort. No table 11: the panic of line 1261 |
| m1 | the real build, to the panic | F7. The start line of the power manager at 7.935 s, the last line at 7.935 s, the trap at 8.303 s of host time. 506 lines |
| m2 | the real build, to the panic | the same panic. The start line at 7.204 s, the last line at 7.870 s, the trap at 8.09 s of host time. 411 lines |

## The next stop

- **What:** a panic. `AppleT8103PMGR::getTunedDVMRWeightType(UInt32,
  UInt8)`, line 355, "ASSERT failed: 0".
- **Where:** the power manager's driver, after it built `DVFMStates` for
  the E cluster, in the second pass of a loop over words of that cluster
  (+0x206a8, then +0x206e0).
- **The boot time of the kernel's log:** 7.935 s (m1), 7.870 s (m2).
- **The lines of the AIC that the kernel unmasks:** none.
- **vCPUs that run:** 1 of 8.
- **The watchdog:** written 5 times in the driver's start, not pinged.

## The rows (HM4)

No new row of `M1_ROWS`. The parts of V3t:

| Part | Mark | What may show it wrong |
|---|---|---|
| The four names on `/arm-io/pmgr` | TR: four panics of one trace | a tree of a real M1 after iBoot |
| An entry is a frequency in Hz and a voltage in mV | E for the pair and the units (T2), TR for these properties | the same tree, or a consumer that divides the first word by another unit |
| The frequencies of the tables 1 and 5 | E: T4 and T2 | none known |
| Table 1 is the E cluster and table 5 the P cluster | D | the same tree: 5 entries in one and 15 in the other |
| The voltages | D, ours | a consumer that needs a real voltage (a power estimate, a limit) |
| The tables 8 and 11: one entry of zeros | D | the same tree, or a consumer that divides by a word of them |
| No `-sram` table | D7 | a stop that names one |

## Risks

- **R1. The tables 8 and 11 are zeros.** The driver reads their first
  words. What it does with a frequency of 0 after the next stop is not
  known.
- **R2. The voltages are not real.** A kext that estimates power or
  checks a voltage against a rail gets numbers of ours. The emulated CPU
  has no voltage, so nothing in the model depends on them.
- **R3. The p-state words of a cluster read 0.** The driver builds
  `DVFMStates` from them (F6), so its five entries hold zeros today. This
  may be what leads to F7, and F9 could not show it either way.
- **R4. The base.** The branch holds the commits of #2739. If that card
  changes in review, this branch needs the new tip.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the last run the builds under
`b2744/target` and the scratch copy `b2744/src` are removed and no
`vmlab-hv` of the work folder runs. The four files of the boot set (mode
0400, in a folder of mode 0700), the runs with their traces and dumps,
and the tools stay under `/home/vmlab/src/stc/b2744`.

The tools are those of `b2739` and these new ones: `vsform.py` (the form
of a table of the tree by classes of its words), `tabs.py` (the scratch
tables), `vsread.py` and `vsuse.py` (the loads of our made-up words),
`lastloads.py` (the last loads before a trigger by class), `regs2.py`
(the registers at a trigger by class), `pl.py` (the first line of a
panic, masked), and the three scratch hooks.

What left helios: the places, counts, times, offsets and classes above,
our own made-up values, names of properties and classes that the kernel
reads, the first line of the two panics with addresses masked, numbers
below 65 that a register holds at a trigger (a pass number, counts),
about 20 lines of the kernel's own log with every number masked, and
vmlab-hv's own log lines. Two slips, none in a file of the repo. The
tool `panic.py` of `b2739` was run once without a limit and printed the
whole panic text of run e1 into the session, 111 lines: the kernel's
version line with its build date, three identifiers of the boot, slid
kernel addresses, and the names and versions of the loaded kexts. After
it `pl.py` was used. The first run of `vsform.py` printed the classes of
24 properties and not only of the voltage tables: classes, no value. No
string of an Apple file other than these left helios, and no identity or
calibration value.

## Questions for the operator (MC6r)

- **Q26. Why the driver calls `getTunedDVMRWeightType` on the T8103.**
  The function always asserts there (F7), and no value this card could
  change avoids the call (F9).
  - O1. A trace card: follow the loop of F8 from its start. Find where
    its count of passes comes from (a property of the tree that iBoot
    fills, a word of the cluster, or the p-state words that read 0), with
    the block trigger on the loop's first block and the register tool.
    Recommended: it costs one card and stays inside the texts.
  - O2. A reading on the J293 Mac under MD10: the words +0x206a8, +0x206b8
    and +0x206e0 of both clusters and the second words of the p-states,
    as bit positions and field widths only, and which properties of
    `/arm-io/pmgr` iBoot adds or changes (names and sizes).
  - O3. Both: O1 first, O2 for what O1 cannot name.
- **Q27. The tables 8 and 11.** Their domain and content are not known
  (R1). The reading of O2 would give their sizes. Until a stop names
  them they stay one entry of zeros.
- **Q25** (the board and the chip revision) stays open: the board 0x22
  and four revisions change nothing at this stop (F9).
- **O2 and O3 of Q22** stay open as MC6q leaves them: the driver is no
  service yet.

## Sources read (MC6r)

`MC6-REPORT.md` (MC6q) and `DESIGN.md` of this repo, `hv/docs/guest-trace.md`,
the code of the model (`macos_tree.rs`, `regfile.rs`, `pmgr.rs`,
`apple.rs`, `virt.rs`). T2, m1n1 v1.9.9 (the copy on helios):
`proxyclient/m1n1/adt.py`, `src/kboot_gpu.c`, `src/cpufreq.c`,
`proxyclient/experiments/cpu_pstates.py`, `proxyclient/hv/trace_pmgr.py`,
and a search of the tree for the names of the tables and of DVMR. T4, the
Asahi kernel's `arch/arm64/boot/dts/apple/t8103.dtsi` (the copy on
helios, linux-asahi 7.3.4-2): the tables of operating points. No page of
T1 was opened: helios has no copy, and no web text was read. No text
outside the design's list and the card's was read.

# MC6s: the word that the power manager's driver searches is found, every CPU starts at the entry page, and the next stop is the lock check of the display's DARTs (MC6r Q26, Q27)

The report of card #2754, under the chain rule: fix each stop in the
branch, one commit with a test for each fix, and record the last stop.
Every *measured* fact is from helios on 2026-12-18, as the account vmlab,
by the checklist F5, in the work folder `b2754`, with the boot set and
the description of MC6 (copied on helios from `b2744/set`). The facts
"read on the J293" are from the MacBookPro17,1 of the operator over ssh,
under macOS, with `ioreg -p IODeviceTree` and `ioreg -l` as a plain user.

**The base.** MC6r (card #2744, pull request 2386) was not in `next` when
this card started, so the branch merges its tip `bb0cc44f2` after
`origin/next`. The assumption is that #2744 lands as it is.

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
bit and field numbers, names of properties and of kernel classes, the
first line of a panic with every address masked, and values of ours. No
voltage and no identity value of the J293 is here or in the code. No
Apple binary was disassembled or changed (MD2, MD3).

## The result in short

- **F1. Why the driver called the stub (Q26).** The function of F8 of
  MC6r does not walk a word in "passes of a loop". It searches for a
  number. Its caller gives it the E cluster and a number, 0 and then 1
  and so on. For a number that is not 0 it walks the 16 fields of 4 bits
  of the word at +0x206a8 of the cluster and returns at the first field
  that holds the number. When no field does, it walks the word at
  +0x206e0 the same way, and when that has none either it calls
  `getTunedDVMRWeightType`, which asserts on the T8103. MC6r tried words
  of zeros, of one field, and of 16 equal fields. None holds every number
  that the driver asks for. A word whose fields hold 0 to 6 passes, in
  either word, and one with 0 to 5 does not (runs sa, sb, sc). So the
  driver asks for the numbers up to 6.
- **F2. Fix 1.** The word at +0x206a8 of each cluster's block holds a
  field for every number at reset: field n holds n
  (`regfile::CPUFREQ_WEIGHTS_RESET`, mark D, a value of ours). The value
  of a real M1 is *not read*: macOS gives no access to the word. For the
  P cluster the driver walks four words (+0x206a8, +0x206b0, +0x206e0
  and one more) and has no stub behind them.
- **F3. Stop 2: the CPUs started at address 0.** With fix 1 the driver's
  start ends, and the kernel starts CPUs through the CPU start block
  from 9.6 s of its log. It writes no reset address first, the first
  word of each CPU's implementation registers held 0 for every CPU but
  the first, and so each started CPU ran at address 0. The log went
  quiet near 10 s, the watchdog was never pinged, and its reset came 60
  s after its start (run m1 of this card, the second boot's lines from
  67.7 s).
- **F4. Fix 2.** Under a kernel collection every CPU holds the page of
  the entry, locked, as its reset address (TR, and E: m1n1's hypervisor
  answers a guest's read of that word of every CPU so). Card #2755
  (MC6t) gives it to every CPU under m1n1 too, and the merged code is
  that card's.
- **F5. With both fixes** the kernel prints `cpu_start()` for all 8 CPUs
  and "online" for the 7 it started (first at 8.80 to 9.22 s), and
  unmasks 27 to 49 lines of the AIC before the next stop.
- **F6. The form of the four tables (Q27).** Read on the J293: the
  tables 1 and 5 hold a period (65 536 000 divided by the MHz) and a
  voltage, not a frequency in Hz. Table 8 has 12 entries of a frequency
  in Hz and a word of all ones. Table 11 has 3 entries of the number 1
  and a voltage. V3t now writes that form, with the frequencies of T4
  for the clusters, the 12 frequencies of table 8 as read, and voltages
  of our rule. The stop of MC6r did not depend on the form (runs x1, x2).
- **F7. The next stop, stop 3: a panic of the DART code of the kernel**,
  at 9.46 to 9.90 s of the kernel's log, with no reset: `t8020dart`
  (`dart-disp0` in runs m3 and m4, `dart-dispext0` in run m6), "Can't
  ignore lock validation", line 463. It needs a design (Q29).

## The stops

| Stop | What | Where | Kernel log time | AIC lines unmasked | vCPUs that ran | Watchdog | Fix |
|---|---|---|---|---|---|---|---|
| 1 | panic, `AppleT8103PMGR::getTunedDVMRWeightType`, line 355 | the power manager's driver, the search of F1 | 7.87 to 7.94 s (MC6r) | 0 | 1 of 8 | 5 writes, no ping | `3d37774db` |
| 2 | no panic: every started CPU runs at address 0, the log goes quiet near 10 s | the kernel's CPU start, after the driver became usable | reset 60 s after the watchdog's start | 0 | 5 of 8, none usefully | 5 writes, no ping, it bites | `bb5d3cb7c` |
| 3 | panic, `t8020dart`, "Can't ignore lock validation", line 463, for `dart-disp0` or `dart-dispext0` | the kernel's DART code, while the display's DARTs start | 9.46 s (m3), 9.64 s (m6), a trap at 9.90 s before the text was written (m5) | 27 (m3), 35 (m6), 49 (m5) | 8 of 8 | 5 writes in the start, then the panic path's writes; no ping seen in the 1.5 s between | none: Q29 |

**The questions of the card after each stop.** After fix 1: the driver's
start ends (the SMP code, which waits for the service `IOPMGR`, starts
CPUs), so it is the service. The secondary vCPUs start, at a wrong
address. No AIC line is unmasked. The watchdog is not pinged. After fix
2: all 8 vCPUs run kernel code, 27 to 49 AIC lines are unmasked, and the
boot stops 0.4 to 1.1 s later at stop 3, too early to say whether the
watchdog would be pinged.

## The trace

**The method** is MC6q's and MC6r's (the block trigger, the registers by
class, the scratch hooks of `b2744`), with three new tools: `blk.py`
(the blocks before a trigger with the place, the size and the class of
each load and store), `st.py` (the loads and stores of chosen cells) and
`eq.py` (whether a property of our filled tree equals bytes read on the
J293: equal, differs, or absent, and no value).

**Stop 1** (the runs r1 to r3 and the series sa, sb, sc on the scratch
build of `bb0cc44f2`). The function at `__TEXT_EXEC`+0x17bfe3c is
entered twice before the panic, from one loop of its caller at
+0x1493a5c, with the third argument 0 and then 1. With 0 it reads
+0x206a8 and returns at once. With 1 and a word of zeros it walks 16
fields (blocks +0x17bff88 and +0x17bff78), then reads +0x206e0 and walks
again, then calls the stub. With a word whose field 1 holds 1 it returns
after two blocks of the walk. The same code serves the P cluster
earlier, 10 calls of four words each, on another branch of a switch.
The series, one boot each, with the word at +0x206a8 of the E cluster
(the fields are named from bit 0):

| Word | Result |
|---|---|
| zeros; one field of 1, 2, 5, 6, 9 or 15; the field at bits 4 or 60; 16 fields of 1 | the panic of stop 1 |
| fields 0 to 2, 0 to 3, 0 to 4, 0 to 5 hold their own number, the rest 0 | the panic of stop 1 |
| fields 0 to 6 hold their own number | no panic |
| fields 0 to 7, and 0 to 15, hold their own number; the same with the fields 0 and 1 swapped | no panic |
| field n holds 15 less n | no panic |
| zeros, and +0x206e0 with field n holding 15 less n | no panic |

**Stop 2** (runs m1 and m2 on the release build of `3d37774db`).
vmlab-hv's own lines: "the CPU start block starts CPU n at 0x0" for five
CPUs, and a read of address 0. The kernel's lines: `cpu_start() cpu:`
for 0, 1, 2, 7, 3 and 5, and no "online".

**Stop 3** (runs t2 and t3 on the scratch build with a hook that keeps
the watchdog from resetting a slow trace run). The DART takes no
register access before the panic (run m4, with the new access log of the
DART at the level trace: 0 lines). The blocks before the panic copy ten
1-byte flags of the DART's object, three of them 1, into a second
record. The deciding blocks then load one flag that is 1, one that is 0,
and one cell of the kernel's constant data (`__DATA_CONST`+0x16df24, 4
bytes) that is 0, and panic. That cell takes one store in the whole
boot, of 0, from early code. So the check is made of the tree's
properties alone.

**What the J293 has on the display's DARTs that our tree lacks** (names
and sizes; `eq.py` gives `page-size`, `sids`, `vm-size`, `vm-base`,
`bypass`, `bypass-address`, `diag-config`, `dart-options` and `instance`
of `dart-disp0` as equal):

| Node | Properties that iBoot adds |
|---|---|
| `dart-disp0`, `dart-dispext0` | `pt-region-0`, `pt-region-4`, `l2-tt-0`, `l2-tt-4` (16 bytes each), `dart-id` (4), `dart-tunables-instance-0` (456), `smmu-tunables-instance-0` (24) |
| `dart-dcp`, `dart-dcpext` | `pt-region-0`, `l2-tt-0`, `dart-id` |
| other DARTs | `dart-id` only |
| `/defaults` | `pmap-io-ranges` is 3048 bytes there and 2376 in our tree |

**Scratch runs with the two properties** (x5 to x8, never committed):
`pt-region-<n>` as the start and the end of the two tables that the boot
stage writes for a stream, and `l2-tt-<n>` as that start and a count.
With them on `dart-disp0` the panic of stop 3 is gone and another stop
follows, a different one in each run: a kernel data abort at 10.07 s
with 48 AIC lines unmasked (x6), "pmap_validate_iommu_regs: iommu
register address does not correspond to I/O memory" at 8.86 s (x7), a
kernel data abort at 9.89 s (x8), and with the properties on `dart-dcp`
too a "REQUIRE failed" of `IODART.cpp`, line 502, for `dart-dcp` (x5).
So the properties are read and they change the path, and the values of
these runs are not yet right.

## What the public texts say

| Source | What it says |
|---|---|
| T2, m1n1 v1.9.9, `proxyclient/m1n1/hv/__init__.py` | For a guest, a read of the first word of each CPU's `cpu-impl-reg` answers the page of the entry with bit 0, and a guest's secondary CPU starts at the page of the entry. Where the registers are unlocked it writes that page into the word of every CPU that does not run. |
| T2, `proxyclient/experiments/cpu_pstates.py`, `src/cpufreq.c` | `CLUSTER_DVMR` at +0x206b8. Nothing at +0x206a8, +0x206b0 or +0x206e0. |
| T2, `src/dart.c` (`dart_setup_pt_region`), `src/dcp.c` | `pt-region-<n>` of a DART's node is two 64-bit words, the start and the end of a region of at most 64 tables of 16K that iBoot keeps for stream n. The first table "may or may not" be the first-level table. m1n1 makes sure that the two second-level tables from the DART's `vm-base` on exist in the region and writes `l2-tt-<n>` as the region's start and the number 2. It does this for the stream of the DCP in `dart-dcp` and for stream 0 of `dart-disp0`. |
| T2, `src/dart.c`, `src/kboot.c` | Bit 15 of the configuration register locks a DART. m1n1 locks `dart-disp0` itself before Linux, because iBoot does not. |

No listed text describes `dart-id`, the two tunables, the flags that the
panic of stop 3 reads, or `pmap-io-ranges`.

## The change

- **Fix 1** (`vmlab-hv-devices/src/apple/regfile.rs`): `CPUFREQ_WEIGHTS`
  and `CPUFREQ_WEIGHTS_RESET`. The word is set when the block is made and
  at a reset, keeps what is written, and a snapshot carries it. Test:
  `the_word_of_the_weights_holds_every_number_a_field_can_at_reset`.
- **Fix 2** (`vmlab-hv-vmm/src/apple.rs`): every CPU holds the reset
  address under a kernel collection. Test:
  `every_cpu_holds_the_reset_address_and_a_started_cpu_runs_from_it`
  (`kernel_collection/tests.rs`). **After the merge of `next`:** card
  #2755 (MC6t) landed the same fix for every boot kind, m1n1 too, and
  the merged code is that card's. This card's `rvbar_cpus` is gone, and
  its test stays.
- **V3t** (`vmlab-hv-vmm/src/apple/macos_tree.rs`): `VoltageForm`, the
  tables in the form of F6. The two tests of V3t follow.
- **A debug aid** (`vmlab-hv-devices/src/apple/dart.rs`): each register
  access of a DART at the log level trace, as the SPMI controllers and
  the watchdog have.
- `DESIGN.md`: the rows V3t and H4.
- **Not built** (D7): the `-sram` tables, the three other words of the P
  cluster, anything for stop 3.

## The runs

Each run is one boot of the description of MC6 with 8 CPUs and the stop
mode on.

| Run | Build | What | Result |
|---|---|---|---|
| x1, x2 | scratch of `bb0cc44f2` | the tables in the J293's form, then with the two `-sram` tables | the panic of stop 1 |
| r1 | scratch | the registers at the entries of the function | two entries, the argument 0 and then 1 |
| r2 | scratch | the registers at the end of each walk | 40 walks of the P cluster first, four words each |
| x3 | scratch | both words with 16 different fields | no panic, the kernel's log to 59.7 s |
| sa1 to sa13, sb1 to sb12, sc1 to sc4 | scratch | one word in each | the table of stop 1 |
| r3 | scratch | the caller's loop with a word that passes | the short walk |
| m1, m2 | release of `3d37774db` | 120 s and 62 s | stop 2 |
| m3 | release of `bb5d3cb7c` | to the panic | stop 3, `dart-disp0`, 9.46 s |
| m4 | release of `3c3d34439` | the DART's access log | stop 3, 0 accesses |
| t1 | release | the trace at the caller of stop 3 | the watchdog bit before the stop (a trace run is slow) |
| t2, t3 | scratch with the watchdog hook | the same, then with the stores | the flags and the cell of stop 3 |
| x5 to x8 | scratch | `pt-region` and `l2-tt` | four other stops |
| m5, m6 | release of `81a90495f` | to the panic | stop 3: a trap at 9.90 s (m5), `dart-dispext0` at 9.64 s (m6) |

## The next stop

- **What:** a panic. `t8020dart` (`dart-disp0` or `dart-dispext0`),
  "Can't ignore lock validation", line 463.
- **Where:** the kernel's DART code, from the properties of the DART's
  node, before any register of the DART is read.
- **The boot time of the kernel's log:** 9.46 s (m3), 9.64 s (m6).
- **The lines of the AIC that the kernel unmasks:** 27 (m3), 35 (m6).
- **vCPUs that run:** 8 of 8. The kernel reports 7 started CPUs online.
- **The watchdog:** 5 writes in its driver's start, then the writes of
  the panic path. No ping in between.
- **`IOPMGR`:** the power manager's driver is the service.

## The rows (HM4)

No new row of `M1_ROWS`.

| Part | Mark | What may show it wrong |
|---|---|---|
| The word at +0x206a8 of a cluster holds field n = n at reset | D, ours | a reading of the word on the J293 by m1n1 |
| The same word in the P cluster | D | the same reading; the driver takes zeros there too |
| Every CPU's reset address is the page of the entry, locked, under a kernel collection | TR, E (T2) | a kernel that writes the word itself, or one that expects another page |
| The form and the counts of the tables 1, 5, 8 and 11 | read on the J293 | a tree of a J274 after iBoot |
| The 12 frequencies of table 8 | read on the J293 | the same tree |
| The voltages of the tables 1, 5 and 11 | D, ours | a consumer that needs a real voltage |

## Risks

- **R1. The word of the weights is a value of ours.** The driver maps
  each number to the place of its field, so a real M1 may give other
  places than ours. What it then writes with them is not traced.
- **R2. The P cluster finds its numbers now.** Before this card it found
  none and went on. Both paths end without a stop here.
- **R3. Stop 3 moves with the timing.** With 8 CPUs the order of the
  kexts' starts differs between runs, and so does the DART that panics
  first.
- **R4. The base.** The branch holds the commits of #2744.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the last run the builds under
`b2754/target` and the scratch copy `b2754/src` are removed and no
`vmlab-hv` of the work folder runs. The four files of the boot set (mode
0400, in a folder of mode 0700), the runs and the tools stay under
`/home/vmlab/src/stc/b2754`.

What left helios: the places, counts, times, offsets and classes above,
values of ours, names of properties and classes, first lines of panics
with addresses masked, numbers below 4096 that a register or a loaded
cell holds, vmlab-hv's own log lines, and kernel log lines with numbers
masked. What left the J293: names and sizes of the properties of
`/arm-io/pmgr` and of the DART nodes, the words of the tables
`voltage-states*` and of 12 small properties of `/arm-io/pmgr`, and the
words of 12 properties of `dart-disp0` (addresses of its page tables,
masks, no identity value). Of these only the form, the counts and the
frequencies of the tables are in the repo.

Four slips of the output rule, none in a file of the repo. `ring3.py`
printed one kernel line with a component's version and build date and
one with a kext's compile date (the tool masks hex numbers and paths,
not dates). `pl.py` printed the first line of the panic of run x5 with
its build path, with the build root's id partly masked. `klast.py`
printed about 25 kernel lines of run x3 with numbers masked, more than
needed. After the first two, the lines with a version, a build or a
compile date were filtered out, and paths were cut with a second filter.
The tools `ring3.py` and `pl.py` need a filter for dates and for paths
of every root before their next use.

## Questions for the operator (MC6s)

- **Q29. The display's DARTs under the kernel's lock check (stop 3).**
  The fix is larger than one value: iBoot hands the display's four
  DARTs over with page tables in a region that it names in the tree, and
  the kernel checks them.
  - O1. A design card, then a build card. The design names what the
    boot stage must leave for each of the four DARTs: `pt-region-<n>`
    and `l2-tt-<n>` for the streams it translates, the layout of the
    tables in the display memory of card Z24 (a first-level table and
    the two second-level tables from `vm-base` on, which changes the
    layout that the m1n1 path shares), `dart-id`, and the entries of
    `/defaults` `pmap-io-ranges` that the J293 has and our tree lacks.
    It reads T2's `src/dart.c` and the J293's tree. Recommended.
  - O2. Go on in a chain card with scratch runs until the properties
    pass, and write down what worked. Faster if two properties are
    enough, and four scratch runs here say that they are not.
- **Q30. The word of the weights on a real M1.** A reading of +0x206a8,
  +0x206b0 and +0x206e0 of both clusters on the J293 by m1n1 (the proxy
  of `M1N1-SETUP.md`) would replace the value of ours. Not urgent: the
  driver takes ours.
- **Q25** (the board and the chip revision) stays open.

## Sources read (MC6s)

`MC6-REPORT.md` (MC6q, MC6r) and `DESIGN.md` of this repo,
`hv/docs/guest-trace.md`, the code of the model (`regfile.rs`,
`dart.rs`, `wdt.rs`, `apple.rs`, `macos_tree.rs`,
`kernel_collection.rs`). T2, m1n1 v1.9.9 (the copy on helios):
`proxyclient/experiments/cpu_pstates.py`, `src/cpufreq.c`,
`proxyclient/m1n1/hv/__init__.py`, `src/dart.c`, `src/dcp.c`,
`src/kboot.c`, and a search of the tree for the names of the DART
properties. The J293 over ssh: `ioreg -p IODeviceTree` of `/arm-io/pmgr`
and of the DART nodes, `ioreg -l` for the power manager's object (it has
no `DVFMStates` under macOS 26.6). No page of T1 or T3 was opened, and
no text outside the design's list and the card's.

# MC6t: the PMU answers on SPMI with the RTC at the registers the tree names, the CPU blocks are where a real M1 has them, and every CPU has its reset address. Ready for when the kernel reaches them (beside #2754)

The report of card #2755. The operator ordered a second card beside #2754
(the chain of the power manager's driver) on the two next known blockers:
the RTC that does not show up (MC6l F7, MC6p F2 and F3) and the vCPUs 1 to
7 that never run (MC6l F8, MC6q F3). The kernel reaches neither today: it
stops in the power manager's driver first. So this card has no trace of
the kernel at the two places. It compares the model with the public texts
and with a reading of the J293's device tree, fixes what differs, and
tests on made-up commands and made-up code.

Every *measured* fact is from 2026-12-18. The readings of the J293 are
from the Mac `m1` over ssh, with `ioreg -p IODeviceTree` as a user, no
root: names of nodes and properties, `reg` numbers, register numbers and
sizes. The boot is from helios, as the account vmlab, by the checklist
F5, in the work folder `b2755`, with the boot set and the description of
MC6 (copied on helios from `b2744/set`).

By V6 and MD10 this section holds names, offsets, sizes, counts, times,
register numbers and numbers of `reg` of the tree. No serial number, no
identity or calibration value, no value that the guest writes. No Apple
binary was disassembled or changed (MD2, MD3).

## The result in short

- **F1. The PMU is slave 0xf of `nub-spmi`, and the tree names its RTC
  registers.** The node `/arm-io/nub-spmi/spmi-pmu` (`pmu,spmi`,
  `pmu,sera`, `is-primary`) has `reg` slave 0xf, which is the slave of
  Linux's `pmic@f` and of the model's PMIC. Its `info-` properties give
  the RTC: the counter, the alarm, the alarm's control with its enable
  bit, the event, the interrupt mask and the clock offset (the table
  below). The offset is where Linux has its cell `rtc_offset`, 6 bytes.
- **F2. No public text describes the RTC's registers on the bus.** Linux
  reads the counter through the SMC (the key `CLKM`, 48 bits at 32768 Hz)
  and only the offset from the PMIC. m1n1 uses one register of the PMU,
  the error counts at +2 of `info-leg_scrpad`. The Asahi documentation
  has no page of the PMU. So the places are the tree's, read on the J293,
  and what the registers do is mark D.
- **F3. The model before this card gave the kernel no clock on SPMI.** A
  read of the counter's registers gave 0: the PMIC kept bytes and the
  counter existed for the SMC only. Now the 6 registers at `info-rtc`
  count at 65536 Hz, twice the rate of `CLKM` (card #3109).
- **F4. The start of a CPU: the order and the offsets already matched
  m1n1.** `smp_start_cpu` writes the reset address into the first word of
  the CPU's implementation registers (64 bits), then bit `4 * cluster +
  core` into the system word at +0x4 of the CPU start block (`pmgr` reg 0
  +0x54000), then bit `core` into the cluster's start word at +0x8 + 4 *
  cluster. The model had all three. Two things differed, F5 and F6.
- **F5. The CPU blocks were at addresses of our own.** The model had the
  cores of a cluster 0x1_0000 apart, 0x1000 each, and wrote that into the
  tree it makes for m1n1. On the J293 `cpu-impl-reg` has the cores
  0x10_0000 apart, 0x1_0000 each. The kernel of macOS takes the property
  from the user's tree, so its accesses for the CPUs 1 to 3 and 5 to 7
  would have gone to no device: the reset address would have read 0.
  Fixed: the blocks are where the J293 has them.
- **F6. Only the first CPU had a reset address.** The open source of the
  kernel writes none: it says that iBoot computes the reset vector from
  the entry point as its page (T3, `osfmk/arm64/start.s`). m1n1 expects
  the same of a chip whose registers are locked, and writes the address
  itself on the M1. The model gave the page of the entry to the first CPU
  only, so a CPU that the kernel starts with the start words alone would
  have run from address 0. Fixed: the boot stage and a reset give it to
  every CPU.
- **F7. The boot shows no new earlier stop.** See "The runs".

## The readings on the J293

Values of ours, read on the J293 (`ioreg -p IODeviceTree`, 2026-12-18).

`/arm-io/nub-spmi`: `reg` 0 `0x3d0d9300` (0x100), `reg` 1 `0x3d0d8e00`
(0x100), `reg` 2 `0x3d0d8400` (0x78), as MC6p has them from the file of
the restore image. Two children, both `reg` slave 0xf: `spmi-pmu` and
`btm`.

`/arm-io/nub-spmi/spmi-pmu`, 82 properties. The ones that name a
register:

| Property | Register | Size | The model |
|---|---|---|---|
| `info-rtc_alarm_ctrl` | 0xd000 | | `pmic::RTC_ALARM_CTRL`, kept |
| `info-rtc_alarm_ctrl_en_mask` | bit 6 (0x40) | | `pmic::RTC_ALARM_ENABLE` |
| `info-pm_setting` | 0xd001 | | the Linux cell `pm_setting`, kept |
| `info-rtc` | 0xd002 | | `pmic::RTC_COUNTER`: the counter, 6 registers |
| `info-rtc_alarm_offset` | 0xd008 | | `pmic::RTC_ALARM`, 4 registers, kept |
| `info-rtc_alarm_event` | 0xd00c | | `pmic::RTC_ALARM_EVENT`, kept |
| `info-rtc_irq_mask_offset` | 0xd00e | | `pmic::RTC_IRQ_MASK`, kept |
| `info-rtc_alarm_mask`, `info-rtc_alarm_monitor_mask` | bit 0 each | | no model: bits of the event and of the mask, by their names |
| `info-clock_offset` | 0xd100 | 6 | the Linux cell `rtc_offset`, kept |
| `info-rtc_scrpad` | 0xd100 | | the same place |
| `info-leg_scrpad` | 0x9f00 | | `pmic::LEG_SCRPAD`: the Linux cells of the boot stage are at +1, +2, +3 and +0xf |
| `info-scrpad` | 0xa000 | 0x1000 | `pmic::SCRPAD`, kept |
| `info-scrpad_socd` | 0xab00 | 0x400 | the Linux cell `socd` |
| `info-fault_shadow` | 0xa47b | 0x10 | inside `info-scrpad`. Linux's `t8103.dtsi` has its cell at 0xa67b |
| `info-fault_log` | 0xd200 | 4 | `pmic::FAULT_LOG`, kept |

The other properties: 29 `info-fault_name-<n>` (names of faults), 16
`ptmu-region-<n>-data`, `info-id`, `info-has_slpsmc`, `info-has_phra`,
`has-fw`, `upo-shutdown-delay`, the two `function-` properties of MC6p,
and the interrupt properties. Their values were not read, except the
fault names, which the first listing printed (29 short names of fault
kinds, in no file of the repo).

`/cpus`: the children `cpu0` to `cpu7`. Read of `cpu0`, `cpu1` and `cpu4`:

| Property | `cpu0` | `cpu1` | `cpu4` |
|---|---|---|---|
| `reg` | 0x0 | 0x1 | 0x100 |
| `cpu-id` | 0 | 1 | 4 |
| `cluster-id`, `cluster-type` | 0, E | 0, E | 1, P |
| `state` | running | waiting | waiting |
| `cpu-impl-reg` | `0x2_1005_0000`, 0x1_0000 | `0x2_1015_0000`, 0x1_0000 | `0x2_1105_0000`, 0x1_0000 |
| `coresight-reg` | `0x2_1001_0000`, 0x4_0000 | `0x2_1011_0000`, 0x4_0000 | `0x2_1101_0000`, 0x4_0000 |
| `cpu-uttdbg-reg` | `0x2_1004_0000`, 0x1_0000 | `0x2_1014_0000`, 0x1_0000 | `0x2_1104_0000`, 0x1_0000 |
| `cpm-impl-reg` (of the cluster) | `0x2_10e4_0000`, 0x1_0000 | the same | `0x2_11e4_0000`, 0x1_0000 |
| `acc-impl-reg` (of the cluster) | `0x2_10f0_0000`, 0x5_0000 | the same | `0x2_11f0_0000`, 0x5_0000 |
| `function-enable_core` | `/arm-io/pmgr`, `Core`, bit 0 | `/arm-io/pmgr`, `Core`, bit 1 | `/arm-io/pmgr`, `Core`, bit 4 |
| `function-cpu_idle` | `/arm-io/pmgr`, `cpuI` | the same | the same |

The third cell of `function-enable_core` is the bit `4 * cluster + core`,
which is what m1n1 writes into the system word of the CPU start block.
`reg` 0 of `/arm-io/pmgr` on the J293 is `0x2_3b70_0000` with the size
0x8_c000, so the CPU start block at +0x54000 is inside it.

## What the public texts say

| Text | What it gives |
|---|---|
| T4, the Asahi fork of Linux at `asahi-7.3.4-2`, the node `pmic@f` of `arch/arm64/boot/dts/apple/t8103.dtsi` | The PMIC at slave 0xf of `spmi@23d0d9300`, `apple,sera-pmic` and `apple,spmi-nvmem`, and its cells: the boot stage (0x9f01), the boot error and panic counts (0x9f02), the boot error stage (0x9f03), the shutdown flag (0x9f0f bit 3), the fault shadow (0xa67b, 0x10), `socd` (0xab00, 0x400), `pm_setting` (0xd001), `rtc_offset` (0xd100, 6). The node `rtc` (`apple,smc-rtc`) under the SMC takes the cell `rtc_offset`. |
| T4, `drivers/rtc/rtc-macsmc.c` | The counter is the SMC's key `CLKM`: 6 bytes, 48 bits, 32768 Hz. The time is the sum of the counter and the offset, sign-extended from 48 bits and shifted right by 15. A set of the clock writes the offset. No alarm in this driver. The model uses 65536 Hz for the separate PMU bus counter (card #3109). |
| T4, `drivers/nvmem/apple-spmi-nvmem.c`, the binding `apple,spmi-nvmem.yaml` | The registers of the PMIC are bytes at 16-bit addresses, read and written by the extended long forms of SPMI. |
| T4, `drivers/power/reset/macsmc-reboot.c` | The meaning of the boot stage and of the shutdown flag (in the model since phase asahi). |
| T2, m1n1 v1.9.9, `proxyclient/m1n1/hw/pmu.py` | The primary PMU is the child of an SPMI node with `pmu,spmi` and `is-primary`. Its slave is `reg` 0. The error counts are the register at +2 of `info-leg_scrpad`. Nothing of the RTC. |
| T2, `src/smp.c` | The start of a CPU (F4). The chip decides the offset of the CPU start block, 0x54000 for the T8103. The block of a CPU is `cpu-impl-reg` of its node. Its fields of `reg`: the core in bits 7:0, the cluster in 10:8, the die in 14:11. Bits 47:12 of the first word are the reset address and bit 0 the lock. A stop writes bit `4 * cluster + core` into the word at +0x0, and then the low byte of the word at +0x100 of the CPU's block reads 0. |
| T3, the XNU source of macOS 13.5, `osfmk/arm64/start.s` | The reset vector is the page of the kernel's entry, and iBoot computes it from the entry point alone. A started CPU finds its own data there by its affinity. |
| T3, `osfmk/arm64/machine_routines.c`, `osfmk/arm/cpu_common.c` | The kernel reads `cpu-impl-reg`, `coresight-reg` and `cpu-uttdbg-reg` of each CPU's node and `acc-impl-reg` and `cpm-impl-reg` of each cluster, and maps them. After it asked a CPU to stop it reads a state field of a status register in the CPU's block until it is 0. The start itself is a call of the platform expert, whose code is not open. |
| T1, the Asahi documentation at `91f1406b` | No page of the PMU or of the RTC, and none of the CPU start beside what m1n1 does. |
| Linux, `arch/arm64/kernel/smp_spin_table.c` | Linux on the M1 does not start a CPU by the registers: m1n1 starts each one and leaves it in a spin table. So T4 has no second text of the start. |

## The change

- **The PMU's RTC** (`vmlab-hv-devices/src/apple/pmic.rs`, mark D on the
  places' behaviour, the places themselves read on the J293):
  - The 6 registers from 0xd002 read the RTC counter, the lowest byte
    first. The counter measures host time since the model's epoch at
    65536 Hz. The SMC's `CLKM` and the 6 bytes of the offset at 0xd100
    use units of 1/32768 s. A read of the
    first register takes the counter. A read of one of the other five
    gives a byte of the value last taken, so a driver that reads from the
    lowest register on, in one command or in six, gets one value.
  - A write of the counter is acknowledged, dropped and logged. A guest
    sets its clock by the offset, which is kept, also across a reset and a
    snapshot.
  - The PMU compares the enabled alarm with whole seconds of the RTC
    counter. When the alarm fires, it sets the event bit in the control
    register. An unmasked alarm can wake a sleeping machine (#3105).
    If the machine is awake at the alarm time, the alarm can still wake
    it if it goes to sleep within two seconds. After that grace period,
    the awake machine sets the event bit and retires the alarm (#3118).
  - A register that no text and no property of the tree names reads 0 and
    drops a write, as a register of the controller with no model does. The
    slave acknowledges, and a read has its parity bits. The first read and
    the first write of each such register are logged, up to 64 lines.
    Before, every register kept what was written. The 32 registers of the
    bus's basic forms still do.
  - The areas that keep their bytes: 0x9f00 to 0x9f0f, 0xa000 to 0xafff,
    0xd000 to 0xd00c without the counter, 0xd00e, 0xd100 to 0xd105, 0xd200
    to 0xd203.
- **The controller** (`spmi.rs`): a command reaches the PMIC through
  `Pmic::bus_read` and `Pmic::bus_write`. Nothing else changed.
- **The CPU blocks** (`vmlab-hv-vmm/src/apple.rs`, `map::CPU_IMPL_STRIDE`
  and `map::CPU_IMPL_SIZE`): 0x10_0000 apart and 0x1_0000 each, read on
  the J293. The tree that vmlab-hv writes for m1n1 names the same
  addresses, so m1n1 finds them as before.
- **The reset address**: the boot stage and a reset write the page of the
  entry with the lock bit into the first word of every CPU's block. The
  word still keeps a write whatever the lock bit says (mark D), which
  m1n1 needs on the M1.
- **Not changed:** `pmgr.rs` and the rows of `macos_tree.rs`, which are
  #2754's. The CPU start block already matched m1n1.

## The tests

On made-up commands and made-up code, no Apple file.

| Test | What it shows |
|---|---|
| `spmi::tests::the_pmu_gives_the_rtc_counter_and_keeps_the_offset_on_made_up_commands` | An extended read of the 6 registers of the counter and of the offset gives the time of the clock. Six reads of one byte give the same bytes. A write of the offset is kept and moves the time. A write of the counter is acknowledged and changes nothing. |
| `spmi::tests::the_pmu_keeps_the_alarm_registers_and_answers_zero_where_no_text_describes_one` | The alarm's registers keep a write, the event reads 0. A register with no description is acknowledged, reads 0 with a parity bit for each byte and drops a write. No line of the bus triggers. |
| `pmic::tests::the_counter_registers_read_the_rtc_counter_and_drop_a_write` | The counter's bytes and the offset give the clock's second, and the counter goes on with the host. |
| `pmic::tests::the_bytes_of_the_counter_read_one_after_the_other_are_of_one_value` | Six reads while the clock moves give the bytes of one value, and a read of the first register takes a new one. |
| `pmic::tests::the_alarm_registers_and_the_offset_keep_what_the_bus_writes` | The alarm and the offset, across a reset and a snapshot. |
| `pmic::tests::a_register_with_no_description_reads_zero_and_drops_a_write` | Eight registers outside the areas and nine inside them, a read across the end of an area, and more registers than the log's limit. |
| `apple::tests::p2_z22::made_up_code_starts_cpu_1_as_m1n1_does_and_it_runs_from_the_address_given` | Code of our own on the first CPU does m1n1's three writes in m1n1's order. The machine starts CPU 1 at its next poll at the address given, at EL2, and CPU 1 runs its own code there: it writes its `MPIDR_EL1` into a flag in RAM, as m1n1's started CPU sets its flag, and reaches its `WFI`. |
| `apple::tests::every_cpu_has_its_block_where_the_j293_names_it_with_the_entry_page_as_reset_address` | The 8 blocks at the J293's addresses, each with the page of the entry and the lock bit, each 0x1_0000 long. A CPU started by the two start words alone, with no write of the reset address, is at the page of the entry. A reset gives the address again. |

The older test of the start block now expects the reset address in a
started CPU's block after a reset, not 0.

## What is ready for when the kernel reaches them

- **The RTC.** A driver reads the counter at `info-rtc` and the offset at
  `info-clock_offset` by SPMI commands to slave 0xf of `nub-spmi`. To get
  host time in seconds with the initial offset, it divides the counter
  by 65536 and the offset by 32768 before adding them. The PMU keeps
  writes to the offset.
  The controller's AIC line and its notify line work since MC6p.
- **The start of a CPU.** A guest that starts a CPU by the two words of
  the CPU start block gets it at the reset address of its block, which
  is the page of the kernel's entry unless the guest wrote another. The
  blocks are where the user's tree names them.

What is not known until a trace of the kernel shows it:

| Part | Mark | What may show it wrong |
|---|---|---|
| The 6 registers at `info-rtc` give a 48-bit counter at 65536 Hz, the lowest byte first | D for byte order. Card #3109 established the bus rate | the kernel's clock is wrong if the byte order is reversed |
| A read of the first register latches the counter | D | a driver that reads the highest byte first gets bytes of two values |
| A write of the counter is dropped | D | a driver that sets the clock by the counter reads the old time back |
| The alarm compares whole seconds of the counter and can wake the machine when unmasked | D (#3105, #3118) | a driver that expects an interrupt while the machine is awake |
| The 16 registers from `info-leg_scrpad` on | D: the tree gives no size | a logged access of 0x9f10 or above |
| A register with no description reads 0 and drops a write | D | a logged access followed by a stop |
| `btm`, the second child at slave 0xf, has no register of its own | D: no text | a logged access by its driver |
| The kernel starts a CPU by the two start words, through `function-enable_core` of `/arm-io/pmgr` | D: the third cell of the property is m1n1's bit of the system word, the code is not open | a CPU that never starts, with no write of a start word in the log |
| Every CPU's reset address is the page of the entry, with the lock bit | E for the address (T3), D for the lock bit of a waiting CPU | a reading of the 8 words on the J293 right after iBoot (`M1N1-SETUP.md`) |
| The word at +0x100 of a CPU's block reads 0, also while the CPU runs | D: T2 and T3 say that 0 is "off" | a guest that waits for a running state there |
| `coresight-reg`, `cpu-uttdbg-reg`, `acc-impl-reg` and `cpm-impl-reg` have no device | `asahi:T3`: they read 0 and drop a write | a stop after a logged first access of their pages |

## Risks

- **R1. The original model assumed the RTC registers matched the SMC
  counter.** Card #3109 corrected the bus rate. The table above lists
  the remaining assumptions.
- **R2. A PMIC register outside the described areas no longer keeps a
  write.** Linux uses its cells only, which are all inside. A snapshot
  from before this card that holds such a register restores, and the
  register reads 0 on the bus.
- **R3. The CPU blocks moved.** A snapshot of an Apple machine from
  before this card restores each block by its name, at the new address.
  A guest that kept the old addresses from the tree it read before the
  snapshot would miss them: m1n1 and Linux use them at the start of a CPU
  only.
- **R4. `apple.rs` is a shared file with #2754.** The change there is
  two constants with their comment, the two places that write the reset
  address, and the module's text.

## The runs

One boot of the description of MC6 with 8 CPUs and the stop mode on, on
the release build of `78af5a408` (the code of this card), in `b2755`.

| Run | What | Result |
|---|---|---|
| t1 | the real build, to the panic | The panic of MC6r's next stop: `AppleT8103PMGR::getTunedDVMRWeightType`, line 355. The last line of the kernel's log at 7.827 s, 509 lines (MC6r: 7.935 s and 7.870 s, 506 and 411 lines). The trap at 8.2 s of host time. vCPU 1 to 7 at 0 instructions. No line of the AIC unmasked. The watchdog written 5 times |

So no stop is earlier than on `next`. The kernel sends no SPMI command
and writes no start word before the panic, as before.

Two tests of the seam S1 with the real m1n1 v1.9.9 and Linux, which the
merge bar leaves out (they need the inputs of `hv/scripts/asahi-g1.sh`),
were run once on the same commit with the inputs of the gate's cache on
helios, because the CPU blocks moved under them:
`m1n1_starts_the_cpus_and_takes_a_fast_ipi_and_a_timer_fiq_through_its_proxy`
and
`linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus_and_a_watchdog_reboot_comes_back`.
Both pass (2 passed, 0 failed, 88.7 s): m1n1 finds each block by the tree
and starts the 7 other CPUs as before.

Two things the run adds:

- **The tree of the boot set has the J293's numbers.** In the filled tree
  of the run (`t6.py`, register numbers only), `cpu-impl-reg` of `cpu0` to
  `cpu7` is `0x2_1005_0000`, `0x2_1015_0000`, `0x2_1025_0000`,
  `0x2_1035_0000`, `0x2_1105_0000`, `0x2_1115_0000`, `0x2_1125_0000` and
  `0x2_1135_0000`, each 0x1_0000 long, and `reg` is 0x0 to 0x3 and 0x100
  to 0x103. The 15 register properties of `spmi-pmu` in the table above
  have the same numbers as on the J293, and `function-enable_core` of a
  CPU names `/arm-io/pmgr` with the code `Core`. So the model's CPU blocks
  are now where this tree names them.
- **After the panic the kernel reads a word of each CPU's debug block.**
  8 reads, one for each CPU, of +0x90 of `cpu-uttdbg-reg`: `0x2_1004_0090`,
  `0x2_1014_0090` and so on, 0x10_0000 apart in a cluster. No device
  decodes them (they read 0). It shows that the kernel takes the blocks of
  a CPU from the tree, at the distance that F5 fixes for `cpu-impl-reg`.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work on helios (38 tests). Both
are checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the run the builds under
`b2755/target` and `b2755/target-test` are removed and no `vmlab-hv` of
the work folder runs. The four files of the boot set (mode 0400, in a
folder of mode 0700), the run with its dump, and the tools stay under
`/home/vmlab/src/stc/b2755`.

The tools are those of `b2744` and one new one: `t6.py` (the register
numbers of the CPU nodes and of `spmi-pmu` in the filled tree of a run).

What left helios: the register numbers and sizes above, the counts and
times of the run, vmlab-hv's own log lines, the first line of the panic
with its address masked, and the names of nodes, properties and function
codes. What left the J293: the names and numbers of "The readings on the
J293", and the 29 fault names. No serial number, ECID, MAC, UUID or other
identity value was read or printed, and none is in a file of the repo.

## Questions for the operator (MC6t)

- **Q28. A reading of the J293 right after iBoot** (m1n1, the screen page
  of card #2737, MD10) would settle two marks D of this card with
  register values and no identity value: the first word of the 8 CPU
  blocks (the reset address and the lock bit of a waiting CPU), and the
  word at +0x100 of the first CPU's block while it runs. Recommended with
  the next reading that another card orders, not as a card of its own.
- The questions of MC6r stay as they are: they are #2754's.

## Sources read (MC6t)

`MC6-REPORT.md` (MC6l, MC6p, MC6q, MC6r) and `DESIGN.md` of this repo, the
code of the model (`spmi.rs`, `pmic.rs`, `pmgr.rs`, `regfile.rs`,
`apple.rs`, `virt.rs`, `macos_tree.rs`). T2, m1n1 v1.9.9: `src/smp.c`,
`proxyclient/m1n1/hw/pmu.py`, and a search of the tree for the PMU, the
RTC and SPMI. T1 at `91f1406b`: a search for the PMU and the RTC, no page
found. T4, the Asahi fork of Linux at `asahi-7.3.4-2`:
`drivers/rtc/rtc-macsmc.c`, `drivers/nvmem/apple-spmi-nvmem.c`,
`drivers/power/reset/macsmc-reboot.c`, the bindings
`nvmem/apple,spmi-nvmem.yaml` and `rtc/apple,smc-rtc.yaml`, the nodes
`spmi@23d0d9300` and `rtc` of `arch/arm64/boot/dts/apple/t8103.dtsi`, and
`arch/arm64/kernel/smp_spin_table.c`. T3, the XNU source at
`xnu-8796.141.3`: `osfmk/arm64/start.s`, `osfmk/arm64/machine_routines.c`,
`osfmk/arm64/cpu.c`, `osfmk/arm/cpu_common.c`. The J293's device tree by
`ioreg`. No text outside the design's list and the card's.

# MC6u: the boot stage loads the restore RAM disk as root when the boot set names one (B6a, MN19), ready for when the kernel asks for its root (beside #2754)

The report of card #2756. The operator ordered a second macOS card
beside #2754 on the next known blocker. When #2754 gets the kernel past
the power manager and what follows, the kernel will look for its root
device. The boot stage loaded no RAM disk, and no disk is composed for
the model yet (B6b). This card makes the RAM disk root of B6a something
that a boot can choose, tests it on made-up files, and boots the 13.5
image with and without it. The kernel does not reach its root today, so
this card has no trace of the kernel at that step.

Every *measured* fact is from helios on 2026-12-18, as the account vmlab,
by the checklist F5, in the work folder `b2756`, with the boot set and
the description of MC6 (copied on helios from `b2755/set`) and two more
files of the same restore image.

By V6 and MD10 this section holds names, sizes, counts, offsets, times
and lines of the kernel's own output. No Apple binary was disassembled or
changed (MD2, MD3). What the kernel does with a RAM disk is from the open
XNU source (T3) alone.

## The result in short

- **F1. What the kernel needs for a RAM disk root is three things**, all
  from T3: a region of RAM between the end of its image and
  `top_of_kernel_data`, the entry `RAMDisk` of `/chosen/memory-map` that
  names it, and `rd=md0` on the command line. The table below.
- **F2. The trust cache of a RAM disk root is the RAM disk's own**, as
  module 0 of the trust cache region, in place of the one of the system
  volume (B1). The restore image names it beside the RAM disk.
- **F3. The 13.5 restore image boots its RAM disk with the files that the
  boot set already has.** For the J274 the manifest names the same kernel
  file, device tree and SEP firmware for a restore boot as for a normal
  one (*measured*, by the names of the manifest's keys). Only the RAM
  disk and its trust cache are new.
- **F4. The setting.** `root_ramdisk` of the boot `apple_kernel_collection`
  in vmlab-hv's machine description, with the two files `image` and
  `trust_cache`. Without it, the default, the boot is the one of before
  this card: no region, no entry, no argument, the trust cache of the
  system volume.
- **F5. The two boots.** Without the setting the 13.5 boot stops where it
  stops on `next`. With it the region is in RAM and equal to the image,
  the tree names it, the boot arguments carry `rd=md0`, the kernel loads
  the RAM disk's trust cache as module 0, and the boot stops at the same
  place. See "The runs".
- **F6. With the current branch of #2754 the boot gets further, and still
  not to the root.** See "The scratch runs".

## What the boot stage must place

By T3 (`xnu-8796.141.3`), read for facts only.

| Part | What the kernel does | What the stage places |
|---|---|---|
| The region | `IOFindBSDRoot` (`iokit/bsddev/IOKitBSDInit.cpp`) makes one memory device from the entry, once. It turns the physical address into a virtual one with the kernel's static mapping. `arm_vm_init.c` maps what lies between the end of the kernel image and `top_of_kernel_data` readable and writable, and names it in two comments: the device tree, a RAM disk if present, the boot arguments | The image after the SEP firmware and before the boot arguments, on a 16K page, below `top_of_kernel_data` |
| The entry | The property `RAMDisk` of `/chosen/memory-map`: two words of pointer size, the physical address and the size. The kernel shifts both right by 12: the device is counted in units of 4096 bytes, with sectors of 512 bytes. A size above 2^32 units is a stop | `RAMDisk`, two 64-bit words like the other entries, the size the image's. An image that is no multiple of 4096 bytes above 0 is refused: the kernel would cut its end |
| The boot arguments | `rd` (or `rootdev` when there is no `rd`) must be `md` and one hexadecimal digit, three characters. The kernel then takes that memory device as its root. When the device was not made, it stops: "specified root memory device ... has not been configured". The first device made is `md0` | `rd=md0` on the command line, added when the description's command line names no `rd`. A command line with another `rd` is refused |
| The trust cache | `load_static_trust_cache` (MC6d, K1 to K6): module 0 of the region is the static trust cache, and its loader is not published (MU13) | The trust cache of the RAM disk as module 0, behind the table of MC6d. The one of the system volume is not loaded |

Three more facts of T3 that the design asked about:

- **The root on a RAM disk skips the seal.** `bsd_init.c` asks the file
  system of the root to authenticate it only when `rd` does not start
  with `md0` (BD3, as the design says).
- **The kernel checks nothing of the image itself at this step.** The
  open code makes the device and hands it to the mount of the root. What
  the file system of the root checks of the image is in its driver, which
  is not published.
- **Without `rd=md0` the entry is harmless.** The kernel makes the memory
  device and then looks for its root as it would without one.

**What iBoot does, by the public texts.** T1 ("Apple Silicon Boot Flow",
`docs/fw/boot.md`) names the memory map and the trust cache and says
nothing of a RAM disk. T2: m1n1's loader (`proxyclient/m1n1/hv/__init__.py`)
loads no RAM disk and writes no `RAMDisk` entry. So the place of the
region, after the SEP firmware, is ours, inside the range that T3 names.
Where iBoot puts it is not in a text we have read.

## The files of 13.5 (*measured*: names, sizes, counts)

The manifest of the restore image, the entry of the J274 with the
behaviour "Erase", by the names of its keys:

| Key of the manifest | File | What it is |
|---|---|---|
| `RestoreRamDisk` | `096-63036-083.dmg`, 165,675,035 bytes | An Image4 payload of the type `rdsk`. Its payload is 165,675,008 bytes (`0x9e00000`, 158 MiB, a multiple of 4096), not packed, and starts as an APFS container starts: no partition table, no disk image wrapper |
| `RestoreTrustCache` | `Firmware/096-63036-083.dmg.trustcache`, 9,507 bytes | An Image4 payload of the type `rtsc`. Its payload of 9,484 bytes is exactly one module of version 1: the header of 24 bytes and 430 entries of 22 bytes |
| `RestoreKernelCache`, `RestoreDeviceTree`, `RestoreSEP` | the same three files as `KernelCache`, `DeviceTree` and `SEP` | The boot set of MC6 |

The entry with the behaviour "Update" names another RAM disk of the same
size and a trust cache of its own (`096-63048-082.dmg`). This card uses
the one of "Erase". The image also holds a recovery system
(`022-15462-082.dmg`, with `Ap,BaseSystemTrustCache`), which is a disk
image of 1.8 GB and not the RAM disk of B6a.

So the trust cache region of a RAM disk boot is the table of 8 bytes and
that module: 9,492 bytes (`0x2514`).

## The change

- **The description** (`vmlab-hv-proto`, `machine.rs`): the boot
  `apple_kernel_collection` takes `root_ramdisk`, a record of `image` and
  `trust_cache`. It is absent by default and is not written when absent,
  so a description of before this card reads and writes as before.
- **The reader** (`vmlab_hv_firmware::apple::boot_set::ramdisk`): the
  payload of the container, packed with LZFSE or not (L2a), at most 1
  GiB, a multiple of 4096 bytes above 0. A pure function of its bytes
  (ADR-0003). The fuzz body of the boot set runs it on hostile input.
- **The stage** (`kernel_collection::stage`): one more input, the RAM
  disk, empty for none. With one: the region, the entry `RAMDisk`, and
  the command line of `ramdisk_cmdline`. With none, each value of the
  layout is the one of before.
- **The loader** (`apple.rs`): with the setting it reads the image and
  the RAM disk's trust cache and hands the stage that trust cache.
  Validation names a missing file by `root_ramdisk image` or
  `root_ramdisk trust_cache`, refuses a command line with another `rd`,
  and counts the added argument against the command line's 607 bytes.
- **The main crate** (`src/labd/hypervisor/vmlab_hv/describe.rs`): the
  two places that write the boot name `root_ramdisk: None`. vmlab offers
  no way to set it yet: a lab's `macos-m1` machine boots as before.

**The shared files with #2754.** `/chosen` and `macos_tree.rs` are not
touched: the entry is written by the stage's own memory map code, which
already wrote the five others. `apple.rs` gets the setting in validation
and in the loader of the boot set, about 50 lines, none near the reset
address or the power manager. `kernel_collection/tests.rs` gets tests
that #2754's branch merges with by itself (see "The scratch runs").

Tests, on made-up files with no byte of an Apple file:

- 3 in `vmlab-hv-firmware/src/apple/boot_set/tests.rs`: the image is the
  payload of its container, packed or not. An image that the kernel
  would cut, and a file that is no container, are refused. An image past
  the limit is refused.
- 3 in `vmlab-hv-vmm/src/apple/kernel_collection/tests.rs`. The region:
  on a page after the SEP firmware, whole, below `top_of_kernel_data`,
  over no other load. The entry, read back from the tree: two 64-bit
  words. The boot arguments, in the value and in the bytes loaded:
  `-v rd=md0`. The trust cache that matches: module 0 of the region is
  the module handed with the RAM disk. The same boot with no RAM disk
  has no region, no entry and no argument. The command line: added once,
  kept when named, refused with another root. The setting: the default
  loads the trust cache of the system volume and nothing of a RAM disk;
  with it the image and its trust cache are loaded and the one of the
  system volume is not; the machine assembles; each refusal of
  validation.
- The test of the layout without a RAM disk now also holds the command
  line as the description gave it.

## The runs

Boots of the description of MC6 with 8 CPUs, 8 GiB and the stop mode on,
on the release build of `c7ed4e6c7` (the code of this card), in `b2756`.

| Run | Setting | Result |
|---|---|---|
| a1 | none, as today | The panic of MC6r's next stop: `AppleT8103PMGR::getTunedDVMRWeightType`, line 355. The trap at 8.9 s of host time. 456 lines of the kernel's log, the last at 8.756 s. vCPU 1 to 7 at 0 instructions. The memory map: 5 entries, `TrustCache` of `0x505b8` bytes, the boot arguments at `0x80723c000` |
| a2 | none | The same panic. 523 lines, the last at 12.375 s (helios was building at the time) |
| r1 | `root_ramdisk` | The same panic. The trap at 9.2 s. 504 lines, the last at 8.778 s. vCPU 1 to 7 at 0 instructions |
| r2 | `root_ramdisk` | The same panic. 510 lines, the last at 9.000 s. The checks of the region below |

So the boot of today has no new earlier stop (MC6t's run t1: the same
panic, 509 lines, 7.827 s), and the boot with the RAM disk stops at the
same place as the boot without.

vmlab-hv's own log of r1 and r2:

```
apple: memory-map DeviceTree at 0x801000000, 0x48000 bytes
apple: memory-map TrustCache at 0x801048000, 0x2514 bytes
apple: memory-map Kernel-mach_header at 0x80104c000, 0x0 bytes
apple: memory-map SEPFW at 0x806c04000, 0x5e48ee bytes
apple: memory-map RAMDisk at 0x8071ec000, 0x9e00000 bytes
apple: memory-map BootArgs at 0x810fec000, 0x4000 bytes
```

What r2 checked in the guest's RAM at the stop, through the debug
interface:

- The first, the middle and the last MiB of the region at `0x8071ec000`
  equal the same parts of the image's payload, by digest.
- The command line in the boot arguments' page is `-v serial=3 rd=md0`.
- The kernel's log has the three trust cache lines of MC6d, once each:
  `attempting to load 1 external trust cache modules`, `loaded external
  trust cache module: 0`, `completed loading external trust cache
  modules`. So the unpublished loader of K6 takes the RAM disk's module
  of version 1 as module 0, as it took the system volume's of version 2.
  Whether it checks more than the format stays MU13.
- No line of the kernel's log names `md0` or a root. The kernel does not
  reach `IOFindBSDRoot` before the panic.

The kernel image moved down by `0x50000` in the runs with the RAM disk,
because the trust cache region is smaller, and the kernel's first free
page moved up by 158 MiB. Neither changed where the boot stops.

## The scratch runs: with the current branch of #2754

The card allows one try, never committed: a detached worktree under
`b2756/src` of this card's commit `c7ed4e6c7` with the branch of #2754
merged in (`81a90495f`), built once and removed. One file did not merge
by itself, `apple.rs`, at the reset address of the CPUs: that conflict is
between #2754 and #2755 (MC6t), which is in `next`, and not with this
card. The scratch build took #2754's side there, with one line fixed by
hand. The diff of that line is kept as `b2756/scratch.diff` (13 lines).

| Run | Setting | Result |
|---|---|---|
| s1 | none | Past the power manager. A panic of the DART's driver on CPU 3, `t8020dart`, "Can't ignore lock validation", for `dart-disp0`. 570 lines of the kernel's log, the last at 11.334 s. The other CPUs run. 49 lines of the AIC unmasked |
| s2 | `root_ramdisk` | The same panic, for `dart-dispext0`. 571 lines, the last at 10.975 s. 50 lines unmasked. The memory map as in r1 and r2. The three trust cache lines, once each |

So with #2754's work the kernel gets about 60 lines further and stops in
the DART's driver, with or without the RAM disk. No line of its log names
`md0` or a root: **the root step is not reached yet**, and how far it
gets cannot be recorded today. The RAM disk changes nothing before it.

## The rows (HM4)

No new register row and no new TR part: this card adds no device. The
facts of the region, the entry and the argument are T3. Ours in it:

| Part | Mark | What may show it wrong |
|---|---|---|
| The region lies after the SEP firmware, before the boot arguments | ours, inside the range T3 names | a kernel that expects the RAM disk at a place relative to another region: a stop at the mount with the device made |
| The entry's size is the image's, not rounded to a 16K page | T3: the kernel counts 4096-byte units | a device that is shorter or longer than the container expects |
| The trust cache of the RAM disk replaces the one of the system volume | B1, and the manifest's own pairing of the two files | a program of the RAM disk that the kernel refuses to run, or a later step that expects the system volume's module too |
| `rd=md0` alone is added | T3 | the installer system expects more arguments of a restore boot, which no text we have read lists |

## Risks

- **R1. The mount is not tested.** Everything up to the entry is tested
  and measured. Whether the 13.5 kernel mounts this image as its root is
  open until a boot reaches `IOFindBSDRoot`. The image is a bare APFS
  container, and the kext that mounts it is not published.
- **R2. The installer system is not a normal system** (B6a). Its first
  process expects a restore: a host on USB (B6c). MS4's pass line is the
  first user process, not a usable system. What that process does next
  is for MS4 to report (MU21 too).
- **R3. `apple.rs` is shared with #2754.** This card's lines there merge
  with #2754's branch by themselves (the scratch build). The conflict in
  that file that #2754 will meet is with MC6t, not with this card.
- **R4. RAM.** The RAM disk costs its size in guest RAM, 158 MiB for
  13.5, and one copy of it in vmlab-hv while the stage runs. A machine
  whose RAM cannot hold the boot set and the RAM disk below the panic
  region is refused by the layout, by name.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the runs the scratch worktree and
the builds under `b2756` are removed, and no `vmlab-hv` of the work
folder runs. The six files of the boot set (the four of MC6, the RAM
disk and its trust cache, mode 0400, in a folder of mode 0700), the runs
with their dumps, the tools and the scratch diff stay under
`/home/vmlab/src/stc/b2756`. The two new files were taken from the
restore image in `/home/vmlab/apple-assets` on helios and went nowhere
else.

The tools are those of `b2755` and two additions: `klines.py` (the three
trust cache lines of the kernel's log, taken only when a line is exactly
one of the three forms with its printed number and holds no `%`, and
counts of lines that name a memory device or a root) and a check in
`mboot.py` that compares three parts of the region in the guest's RAM
with the image by digest and prints the command line of the boot
arguments, which is ours.

What left helios: the names of the manifest's keys and of the files, the
sizes and counts above, vmlab-hv's own log lines, the counts and times
of the runs, the first line of each panic with its address masked, the
three trust cache lines that MC6d quoted, and three results of a digest
comparison. No byte, string or listing of the RAM disk or of its trust
cache was printed. No identity value was read.

## Questions for the operator (MC6u)

- **Q29. Where the setting is offered.** It is in vmlab-hv's machine
  description only. A lab's `macos-m1` machine cannot choose it: the
  template's boot set (`template/macos.rs`) takes four files, not six.
  Recommended: leave it so until a boot reaches the root step, then let
  MC11 (MS4) decide whether the template build takes the two files or
  the composed disk of B6b comes first.
- **Q30. The order of #2754 and this card on `next`.** They merge with
  each other without a conflict. No decision is needed. It is named
  because the card asked to say what is shared.

## Sources read (MC6u)

`DESIGN.md` (S6 B1 and B6a, L2, V3a, MS4, MN19, BD3) and `MC6-REPORT.md`
(MC6d, MC6t) of this repo, the code of the boot stage
(`kernel_collection.rs`, `boot_set.rs`, `im4p.rs`, `trust_cache.rs`,
`apple.rs`). T3, the XNU source at `xnu-8796.141.3`, for facts only:
`iokit/bsddev/IOKitBSDInit.cpp` (`IOFindBSDRoot`, `IORamDiskBSDRoot`),
`bsd/dev/memdev.c` (`mdevadd`, `mdevlookup`), `bsd/kern/bsd_init.c`
(`bsd_rooted_ramdisk` and the root's authentication),
`osfmk/arm64/arm_vm_init.c` (the range between the kernel image and
`top_of_kernel_data`) and `bsd/kern/kern_trustcache.c`. T2, m1n1:
`proxyclient/m1n1/hv/__init__.py` (no RAM disk in its loader). T1:
`docs/fw/boot.md` as MC6d cites it (nothing of a RAM disk). The manifest
of the 13.5 restore image on helios, by the names of its keys and files.
Nothing was copied.

# MC6v: what iBoot leaves for the display's DARTs and `pmap-io-ranges`, five stops fixed, and the next stop: a count of slices in the DART of the video encoder (MC6s stop 3, Q29)

Card #2757, on the branch of #2754 (merged, not yet on `next`). The card
fixes the stop of MC6s (the lock check of `dart-disp0` and
`dart-dispext0`) and, by the operator's chain rule, each next stop in the
same branch: one commit with a test for each fix.

Every *measured* fact is from helios on 2026-12-18, as the account vmlab,
by the checklist F5, in the work folder `b2757`, with the boot set of MC6
(copied on helios from `b2754/set`). The values "read on the J293" are
from the tree of a MacBookPro17,1 after iBoot, by `ioreg -p IODeviceTree`
under macOS, as the user, with no root: forms, counts, sizes, register
blocks and interrupt numbers only.

By V6 and MD10 this section holds names, sizes, counts, offsets, times
and lines of the kernel's own output. No Apple binary was disassembled or
changed (MD2, MD3). No setting turns a check of the guest off (ST5): each
fix gives the kernel what a real machine gives it.

## The result in short

- **F1. The stop of MC6s is gone.** The kernel checks the four DARTs of
  the display against the tree and passes: each reads PARAMS2, CONFIG and
  TTBR 0 of stream 0 (the two `disp` DARTs also of stream 4).
- **F2. Five stops fixed**, the table below, each with its commit.
- **F3. The kernel now runs to 64.8 s of its own time** (before: 9.5 s),
  with 66 lines of the AIC unmasked. It does not reach `IOFindBSDRoot`.
- **F4. The last stop** is a panic of the DART driver for `dart-ave`:
  "Invalid APF slice count: configured 0x1 max 0",
  `AppleT8020DART.cpp:2547`, at 64.8 s, right after the kernel reads
  PARAMS1 and PARAMS2 of that DART. Not fixed in this card.
- **F5. One stop is not in every run**: the bus check of `i2c2` (stop 6
  below). After the fix of stop 5 it came in run `j2` and not in the
  two long runs `j3` and `k1`.
- **F6. With the RAM disk root of #2756** the boot is the same: the
  kernel stops at F4 before it asks for its root. No line of the log
  names `md0`, a root or `IOFindBSDRoot`.

## The stops

Times are the kernel's own log times. "Lines" is the count of distinct
AIC lines unmasked at the stop.

| Stop | What and where | Time | Lines | Fix | Commit |
|---|---|---|---|---|---|
| 1 | t8020dart, `dart-disp0` and `dart-dispext0`: "Can't ignore lock validation", line 463. Behind it in scratch runs: `IODART.cpp:469`, and `AppleT8020DART.cpp:2052` "TTBR 0 PA != expected PA" at 9.40 s | 9.46 to 9.64 s | as MC6s | V3u and V3v, the regions and the DARTs' TTBR 0 (the design below) | `087913b09` |
| 2 | "dart-sio[0]: page size is incorrectly configured", `AppleT8020DART.cpp:2518` | 9.88 s | 53 | A DART at reset at each of the 14 DART nodes of the tree whose master the machine lacks (18 blocks) | `cf3c765b5` |
| 3 | t8020dart (`dart-sio`): "Unexpected SID 3..0 remap", `t8020dart.c:1951` | 9.51 to 10.13 s | not noted | The four REMAP registers at 0x80 map each stream to itself at reset (m1n1's register list) | `21af469d1` |
| 4 | "i2c<n>::_checkBusStatus Bus is still in a bad state", `AppleS5L8940XI2C.cpp:451`, after "_unjamBus ... Bus unjam unsuccessful", for `i2c0` and `i2c3` | 9.3 to 11.4 s | 54 to 58 | The two pins of each I2C bus on `pinctrl_ap` are lines with a pull-up: they read 1 while not an output | `ba273b8ea` |
| 5 | "dart-apcie0[0]: access region protection is incorrectly configured: EDT config: 0x1, Hardware config: 0x0", `AppleT8020DART.cpp:2538` | 10.5 to 11.05 s | 58 | PARAMS1 bit 31 on the DART of each PCIe port | `638bf2bd4` |
| 6 (open, not in every run) | "i2c2::_checkBusStatus Bus is still in a bad state ... for device audio-codec-output", `AppleS5L8940XI2C.cpp:451` | 10.8 to 11.4 s | 58 | none | |
| 7 (open, the last stop) | "dart-ave[0]: Invalid APF slice count: configured 0x1 max 0", `AppleT8020DART.cpp:2547` | 64.8 s | 66 | none | |

At each stop all 8 vCPUs had started. In the long runs 4 of the 8 ran
more than a few hundred thousand instructions. The scratch runs had the
watchdog's reset turned off in the scratch build, to read the panic's
text: the panic path arms the watchdog for 0.25 s. The kernel's own
writes to the watchdog are five at 7.0 s and none after (run `j3`). A panic
sometimes leaves no text in the panic region (6 bytes): the same stop
then shows only as the trap. One search of this card counted that as a
pass and named PARAMS1 bit 12 by mistake. A second search by "the run
goes on" found bit 31 alone.

Between 12 s and 64 s the log holds only "SPMI multiple command timed
out" and "AppleDialogSPMIPMU::_readRegs failed" lines of the two SPMI
controllers. The kernel waits there for about 50 s. This is the model of
MC6p before MC6t's PMU: #2755 is on its own branch.

## The design: what iBoot leaves for the display's DARTs

The 13.5 kernel takes the display's four DARTs as iBoot left them: it
does not build their tables, it checks them against the tree.

**Read on the J293.** A display DART's node holds `pt-region-<n>` (16
bytes: the start and the end of a region of RAM) and `l2-tt-<n>` (the
region's start and the number 2) for each stream that iBoot set up, and
every DART node of `/arm-io` holds `dart-id`, its place among the DART
nodes in tree order from 0. Stream 0 has a region of 10 pages, stream 4
one of 2 pages. `dart-dcp` and `dart-dcpext` have stream 0, `dart-disp0`
and `dart-dispext0` streams 0 and 4. `/defaults` `pmap-io-ranges` has 127
entries of 24 bytes (address, length, a word of flags, a signature of
four letters). The first 99 are the 99 of the 13.5 file of the J274.
iBoot adds 28: 8 `RVBR` (the page of each CPU's implementation
registers), 8 `CPMU` (a page 0x20000 below it), 1 `SMKD` (0x40000 bytes),
6 `CARV` (the six regions above) and 5 `GUAT` (1, 16, 1, 1 and 69 pages).

**From a trace (TR).** The kernel expects TTBR 0 of a stream to be the
address in `l2-tt-<n>`, maps 2 pages there and scans the first. So the
region's first page is the table that TTBR 0 names, and its entry 0
names the second page.

**From T3** (`osfmk/arm/pmap/pmap_data.c`, `pmap_compute_io_rgns`): an
entry of `pmap-io-ranges` is page aligned and must lie outside the RAM
that the kernel manages.

**What the boot stage does** (`apple::IbootMemory`): it takes 148 pages
below the panic region out of `mem_size`: `SMKD`, the six table regions
and the five `GUAT` regions. It zeroes them, writes entry 0 of each
region's first page, sets TTBR 0 of each stream to the region's start at
every power-on, and leaves CONFIG unlocked (the lock is the kernel's).
The fills write the properties:

- **V3u.** `pt-region-<n>` and `l2-tt-<n>` on the four nodes, and
  `dart-id` on each child of `/arm-io` whose `device_type` is `dart`.
- **V3v.** The 28 entries after the tree's own in `pmap-io-ranges`, each
  only where the tree does not name the address yet.

The addresses are ours (the layout of this machine). The forms, counts,
sizes and flag words are read on the J293. The machine has four display
DARTs now: `dart-dcpext` and `dart-dispext0` at the blocks and the
interrupt read on the J293.

## The other fixes

- **Stop 2.** The kernel starts a driver for every DART node and demands
  the tree's page size of each. The 14 nodes without a master get a DART
  at reset (`map::IDLE_DARTS`), with the blocks and interrupts read on
  the J293 (the 13.5 file of the J274 has the same nodes, without
  `dart-dispdfr`).
- **Stop 3.** REMAP at reset is the identity. Source: m1n1's
  `hw/dart8020.py` for the registers' place, and the kernel's own message
  for the values.
- **Stop 4.** A trace of the pin controller: before its first transfer
  the driver takes the bus's two pins as inputs and reads their data
  bits, and when one reads 0 it drives 9 clocks by hand and reads again.
  An undriven pin read 0. The pins are those of `t8103.dtsi` (W4):
  `i2c0` 192 and 188, `i2c1` 201 and 199, `i2c2` 163 and 162, `i2c3` 73
  and 72, `i2c4` 135 and 134. The trace confirms 72 and 73 for `i2c3`.
- **Stop 5.** No source read names the bit. A search over the bits of
  PARAMS1 in a scratch build: with bit 31 alone the run goes on, without
  it the panic. The model protects no region.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| The form of `pt-region`, `l2-tt`, `dart-id` and the 28 entries | read on the J293 (macOS 26 there, 13.5 here) | a 13.5 kernel that expects another form: a panic of t8020dart or of the pmap at 0 s |
| TTBR 0 equals the `l2-tt` address, entry 0 names the second page | TR | a display driver that walks the tables and finds them empty: the DCP's first mapping |
| The 148 pages below the panic region | ours | a kernel that expects a region at a fixed place relative to another |
| The 14 idle DARTs translate nothing | D, at reset | a driver that maps through one and waits for its master: a wait, not a panic |
| REMAP identity at reset | E (the place), TR (the values) | none seen |
| The pins of the I2C buses read 1 as inputs | W4 (the pins), TR | a bus whose pins the 13.5 tree names differently: stop 6 may be this |
| PARAMS1 bit 31 on the PCIe ports' DARTs | TR, by search | a second meaning of the bit under Linux: the PCIe scenario of phase asahi |

## Risks

- **R1. Stop 6 is open and comes and goes.** `i2c2` reads no pin: it
  reads SMSTA twice, XFSTA and MCNT, and writes no byte. No value of
  SMSTA tried in a scratch build clears it (all ones, the low half, bits
  1 to 4, bits 3 and 4, each alone). What the tree gives `i2c2` against
  `i2c0` and `i2c3` is not read yet.
- **R2. PARAMS1 bit 31 changes what Linux reads** on the three PCIe
  DARTs. `apple-dart.c` reads the page shift of PARAMS1 only (W4). The
  PCIe scenario of the hv gate has not run on this branch.
- **R3. The 50 s wait on SPMI** hides how far the kernel gets in a short
  run. With #2755's PMU on the same branch the times of the stops will
  move.
- **R4. `mem_size` is 148 pages smaller** under a macOS kernel
  collection. A snapshot of such a machine from before this card does
  not match the layout. No such machine boots yet.

## The runs

All on helios, in `b2757`, the 13.5 boot set, 8 GiB, 8 vCPUs, paused at
the panic trap. The fixes were found in a scratch copy of the branch
with hooks that are in no commit (properties, table entries, bits ored
into PARAMS1 and into I2C register reads, the watchdog's reset off).

| Run | Build | Result |
|---|---|---|
| Stop 1 to 3 | scratch, then the commits | as the table of the stops |
| `i8` | `ba273b8ea` | no unjam line. Stop 5 at 10.5 s |
| `q2` | scratch, PARAMS1 bit 31 on the PCIe DARTs | no stop in 25 s, log to 24.6 s |
| `q3` | scratch, bit 12 alone | the stop, at 12.1 s |
| `j2` | `638bf2bd4` | stop 6 at 10.8 s |
| `j3` | `638bf2bd4`, 60 s | no stop, log to 59.7 s, 65 lines |
| `k1` | `638bf2bd4`, the RAM disk root of #2756, 100 s | stop 7 at 64.8 s, 66 lines, no root line |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the runs the scratch copies and
the builds under `b2757` are removed, and no `vmlab-hv` of the work
folder runs. The four files of the boot set (mode 0400, in a folder of
mode 0700), the runs with their dumps and the tools stay under
`/home/vmlab/src/stc/b2757`. Run `k1` read the RAM disk and its trust
cache in place from `b2756/set`.

What left helios: vmlab-hv's own log lines (register offsets and values
of our models), counts and times of the runs, the first line of each
panic with its addresses masked and its build path cut, and lines of the
kernel's log through a filter that masks addresses and drops a line with
a date or a version. No byte, string or listing of an Apple file was
printed. What left the J293: the names, sizes and counts of the
properties above, the register blocks and interrupt numbers of the DART
nodes, and the flag words and signatures of `pmap-io-ranges`. No serial,
ECID, MAC, UUID or other identity value was read, and no root was used.

## Questions for the operator (MC6v)

- **Q31. The next card.** Recommended: one card for stop 7 (the count of
  slices of `dart-ave`, by the same search over PARAMS1 and PARAMS2 in a
  scratch build, about one run of 80 s for each step) and stop 6 (read
  what the tree gives `i2c2`), then the chain again.
- **Q32. #2755 before the next chain.** The 50 s wait on SPMI costs each
  run a minute. Recommended: merge #2755 (the PMU on SPMI) with #2754
  and this card before the next chain runs.

## Sources read (MC6v)

`DESIGN.md` and `MC6-REPORT.md` (MC6s, MC6t, MC6u) of this repo, the code
of the boot stage and of the models (`apple.rs`, `macos_tree.rs`,
`kernel_collection.rs`, `dart.rs`, `i2c.rs`, `pinctrl.rs`). T2, m1n1:
`src/dart.c` (`dart_setup_pt_region`), `src/dcp.c`,
`proxyclient/m1n1/hw/dart8020.py` (REMAP), `proxyclient/m1n1/hw/i2c.py`
(the names of the status bits). W4, Linux: `drivers/iommu/apple-dart.c`,
`drivers/i2c/busses/i2c-pasemi-core.c`,
`arch/arm64/boot/dts/apple/t8103.dtsi` (the pins of the I2C buses). T3,
the XNU source, for facts only: `osfmk/arm/pmap/pmap_data.c` and
`pmap_data.h` (`pmap_compute_io_rgns`). The tree of the J293 by
`ioreg -p IODeviceTree`. Nothing was copied.

# MC6w: the I2C read that macOS waits for, the root port of the type C PCIe hosts, the slice count of the DART of the video encoder (MC6v S7), and the next stop: 64 streams in the DARTs of the type C PCIe hosts

Card #2768, on `next` with #2754, #2755, #2756 and #2757 in it. The card
fixes stop 7 of MC6v and, by the operator's chain rule, each next stop in
the same branch: one commit with a test for each fix.

**This section is carried by card #2775 (MC6x).** The branch of #2768 was
not merged: one of its commits held, in a test, numbers that the kernel
wrote to a device. The fixes are written again on a branch from `next`,
with numbers of ours in every test, and the commits named below are the
commits of that branch. The runs, the times and the builds are those of
#2768 (its commits `834163484` to `7110605cd`, which are in no merged
branch). MC6x, the next section, goes on from W3.

Every *measured* fact is from helios on 2026-12-18, as the account vmlab,
by the checklist F5, in the work folder `b2768`, with the boot set of MC6
(copied on helios from `b2757/set`). The values "read on the J293" are
from a MacBookPro17,1 under macOS, as the user, with no root, by `ioreg`:
the tree after iBoot (`-p IODeviceTree`) and the registry entry of one
PCI bridge.

By V6 and MD10 this section holds names, sizes, counts, offsets, times
and lines of the kernel's own output. No Apple binary was disassembled or
changed (MD2, MD3). No setting turns a check of the guest off (ST5): each
fix gives the kernel what a real machine gives it.

## The result in short

- **F1. The baseline with the PMU of MC6t.** `next` as it was stops where
  MC6v stopped, at 64.7 s. The SPMI timeouts did not go: 53 lines. The
  time to stop 7 did not shrink.
- **F2. The 50 s wait of MC6v was not SPMI.** It was 25 timeouts of the
  I2C controller `i2c0`, one each 2.1 s: the kernel waited for an
  interrupt that the model never raised. Fixed (W0). The boot now gets to
  the same drivers in 26 s.
- **F3. Five fixes**, the table below, each with its commit: W0 and W1
  (I2C), W2 (the PCIe hosts of the type C ports), S7 (the slice count,
  stop 7 of MC6v) and W4 (the protection bit of two more DARTs).
- **F4. The last stop of the branch is W3**: a panic of the DART driver
  for `dart-apciec0` or `dart-apciec1`, "Invalid SID count for AF_ID 0:
  EDT config: 64, Hardware config: 16", `AppleT8020DART.cpp:2529`, at 26.5
  to 26.7 s, with 65 lines of the AIC unmasked. Not fixed: what the kernel
  takes the count of the hardware from is not found. See "W3".
- **F5. S7 and W4 lie behind W3.** They are fixed and tested, and seen to
  pass in scratch runs that got past W3 with the tree changed (never
  committed). On the committed build the kernel does not reach them.
- **F6. Behind S7, in the scratch runs: W5**, "t8020dart (dart-ave,
  instance 0): DART lock (-1) != APF lock (0)", `t8020dart.c:1567`, at
  66.6 s, 71 lines. Not fixed.
- **F7. Stop 6 of MC6v (the bus check of `i2c2`) did not show** in any of
  about 120 boots of this card.
- **F8. The kernel does not reach `IOFindBSDRoot`.** With the RAM disk
  root of #2756 the boot is the same. MS4 is not reached.

## The stops

Times are the kernel's own log times. "Lines" is the count of distinct
AIC lines unmasked at the stop. At each stop all 8 vCPUs had started, 4 of
them past a few million instructions, and the kernel had written the
watchdog five times, all before 9 s.

| Stop | What and where | Time | Lines | Fix | Commit |
|---|---|---|---|---|---|
| W0 (a wait) | "i2c0:_runInterruptMode: Command gate timeout!", 25 lines, one each 2.1 s | 12.1 to 63.9 s | 66 | The receive threshold at +0x2c and `MRF` | `606486b8d` |
| W1 | "i2c0::_runInterruptMode RxFIFO doesn't have enough bytes ... for device hpmBusManager", `AppleS5L8940XI2C.cpp:451` | 13.5 to 14.1 s | 55 to 62 | `MCNT` at +0x08 has the count of the receive FIFO | `606486b8d` |
| W2 | "AppleT8103PCIeCPort::_initializeRootComplex():811: REQUIRE failed: _expressCapOffset != 0", `AppleT8103PCIeCPort.cpp:811` | 26.0 to 28.0 s | 65 | An idle root port at the ECAM of `apciec0` and `apciec1` (the design below) | `059c62f7f` |
| W3 (open, the last stop) | "dart-apciec<n>[0]: Invalid SID count for AF_ID 0: EDT config: 64, Hardware config: 16", `AppleT8020DART.cpp:2529` | 26.5 to 35.6 s | 65 | none | |
| W4 (behind W3) | "dart-apciec0[0]: access region protection is incorrectly configured", `AppleT8020DART.cpp:2538` | 26.9 s | 65 | PARAMS1 bit 31 on the two DARTs, as stop 5 of MC6v | `13be92884` |
| S7 (behind W3; stop 7 of MC6v) | "dart-ave[0]: Invalid APF slice count: configured 0x1 max 0", `AppleT8020DART.cpp:2547` | 64.7 to 65.1 s | 66 to 71 | The count of slices in PARAMS2, bits 15 to 8 | `0395a55e2` |
| W5 (open, behind S7) | "t8020dart (dart-ave, instance 0): DART lock (-1) != APF lock (0)", `t8020dart.c:1567` | 66.6 s | 71 | none | |

## The fixes

- **W0, the I2C read.** From the model's own access log: before a read
  the kernel writes the count of bytes it asks for into a field of the
  register at +0x2c, and then masks in the interrupt of `MRF` ("master
  receive FIFO full" of m1n1's `hw/i2c.py`) and not of `XEN`, the end of
  the transfer that Linux and m1n1 wait for. The model never set `MRF`.
  Now `MRF` is set while the receive FIFO holds the count of +0x2c (the
  FIFO's depth while the count is 0). No text read names +0x2c: mark TR.
  A transfer with no read was never affected: there the kernel masks in
  `XEN`.
- **W1, the count.** After that interrupt the kernel reads +0x08 (`MCNT`
  of m1n1's `hw/i2c.py`) and panics when the receive count is below what
  it asked for. The model read 0. Now bits 15 to 8 are the bytes in the
  receive FIFO.
- **W2, the design: an idle root port.** The 13.5 kernel starts a driver
  for the PCIe host of each type C port (`apciec0`, `apciec1`, the hosts
  of PCIe over Thunderbolt). It writes about 90 words of the port's
  register block, reads back three, and reads the status word of the root
  port through the ECAM. With no device there the word was 0: no
  capability list. The machine has no Thunderbolt, so each host is one
  root port whose link never comes up (`apple/pciec.rs`):
  - the ECAM (the node's first `reg`, 256 MiB): bus 0, device 0, function
    0 is the root port, every other address reads all ones;
  - the root port's configuration space, **read on the J293**: 106b:1010,
    revision 0, a PCI-to-PCI bridge, the capabilities at 0x40 (power
    management), 0x50 (MSI), 0x70 (PCI Express) and 0x100 (advanced error
    reporting), and the capability words of the registry entry. The
    control words keep a write. Every status word reads 0;
  - the port's register block (the node's third `reg`, 32 KiB): stored
    words, with the word of events at 0x100 reading 0 (mark D).
  The J293's port also has a precision time capability and a vendor
  capability, which the model lacks (mark D).
- **S7, the slice count.** The 13.5 tree gives `dart-ave` a
  `filter-data-instance-0` of 24 bytes, one entry of the form of m1n1's
  `src/dapf.c` (the DAPF, the DART's address filter). `dart-aop` has 9
  entries and `dart-ane` 3. The kernel compares the count with a maximum
  it reads from PARAMS2. m1n1's `hw/dart8110.py` names `NUM_APFS` in bits
  15 to 8 of the register that also holds the bypass bit 0 of the T8110's
  DART. A scratch run confirmed the same place for this DART: with 1
  there the check passes, without it the panic. The first block of each
  of the three nodes now says the count of its tree's entries (ours: the
  least that the kernel accepts; the maximum of a real DART is in no
  text). The model filters nothing (mark D).
- **W4.** `dart-options` of `dart-apciec0` and `dart-apciec1` is the same
  word as on the DARTs of the PCIe ports, and the kernel makes the same
  comparison as in stop 5 of MC6v. PARAMS1 bit 31 on the two.

## W3: what is known, and what is not

The tree of 13.5 gives `dart-apciec0` and `dart-apciec1` a `sid-count` of
64 and `sids` of 8 bytes, and beside them `sid-count-a0` of 16 and
`sids-a0` of 4 bytes. Before the panic the kernel reads two registers of
the DART, once each: +0x0 (PARAMS1) and +0x8.

- **The low 16 bits of +0x8 are what the panic prints as "AF_ID".** A
  scratch build that ors bits into the register shows them in the text.
- **No bit of the two registers changes "Hardware config: 16".** 42
  single bits of PARAMS1 (all but the page shift) and of +0x8, each
  alone, the values 1 to 15 of +0x8, all ones in each, and all ones in
  both: every run that left a panic text says 16.
- **Not the chip revision of the tree.** `/arm-io` `chip-revision` is 0 in
  our filled tree and 0x11 on the J293. With 0x11 written in a scratch
  run the panic is the same. (The fills leave the word as the 13.5 file
  has it. Whether iBoot fills it is not checked further: the kernel got
  past the power manager with both values.)
- **Not the `-a0` properties.** The J293's two nodes have `sid-count` 64
  and no `-a0` property. With the two removed in a scratch run the panic
  is the same.
- **With the tree's own values of `-a0` in place of the plain ones**
  (`sid-count` 16, `sids` of 4 bytes) in a scratch run the check passes,
  and the kernel goes on to W4. With `sid-count` 16 and `sids` of 8 bytes
  it panics at 5.9 s ("AppleT8020DART.cpp:903: REQUIRE failed").
- **Linux (the source W4).** `drivers/iommu/apple-dart.c` has a second
  form of the T8020 DART for these two, `apple,t8103-usb4-dart`: 64
  streams, TTBRs from 0x400. Linux picks it by the compatible of its own
  tree and reads nothing of the DART to tell the two forms apart. The
  patch that added it says: used for the two USB4/Thunderbolt PCIe
  controllers, 64 streams instead of 16, a slightly different MMIO
  layout.

So the kernel holds this DART for one of 16 streams, by something that is
neither a single bit of the two registers nor the two tree values tried.
The likely place is the value of +0x8 as a whole (an identifier that a
table of the driver maps to a count), which a search cannot find: 65536
values, 50 s each. A reading of +0x8 of `dart-apciec0` on a real M1 would
settle it (Q33). The model's DART also has the layout of 16 streams only:
with 64, the TTBRs move to 0x400 (Linux), which is a change of
`dart.rs` for the card that fixes W3.

## Other findings

- **The SPMI timeouts** (R3 of MC6v) are still there: 14 lines by 26 s,
  and 54 in a scratch run to 66 s, one each 2 s, from both controllers.
  The reads are extended reads of slave 0xf that get no acknowledge on
  the second controller, which has no slave in the model, and reads that
  the kernel counts as failed on the first. They no longer hold the boot
  for 50 s (that was I2C), and from 27 s to 65 s they are the only lines
  of the log: the kernel still waits about 40 s there before it starts
  the video encoder. Not fixed in this card.
- **A boot under load can panic for time.** With 22 boots at once on
  helios, 4 of them ended in "Non-monotonic time" (`sched_prim.c:2975`)
  and one in a spinlock timeout, between 21 s and 45 s. With 8 at once,
  none. It says that the guest's clock and its CPUs' progress can part
  under a starved host. Not this card's.
- **The panic text is not always in the panic region** (as MC6v noted):
  the dump must wait about 12 s of host time after the trap.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| `MRF` at the count of +0x2c, bits 15 to 8 | TR | a transfer whose count the kernel writes elsewhere: a gate timeout again |
| `MCNT` bits 15 to 8, the receive count | E (m1n1's names), TR | none seen |
| The root port of `apciec<n>`: identity and capabilities | read on the J293 (macOS 26 there, 13.5 here) | a driver that asks for the two capabilities the model lacks |
| The port block of `apciec<n>` as stored words, events 0 | D | a driver that waits for a bit of the block: a wait behind W3 |
| PARAMS2 bits 15 to 8, the slices | E (the T8110's place), TR | none seen |
| The counts 9, 1 and 3 of slices | ours (the tree's counts) | a kernel that expects the real maximum |
| PARAMS1 bit 31 on `dart-apciec<n>` | TR (MC6v), by the tree's `dart-options` | none seen |

## Risks

- **R1. The committed build stops earlier in kernel time than before**
  (26 s, was 64.8 s). It is further in the chain: the 50 s were a wait.
  But S7, the stop that the card names, is fixed only as far as scratch
  runs show, behind a tree that no commit has.
- **R2. W3 may need more than a value**: the 64-stream layout of the DART
  (the TTBRs at 0x400) is not in the model.
- **R3. `MRF` is new for every guest.** Linux and m1n1 never write +0x2c
  and never mask `MRF` in. The seam tests of the I2C buses (the port
  controllers under Linux) are in `just ci::hv-gate`, which this card did
  not run whole.
- **R4. The idle root ports are on the bus under every boot of the
  machine**, also Linux. The Linux tree of the J274 has no node for the
  two hosts. The PCIe scenario of the hv gate passed (below).

## The runs

All on helios, in `b2768`, the 13.5 boot set, 8 GiB, 8 vCPUs, paused at
the panic trap. The scratch copy has hooks that are in no commit:
properties of the filled tree, bits ored into DART register reads, a log
of each access that no device decodes in a range, and the watchdog's
reset off.

| Run | Build | Result |
|---|---|---|
| `n1` | `next` (`c656a434b`) | the panic path at 64.7 s, 66 lines, 53 SPMI timeouts, 25 gate timeouts of `i2c0` |
| `s1`, `s2` | scratch, `MRF` | W1 at 13.5 and 14.1 s, no gate timeout |
| `s3`, `s4`, `s5` | scratch, `MCNT` | W2 at 26.0 to 28.0 s |
| `s6` | scratch, the idle root ports | W3 at 35.6 s |
| `a`, `b`, `c`, `d`, `e`, `f`, `sa` to `sg` (about 80 boots) | scratch, bits of the two registers | "Hardware config: 16" in every text |
| `g1`, `g2` | scratch, `sid-count` 16 alone | the panic of line 903 at 5.9 and 7.4 s |
| `g3` | scratch, the tree's `-a0` values | W4 at 26.9 s |
| `g5`, `g6` | scratch, `chip-revision` 0x11 | W3 |
| `h1` to `h3` | scratch, no `-a0` property | W3 |
| `i3` | scratch, the `-a0` values, bit 31 | S7 at 65.1 s, 71 lines |
| `i1` | the same, 1 slice | W5 at 66.6 s |
| `j2`, `k2` | the same, the APF lock register reading 1 | W5 with "APF lock (1)" |
| `z3` | scratch of the last fix of #2768, the watchdog hook alone | W3 at 26.7 s, 65 lines |
| `z4` | the same, the RAM disk root of #2756 | W3 at 26.5 s, the memory map names `RAMDisk`, no line of a root |
| `z1`, `z2` | the release build of the same commit, without and with the RAM disk | the trap at the same place, 65 lines; the watchdog resets the machine, no text |

The traces (`t1` to `t4`) with the guest trace on were of no use: under
the trace the guest is slower by a factor of about 5, the order of its
drivers changes, and it does not reach W3.

**The PCIe scenario of the hv gate** (MC6v changed PARAMS1 of the PCIe
ports' DARTs, and this card puts two more devices near them): `cargo test
-p vmlab-hv-tests --test s1_apple
linux_gets_a_lease_and_moves_100_mib_each_way_through_the_broadcom_function_on_the_pcie_host
-- --exact` on the last fix of #2768, with the gate's Linux image of row Z21: 1
passed, exit 0.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests). Both are
checked again after the last commit, with the result in the card's
report beside `just ci::check`. After the runs the scratch copy and the
builds under `b2768` are removed, and no `vmlab-hv` of the work folder
runs. The four files of the boot set (mode 0400, in a folder of mode
0700), the runs with their dumps and the tools stay under
`/home/vmlab/src/stc/b2768`. The runs with the RAM disk read it and its
trust cache in place from `b2756/set`.

What left helios: vmlab-hv's own log lines, counts and times of the
runs, the first line of each panic with its addresses masked and its
build path cut, lines of the kernel's log through the filter, the names
and sizes of tree properties, reg numbers, and the access log of the
model's I2C controllers and DARTs. What left the J293: names, sizes and
counts of tree properties, reg numbers, and the PCI words of one bridge.
No root was used on either machine.

**Three slips, said plainly.**

- **D1.** The log filter of `b2757` did not drop a line with a build
  time: two kernel log lines with the time and day of a build were
  printed into the agent's session (twice, the second time through a
  filter that was repaired wrongly). The filter of `b2768`
  (`tools/ring3.py`) now drops them. Nothing of it is in a commit, the
  worklog or this report.
- **D2.** A `grep` on the J293 that was meant for `chip-id` also matched
  the unique chip identifier of that Mac, and its value was printed into
  the agent's session once. It is in no commit, no worklog entry, no file
  on helios and not in this report. The later readings name each
  property exactly.
- **D3.** The access log of the I2C controllers and the readings of DART
  nodes on the J293 printed values that the guest writes and words of
  tree properties (filter and tunable words) into the agent's session.
  The first commit of W0 on the branch of #2768 held, in its test, a
  register number, a count and a mask as the kernel wrote them. That
  branch is not merged for this reason (card #2775 carries the fixes with
  numbers of ours). One worklog entry of card #2768 names the bits of
  that mask.

## Questions for the operator (MC6w)

- **Q33. A reading of one register of a real M1.** What +0x8 of
  `dart-apciec0` reads on real hardware would likely settle W3. macOS
  gives a user no way to read it. m1n1 on the J293 could (one `read32`
  with the DART's power domain on). Recommended: allow that reading, or a
  reading of the same word from a public m1n1 trace if one is found.
- **Q34. The next card.** Recommended: W3 with Q33's value and the
  64-stream layout of `dart.rs`, then W5 (the lock of `dart-ave` against
  the lock of its address filter), then the chain again. The SPMI
  timeouts as a card of their own: they cost each boot about 40 s.

## Sources read (MC6w)

`DESIGN.md` and `MC6-REPORT.md` (MC6t, MC6u, MC6v) of this repo, the code
of the models (`i2c.rs`, `dart.rs`, `pcie.rs`, `apple.rs`,
`macos_tree.rs`). T2, m1n1 v1.9.9: `src/dart.c`, `src/dapf.c` (the form
of the filter data and the DARTs that have one),
`proxyclient/m1n1/hw/dart8020.py`, `hw/dart8110.py` (`NUM_APFS`, the
names of the parameter registers), `hw/i2c.py` (`MCNT`, `MRF`). W4, Linux
v6.18: `drivers/iommu/apple-dart.c` (the two forms of the T8020 DART),
and the patch series "Apple M1 USB4/Thunderbolt DART support" (the commit
message of its DART patch). The PCI Express base specification, for the type 1 header and
the capabilities. The tree and the registry of the J293 by `ioreg`.
Nothing was copied.

# MC6x: the fixes of MC6w on a clean branch, the lock and protection bits of the DARTs (W5 to W8), the kernel at its root search, and W3 still open

Card #2775, branch `card-2775`, from `next` at `e242932ee`. The section
MC6w above is the report of card #2768, carried here with the commits of
this branch. This section is what #2775 adds. No value that the guest
wrote to a device is in a commit, a test or this text: the tests use
numbers of ours, and a fact about a write is given as a bit name or as a
count.

## The result in short

- **X1. The four fixes of #2768 are written again**, with tests on made-up
  numbers: the I2C receive threshold (`606486b8d`), the idle root port of
  the two type C PCIe hosts (`059c62f7f`), the slice count in PARAMS2
  (`0395a55e2`), PARAMS1 bit 31 on `dart-apciec0` and `dart-apciec1`
  (`13be92884`). No commit of `card-2768` is merged or picked.
- **X2. W3 is open.** The committed build stops at W3 at 26.1 s of kernel
  time, as on #2768. The J293 was read: its tree gives no value that
  moves the check, and about 500 more values of the two registers that
  the kernel reads leave "Hardware config: 16". What was excluded is in
  "W3" below.
- **X3. Four stops behind W3 are fixed**, W5 to W8, each in one commit
  with a test. They were found on scratch builds that pass W3 with the
  tree's own `-a0` values, which is not a fix and is not committed. The
  committed build does not reach them until W3 is fixed.
- **X4. On the scratch build the kernel reaches `IOFindBSDRoot`** at 65 to
  73 s of kernel time, with no panic up to 420 s. It logs its wait on the
  default root match (an `IOMedia` with the content `Apple_HFS`).
- **X5. With the RAM disk root of #2756** the kernel makes the memory
  device and then waits on the same default match: it does not take
  `rd=md0`. MS4, the first user process, is not reached.
- **X6. The PCIe scenario of the hv gate** on this branch, at `b7aa16ef0`,
  with KVM: passed, 1 test, 128.9 s. A Linux guest gets its lease and
  moves 100 MiB each way with PARAMS1 bit 31 set.

## The stops

Times are of the kernel's clock. "Scratch" is a build with hooks that are
never committed: tree properties replaced at the start, the watchdog's
reset off.

| Stop | The panic or state, the place, the time | Cause | Fix | Commit |
|---|---|---|---|---|
| W3 | `dart-apciec<n>`: "Invalid SID count", EDT 64, hardware 16. `AppleT8020DART.cpp` line 2529, 26.1 s | not found | open | none |
| W5 | `dart-ave`, instance 0: the DART lock and the APF lock differ. Line 1567, 67 to 74 s | the kernel takes a DART for locked unless PARAMS2 says that CONFIG has a lock | PARAMS2 bit 1 on a DART of a node with an address filter | `a77dbf883` |
| W6 | `dart-ave`: "DART instance 1 inconsistent lock state". Line 2244, 65.2 s | the second DART of the node did not say the bit | the bit on every DART block of such a node | `a77dbf883` |
| W7 | `dart-ave`: "inconsistent DART/SMMU lock state". Line 2252, 64.9 s | the SMMU block of the node read 0 in its first word | an idle SMMU block that reads bit 21 in its first word | `312856c7a` |
| W8 | `dart-usb0`: access region protection, EDT 1, hardware 0. Line 2538, 73.0 s | `dart-options` bit 1 of the node, PARAMS1 bit 31 clear | PARAMS1 bit 31 on the DARTs of the two USB controllers and on `dart-acio0`, `dart-acio1` | `018de4df9` |
| R1 | no panic. The wait of `IOFindBSDRoot` on the default match, from 65 to 73 s. With the RAM disk: the memory device is made, the wait is the same | the kernel has no `rd` variable although the command line carries `rd=md0` | open | none |

After W8, on the scratch build, up to 420 s: 84 AIC lines unmasked, 4
vCPUs busy and 4 parked, the watchdog served. About 47 SPMI timeouts, one
each 2 s from 21 s, hold the start of the PMU driver until 114.4 s. The
last lines of work are at 126 s, after them only lines of the time sync.
On the committed build at W3: 65 AIC lines, 8 vCPUs started, 5 writes of
the watchdog before 9 s.

## The fixes

- **W5 and W6: the lock of CONFIG.** Bit 1 of PARAMS2 is where m1n1's
  `hw/dart8110.py` names `SUPPORT_REG_LOCK` in the same word of the later
  DART (mark TR). Found by a sweep of the bits of PARAMS2 on a scratch
  build: with the bit the kernel compares the lock bit of CONFIG, which
  the model keeps, with the lock of the address filter, and both are
  clear. `Dart::set_lock`. The machine sets it on every block of
  `dart-aop`, `dart-ave` and `dart-ane`, the nodes of
  `IDLE_DART_FILTER_SLICES`. Test:
  `params2_says_the_lock_of_config_only_on_a_dart_that_is_told_so`.
- **W7: the SMMU block.** The `instance` property of `dart-ave` names
  three blocks: two DARTs and one SMMU, at the third `reg` entry (read on
  the J293, the same in our tree). The kernel reads its first word and
  compares one bit with the lock state of the DARTs. Bit 21 is ours, found
  by a sweep of the 32 bits (mark D). `dart::IdleSmmu`: the first word
  reads the bit, everything else reads 0, no write is kept.
  `map::IDLE_SMMU`. Test:
  `an_idle_smmu_reads_its_state_word_and_keeps_no_write`.
- **W8: access region protection where the tree asks for it.**
  `dart-options` has bit 1 on `dart-usb0`, `dart-usb1`, `dart-acio0` and
  `dart-acio1` as on the PCIe DARTs (read on the J293, the same in our
  tree). PARAMS1 bit 31 on them. Test:
  `the_darts_of_each_usb_controller_say_access_region_protection`. The
  bit changes what a Linux guest reads in PARAMS1 of the USB DARTs: Linux
  reads the page shift and the bypass bit only (`apple-dart.c`), and the
  PCIe scenario above passes.
- **The fourth `reg` block of `dart-ave`** holds the registers of the
  address filter's slice. No device decodes it. The kernel writes six
  words there and reads none, so the block needs no model for the boot.

## W3

Added to "W3: what is known, and what is not" of MC6w:

- **The J293.** `dart-apciec0` has one `reg` block of 16K, `sid-count` 64,
  `sids` of 8 bytes and no `-a0` property. It has two properties that our
  tree lacks: `protection-granularity` (4 bytes) and
  `dart-tunables-instance-0` (72 bytes, three entries). A scratch run with
  both added to the two nodes stops at W3 as before. The registry of the
  J293 holds no register value of a DART.
- **The registers.** Before the panic the kernel reads +0x0 and then +0x8
  of the DART, and nothing that no device decodes. It reads +0x8 only on
  the failing path. All 32 single bits of +0x8, all single bits of
  PARAMS1 but the page shift, the adjacent pairs of PARAMS1, the runs of
  3, 4 and 6 bits and the pattern of two bits one apart in PARAMS1 at
  each place below the page shift, and about 400 values of the low 16
  bits of +0x8 (0 to 0xe3 and the grid of a high byte 1 to 11 with a low
  byte 0 to 15): every text says 16.
- **m1n1's register names** (`hw/dart8110.py`, `hw/dart8020.py`) give the
  T8020 DART no field of a stream count. So the "hardware" count of the
  text may be a constant that the driver picks from something else than a
  register of the DART.
- **Not tried:** the 64 stream layout of Linux's `apple,t8103-usb4-dart`
  as a model (TTBRs from 0x400). The kernel reads no register of it
  before the check, so the layout alone cannot move the check. A traced
  boot did not reach the two DARTs in 800 s of host time: the order of
  the drivers changes under the trace.

## R1: the root

`IOFindBSDRoot` of the open source (`iokit/bsddev/IOKitBSDInit.cpp`,
`xnu-8796.141.3`) reads the boot argument `rd`, makes a memory device from
the `RAMDisk` entry of the memory map, takes that device as the root when
`rd` is `md` and one digit, and else waits on a match: by name when `rd`
is something else, the default (`Apple_HFS`) when `rd` is empty.

Five runs with `root_ramdisk`, with `rd=md0` added by the model and also
given first on the command line: the kernel logs the memory device, and 2
to 3 ms later the wait on the default match. That is the path of an empty
`rd`. A run with `cpus=2` on the command line has 4 vCPUs busy as without
it. So the kernel seems to take no word of our command line at this
point. The layout of the boot arguments (revision 2, 608 bytes of command
line) agrees with the open `boot.h` and with m1n1's `tgtypes.py`. The
cause is not found. The next step is a trace with a `read` trigger on the
command line of the boot arguments, to see whether the kernel loads it.

## The rows (HM4)

| Row | Mark | A wrong value shows as |
|---|---|---|
| PARAMS2 bit 1 is the lock of CONFIG on the T8020 DART | TR for the place (m1n1 names it on the later DART), D for the T8020 | W5 again, or a driver that locks CONFIG and finds it not locked |
| The bit on `dart-aop` and `dart-ane` too | D, by the address filter of the node | a lock panic of that node |
| The first word of the SMMU block, bit 21 | D, one sweep | W7 again, or a later check of the SMMU |
| PARAMS1 bit 31 on the USB and `acio` DARTs | D, from `dart-options` bit 1 | W8 again on the node |

## Risks

- **R-a.** W5 to W8 are reached on scratch builds only. The fix of W3 may
  change what follows it.
- **R-b.** The SMMU block is one word of ours. A driver that uses the
  SMMU, and not only checks it, needs a model.
- **R-c.** The two bits of W5 and W8 are found by sweeps, not read on
  hardware. A real T8020 DART may say more bits in the same words.

## The runs

All on helios, in the work folder `b2775`, 8 GiB, stop mode on.

| Run | Build | Result |
|---|---|---|
| `a1` | the carried fixes, the watchdog hook | W3 at 26.1 s, 65 AIC lines |
| about 40 batches of 6 to 14 boots | scratch, bits and values of the two registers | "Hardware config: 16" in every text |
| `p1`, `p2` | scratch, the two properties of the J293 | W3 |
| `tw1` to `tw3` | scratch, traced | the two DARTs not reached |
| `kb` runs | scratch, the `-a0` values, bit sweeps | W5, W6, W7 found and passed |
| the runs after W8 | scratch, the `-a0` values | no panic to 420 s, the root wait |
| `q2`, `r1`, `r2`, `s1`, `s2` | the same, the RAM disk root | the memory device, the default wait |
| `u1` | the same, `cpus=2` | 4 vCPUs busy |

## F5 step 2, and the handling of the files

`just ci::apple-assets` before the work: exit 0, 38 tests, and `git status
--porcelain` empty. After the work, on `b7aa16ef0`, the last commit with code: exit 0, 38
tests, `git status --porcelain` empty. The boot set and the RAM
disk stayed on helios, in folders of mode 0700. Three slips, none in a
commit, the worklog or this text:

- **S1.** The tool that lists DART accesses printed register values that
  the guest wrote to `dart-apciec0` into the session, one time.
- **S2.** `ioreg` on the J293 printed property words of DART nodes
  (`dart-options`, `sids`, `vm-reserve`, `instance`, `reg`, the tunables)
  into the session. The card allows these readings. None is an identity
  value.
- **S3.** A tail of the kernel log printed IPv6 link-local addresses that
  come from the model's own MAC addresses.

## Questions for the operator (MC6x)

- **Q1.** W3 needs a fact that neither the J293's registry nor a sweep
  gives. A read of the DART's registers on the J293 needs m1n1's proxy on
  that Mac, or a kernel extension. Is one of them allowed?
- **Q2.** R1: may the next card trace the kernel's loads of the command
  line (addresses and values of our own bytes only)?

## Sources read (MC6x)

- XNU `xnu-8796.141.3`: `iokit/bsddev/IOKitBSDInit.cpp`,
  `pexpert/gen/bootargs.c`, `pexpert/pexpert/arm64/boot.h`,
  `osfmk/arm/arm_init.c` (T3).
- m1n1: `proxyclient/m1n1/hw/dart8110.py`, `hw/dart8020.py`,
  `tgtypes.py`, `hv/__init__.py`.
- The device tree of the J293, by `ioreg -p IODeviceTree`.

# MC6y: the kernel read an empty command line because the boot stage wrote it at m1n1's place; with it at +108 the kernel takes `rd=md0` and mounts the RAM disk, and the next stops are the AES accelerator (built) and a wait before the first user process (MC6x Q2)

Card #2776. Base: `next`. The fixes are on this branch. The root step was
run first on a scratch build: the code of card #2775 (the tree of its
branch at `c5ee376b0`, taken with `git archive` into `b2776` on helios)
plus this branch's diff, with the scratch hooks of #2775 that pass its
open stop W3. After #2775 came into `next` it was merged from there, and
on the leader's order the boot stage passes W3 itself (V3y, F7 below).
The last runs are of the **real build** of this branch, with no scratch
hook: it reaches "BSD root: md0" and the watchdog resets it at 67.3 s
(Y4).

By V6 and MD10 this section holds names, sizes, counts, offsets, times
and lines of the kernel's own output. No Apple binary was disassembled or
changed (MD2, MD3). No setting turns a check of the guest off (ST5).

## The result in short

- **F1. The cause.** The boot arguments had the command line at +112.
  That is where m1n1's structure has it: m1n1 holds the command line in
  a union with 64-bit words, so C aligns it to 8. The published kernel's
  structure (T3, `pexpert/pexpert/arm64/boot.h` of `xnu-8796.141.3`) has
  `CommandLine` as an array of bytes right after the 32-bit
  `deviceTreeLength` at +104, so the kernel reads it at **+108**. It
  read four bytes of zeros first: an empty command line. No policy of
  the guest ignores the command line, and no property of `/chosen`
  stands in for it.
- **F2. Why the rest agreed.** The 608 bytes end at +716 in the
  kernel's structure and at +720 in m1n1's, and the 64-bit `bootFlags`
  after them is 8-aligned, so it is at +720 in both, and
  `memSizeActual` at +728. Every field but the command line was right,
  which is why the kernel booted with the wrong layout.
- **F3. The fix** (`38e2afe77`): `BootArgs::encode_for_kernel` writes
  the command line at +108, and the boot stage of a kernel collection
  uses it. m1n1's layout stays for the m1n1 path (`encode`). The test
  kernel of F1 read +112 too and reads +108 now (`e3cd3c189`,
  `fb828fb91`).
- **F4. Confirmed by a run** (scratch): with the fix and the RAM disk
  root the kernel makes the memory device and logs "BSD root: md0,
  major 3, minor 0" at 64.4 s, where the build before logged the wait on
  the default root match. APFS is called for the root, finds the
  container on `md0` and mounts the volume `md0s1`.
- **F5. Two more stops fixed**, Y1 and Y2 below: the AES accelerator,
  which had no model, and its DMA through `dart-sio`.
- **F6. MS4 is not reached.** After Y2 the kernel of the scratch build
  has no panic up to 299 s of its own time and logs no line of launchd.
  It waits: stop Y3, open.
- **F7. The real build passes W3** (the leader's order of 2026-12-18,
  `9f36f6376` and `74c43c46a`). The fills have a new class, V3y: on
  `/arm-io/dart-apciec0` and `/arm-io/dart-apciec1` the boot stage
  writes `sid-count` as 16 (`macos_tree::STREAM_ID_COUNT`), the count
  that the kernel's panic of W3 names as the hardware's, a value of ours
  marked TR until the J293 is read (the leader's Q36). With the count
  alone the driver stopped on a check of its own (Y5), so V3y also
  writes `sids` as the node's own `sids-a0`: the file has the list in
  the form of that count there, beside a `sid-count-a0` that is 16 on
  both nodes (checked on helios as a yes or no). No byte of the list is
  in the repo.
- **F8. The real build reaches the root step.** With no scratch hook it
  logs "BSD root: md0, major 3, minor 0" at 64.67 s and APFS starts on
  the container of `md0`. At 67.3 s the watchdog resets the machine
  (Y4). That is the stop of the real build now.

## The stops

Times are the kernel's own log times. The runs of Y1 to Y3 are scratch
runs. Y5 and Y4 are of the real build.

| Stop | What and where | Time | Fix | Commit |
|---|---|---|---|---|
| The command line | no word taken: `rd=md0` and `cpus=2` without effect (MC6x) | 65 to 73 s | the command line at +108 | `38e2afe77` |
| Y1 | panic in `kernel_task` (pid 0): `AppleS8000AESAccelerator::_enableAES: DPA has not been seeded!`, `AppleS8000AES.cpp:400`, 5 s after the root is mounted | 69.6 s | a model of the AES accelerator (the design below) | `1c707fdce`, `0590e8083` |
| Y2 | panic of the DART driver: "dart-sio: DART(DART) error: SID 1 TTBR invalid exception on read", `AppleT8020DART.cpp:1439` | 64.4 to 65.4 s | the stream enabled from power-on, and the DMA through the tables as they are | `a8b79a92a`, `8a155ecf1` |
| Y3 (open, the last stop of the scratch build) | a wait: no panic, no line of launchd, the last new driver lines at 113 s | to 299 s | none | |
| W3 (of MC6x) | panic of the DART driver of `dart-apciec<n>`: the count of stream ids of the tree differs from the hardware's | 26.1 s in MC6x | V3y: `sid-count` as 16 (TR) | `9f36f6376` |
| Y5 | panic of the DART driver of `dart-apciec1`: `AppleT8020DART.cpp:903: REQUIRE failed`, after a log line of the driver that names an invalid group of stream ids | 4.4 s | V3y: `sids` as the node's own `sids-a0` | `74c43c46a` |
| Y4 (open, the stop of the real build) | the second watchdog set expires and the machine resets, 2.6 s after "BSD root: md0" | 67.3 s | none here: a PMU that answers on SPMI (card #2755), or a decision | |

State at Y3 (run `ae3`): the root `md0` mounted at 67.1 s, 84 lines of
the AIC unmasked as in MC6x, vCPU 0 busy (46 G instructions), vCPUs 1 to
3 with work, 4 parked. The AES command ran once. The kernel's log after
the mount holds only driver lines: the USB device controllers, two
network interfaces `anpi0` and `anpi1`, the time sync lines, and at 105
to 113 s the RTC and the watchdog driver ("configured ... to monitor
userspace").

**A stop that the scratch build hides (Y4, open).** The kernel sets the
second watchdog set to 60 s at 6.4 s of the machine's counter and does
not write it again until its watchdog driver starts at 113 s. The set
expires at 66.4 s with `RESET_EN`. The scratch build has the reset
turned off to read panics (the hook of #2775, in no commit). The real
build shows it (run `rb2`): the kernel sets the alarm at 7.3 s, the set
expires at 67.3 s, the machine resets, and the second boot runs without
a panic to 129.6 s, inside the SPMI waits. No change of the watchdog
is made here: an alarm that the guest set must fire (ST5). The time between is the wait on the SPMI timeouts
(about 47 of 2 s each, from 21 s to 114 s, MC6v R3 and MC6x): with the
PMU answering the driver would start early and serve the watchdog.

## The trace of the command line

The card asked for the register method. The cause came out of the two
structures before a trace was needed, so the run is the proof:

1. *Read*, T3: `boot.h` of the published kernel. `Revision` and
   `Version` are 16 bits each, both 2 for the revision with
   `bootFlags`; the command line has 608 bytes; no `#pragma pack` and
   no packed attribute. By the C rules an array of `char` has the
   alignment 1 and follows the 32-bit length at +104 with no padding.
2. *Read*, T2: m1n1's `src/xnuboot.h`. Its command line is the first
   member of a structure inside a union whose members hold 64-bit
   words, which aligns the union to 8: +112. Our writer and its test
   ("the union after the 32-bit size is 8-aligned too") followed m1n1.
3. *Measured*, scratch, the same build and boot set but for the one
   offset: at +112 the kernel waits on the default root match (MC6x);
   at +108 it logs "BSD root: md0" (run `rd1` and each run after it).

What the kernel does with the words is T3 (`PE_parse_boot_argn` reads
`PE_boot_args()`, the `CommandLine` of the structure that `x0` named,
copied at the entry): nothing between the structure and the parser
filters a word on this path.

A note on m1n1: the layout of its C structure differs from the kernel's
in this one field, so m1n1 on a real Mac reads iBoot's command line four
bytes late. Our m1n1 path keeps giving m1n1 the command line where m1n1
reads it.

## The design: the AES accelerator (Y1)

`/arm-io/aes` of the J274's tree is `aes,s8000` with two `reg` blocks,
one interrupt (625) and an `iommu-parent` that is the child `mapper-aes`
of `dart-sio`, whose `reg` is 1: stream 1. The machine had nothing at
the node, so its status read 0.

*Measured* in scratch runs, with a hook that gives a read of an address
that no device decodes a value of ours, and a log of the accesses
(offsets and counts; the written values stayed on helios and are in no
commit and not here):

- The kernel reads +0x0c of the first block 179 to 193 times and then
  panics with the text of Y1. With bits 7 to 13 set it goes on. A sweep
  of 32 runs, each with one bit cleared: clearing any of bits 7 to 13
  brings the panic back, clearing any other bit does not (the run for
  bit 16 did not reach the step and says nothing).
- Then it writes +0x1c, +0x20 and +0x08 once each, and 14 words to
  +0x200. Grouped by the opcodes of m1n1's `hw/aes.py` they are six
  commands: SET_KEY of a key of the hardware with no key words, SET_IV
  with four words, CRYPT with three words (an upper word
  that is 0, a source, a destination), BARRIER, GET_IV with one word,
  and BARRIER with the interrupt bit. The word after GET_IV is a bus
  address two pages from the source.
- With nothing behind the FIFO the kernel then waits: no panic to
  199 s.
- The second `reg` block is read four times at +0 before all this and
  reads 0. It has no model and the kernel goes on.

The model (`vmlab-hv-devices`, `apple/aes.rs`, with `aes/cipher.rs`):

- Registers by T2: CONTROL at +0x08, the interrupt status at +0x18 and
  its enable at +0x1c, the FIFO status at +0x24, the command FIFO at
  +0x200. The status at +0x0c says bits 7 to 13 from power-on
  (*measured*). +0x20 keeps its word and has no meaning in the model.
- The commands of T2 with their fields. A software key is 16, 24 or 32
  bytes. GET_IV writes the slot's IV at the address of its one word
  (*inferred* from the count of words and the kind of the word; m1n1
  names the opcode only).
- The cipher is AES of FIPS 197 with ECB, CBC and CTR of SP 800-38A,
  written from the standards and checked against their vectors.
- **The keys of the hardware are keys of ours** (UID, GID0, GID1: a
  text of ours with the selector in its first byte). The keys of a Mac
  are in no file and in no source. What this machine encrypts with one
  matches no Mac: anything that a real Mac wrapped with its keys cannot
  be unwrapped here, and that will show as a refusal of the guest, not
  as a fault of the model (R1).
- BARRIER with its bit sets FLAG; the line (625) is high while a status
  bit is enabled.

## The design: the DMA of a device behind a DART that the kernel sets up (Y2)

Two things about `dart-sio` came out of Y2, both from the order of the
kernel's accesses (offsets and flags only):

- The kernel clears the TTBRs of streams 0, 1, 2 and 15,
  invalidates all streams, sets translate in the TCRs of streams 0 to
  2, then writes a valid TTBR 0 for stream 1. It **never writes
  STREAMS_ENABLE** (+0xfc). Our DART translates a stream only when that
  register says it, as Linux leaves it (W4: Linux writes every stream
  there at probe). So the register must say the stream before the
  kernel runs. The model's `dart-sio` says stream 1 from power-on
  (*inferred*; whether iBoot or the reset value gives it on a Mac is
  not known). The TCR still decides.
- The kernel **maps its buffers and invalidates nothing**. That is
  allowed: a TLB holds no entry for a page that was not mapped, and
  walks the tables for it. A window of our DART serves the TLB of the
  last invalidation, which is what Linux keeps current. A device behind
  a stream that the 13.5 kernel sets up must walk the tables at each
  access: `Dart::dma_read` and `Dart::dma_write`, which the AES uses. A
  page that does not translate is reported in the DART's error
  register.

Both will hold for every device that gets a model behind a DART under
this kernel (the first is `dart-sio` stream 1; the display's DARTs are
left by the boot stage and already enabled).

## The tests

- `the_kernel_reads_the_command_line_right_after_the_length_of_the_tree`
  (`boot_args.rs`): the command line at +108, zeros there in m1n1's
  layout, every other field equal in both, the longest command line.
- The two tests of the stage (`kernel_collection/tests.rs`) read the
  command line at +108 of the boot arguments in RAM.
- `the_test_kernel_finds_the_boot_arguments_...` (`s1_apple_macos`):
  the test kernel prints the command line from +108, on the emulator.
- Nine tests of the AES model (`aes/tests.rs`): the vectors of FIPS 197
  and SP 800-38A, a software key in CBC with GET_IV, the three keys of
  the hardware, the barrier and its line, the FIFO stopped and started,
  what the model refuses, reset and snapshot.
- Two tests of the DART (`dart/tests.rs`): a stream enabled at power-on
  translates once its TCR says so, and a DMA through the tables sees a
  mapping that no invalidation followed.
- `the_aes_accelerator_encrypts_through_its_stream_of_dart_sio_and_raises_its_interrupt`
  (`apple/tests.rs`): the assembled machine, tables in RAM, no
  invalidation, no write of STREAMS_ENABLE, the AIC line.
- `the_darts_of_the_pcie_controllers_get_the_stream_id_count_of_the_kernel`
  (`macos_tree/tests.rs`): V3y on a made-up tree, the count and the
  list on the two nodes, a DART of another name untouched, a node
  without `sids-a0`, a node without the two properties.

Every number in the tests is ours or a vector of a public standard. At
the tip the tests use other slots, keys, lengths and modes than the
kernel's command. **One commit of the history does not** (`1c707fdce`,
the first commit of the AES tests): a CRYPT word and a SET_IV word of
its snapshot test have the same slot and length fields as words of the
kernel's command. They were written from the model's design and not
copied from the trace, the fields are small enumerations (two key slots,
four IV slots, the least length), and `638cc62d3` changed them; the
commit is pushed and stays in the history. For the leader: this is the
kind of finding that blocked #2775.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| The command line at +108 | T3 (the structure), *measured* (the run) | none seen |
| The status bits 7 to 13 of the AES | *measured*, by sweep | a later driver state that reads other bits |
| The AES commands and registers | T2 | a command the kernel sends that m1n1 does not name: `UNKNOWN_COMMAND` in the log |
| GET_IV writes the IV at its word | *inferred* | a kernel that compares the IV: a failure after the command |
| The keys of the hardware | ours | anything wrapped by a real Mac: a refusal of the guest (R1) |
| Stream 1 of `dart-sio` enabled at power-on | *inferred* | none seen |
| DMA through the tables at each access | E (the rule of a TLB) | a kernel that unmaps without an invalidation and expects the old page: none known |

## Risks

- **R1. Keys of ours.** The kernel's first command encrypts with a
  key of the hardware. What it does with the result is not
  known. If a later step compares it with something a real Mac made
  (a wrapped key in a file of the restore image, the SEP), the guest
  will refuse there. No such refusal is seen up to 299 s.
- **R2. The real build stops at the watchdog** (Y4), 2.6 s after "BSD
  root: md0". Y1 and Y2 lie after that time (69.6 s and later in the
  scratch runs), so their fixes are proven by unit tests and by scratch
  runs only, not yet by a run of the real build.
- **R3. The count of V3y is ours** (TR). If the J293 reading shows
  another count, or a register that gives the kernel the count of the
  file, the rows go and the DART model changes. Until then the two
  DARTs of the PCIe controllers say 16 streams where the file says
  more. Both are DARTs of controllers that the machine does not have.
- **R4. The watchdog (Y4)** resets the real build at 67.3 s.
- **R5. A snapshot** of an apple machine from before this card has no
  section of the AES. The device is among the nodes that a restore
  takes as new.

## The runs

All on helios, in `b2776`, the 13.5 boot set, 8 GiB, 8 vCPUs, the RAM
disk and its trust cache read in place from `b2756/set`. Scratch build:
the tree of `card-2775` plus this branch's diff plus the hooks of #2775
(the tree's `-a0` values past W3, the watchdog's reset off, a value for
a read that no device decodes, the access log) and one more of this
card, a log of the writes in a range to a file on helios.

| Run | Build | Result |
|---|---|---|
| `rd1` | scratch with `38e2afe77` | "BSD root: md0" at 64.4 s, APFS mounts `md0s1`, Y1 at 69.6 s |
| `ab1` | the same, access log of the AES blocks | 191 reads of +0x0c, then Y1 |
| `ab2` | the same, all bits at +0x0c | the register writes and 14 FIFO words, then a wait to 199 s |
| `sw0` to `sw31` | the same, one bit of +0x0c cleared each | bits 7 to 13 needed |
| `wl1` | the same, the write log | the six commands, by name |
| `ae1`, `ae2` | scratch with the AES model, then with the stream enabled | Y2 at 64.4 and 65.4 s |
| `ae3` | scratch with the DMA through the tables, 300 s | no panic to 299 s, the AES command ran, Y3 |
| `rb1` | the real build at `9f36f6376` (`sid-count` alone), RAM disk root | no W3 text, Y5 at 4.4 s |
| `rb2` | the real build at `74c43c46a` (V3y whole), RAM disk root, 130 s | no panic, the watchdog resets the machine at 67.3 s (Y4), the second boot to 129.6 s |
| `rb3` | the same, 67 s | "BSD root: md0, major 3, minor 0" at 64.67 s, APFS called for the root, no panic, no reset yet |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work (38 tests), on the first
pushed commit of this branch. Both are checked again after the last
commit, with the result in the card's report beside `just ci::check`.
The four files of the boot set are copies in `b2776/set` (mode 0400, in
a folder of mode 0700). After the runs the scratch copies and the builds
under `b2776` are removed, and no `vmlab-hv` of the work folder runs.

What left helios: vmlab-hv's own log lines, counts and times, the first
line of each panic with its addresses masked and its build path cut, and
lines of the kernel's log through the filter of #2775 (addresses masked,
a line with a date or a version dropped). Five slips, none in a commit,
the worklog or this report:

- **S1.** Lines of the kernel's log of the APFS mount carried the name
  of the RAM disk's volume into the session once. The later calls cut
  it.
- **S2.** The same lines carried two IPv6 link-local addresses made
  from the model's own MAC addresses (the slip S3 of MC6x again).
- **S3.** A count of the DART's log lines printed two small values
  that the kernel wrote to TCRs of `dart-sio`, and a relation check
  printed the low 14 bits of two bus addresses of the AES command.
- **S4.** A listing of three nodes of the filled tree (`aes`, `sio`,
  `dart-sio`) printed their small property words (register blocks,
  interrupt numbers, phandles, option words) beside the names and
  sizes.

- **S5.** A look at the watchdog's lines of vmlab-hv's own log, to see
  the reset of `rb2`, printed four of its trace lines, with the values
  that the kernel wrote to three registers of the watchdog.

## Questions for the operator (MC6y)

- **Q37. The next card.** Recommended: one card for Y3, by the guest
  trace on vCPU 0 during the wait (what it loads and which devices it
  polls after 113 s), together with Y4: the SPMI wait that lets the
  watchdog expire at 67.3 s. Y4 comes first: it is the stop of the real
  build. Recommended for Y4: the PMU on SPMI (card #2755), so that the
  kernel's watchdog driver starts before the alarm, and no change of the
  watchdog.
- **Q38. The keys of the hardware.** The model's are ours (R1). If a
  step of the restore system needs a result that only a real Mac's keys
  give, that is a design question of its own. Nothing asks for it yet.

## Sources read (MC6y)

`DESIGN.md` and `MC6-REPORT.md` (MC6u, MC6v) of this repo, the card and
worklog of #2775, the boot stage and the models (`boot_args.rs`,
`kernel_collection.rs`, `apple.rs`, `dart.rs`, `dart/window.rs`,
`wdt.rs`). T3, the XNU source, for facts only:
`pexpert/pexpert/arm64/boot.h` (the structure of the boot arguments).
T2, m1n1: `src/xnuboot.h` (its structure), `proxyclient/m1n1/hw/aes.py`
(the registers and the command words of the AES) and
`proxyclient/experiments/aes.py` (the words that follow each command);
the two Python files say GPL-2.0-or-later in their headers, and were
read for facts only. FIPS 197 and NIST SP 800-38A. Nothing was copied.

# MC6z: the SPMI controller word, four stops behind it (Y4 to Y8), the wait after the root mount (Y3) fixed by the barrier register of the AES accelerator (Y9), and launchd started on the committed build (MS4), where it dies (Y10)

Card #2778, branch `card-2778`, from `next` at `3ceb93c03`. No value that
the guest wrote to a device, and no string or byte of an Apple file, is in
a commit, a test or this text: the tests use numbers of ours, and a fact
about a write is given as a bit name, an offset or a count. The structural
numbers that the tests need (an offset, a bit, a line number) have their
source beside them.

## The result in short

- **Z1. Six stops are fixed**, each in one commit with a test: Y4
  (`6f668483b`), Y5 (`b64408172`), Y6 (`0285adb9e`), Y7 (`6fc210c22`), Y8
  (`6def60c62`), Y9 (`5eecda778`). The table is in "The stops".
- **Z2. The wait of Y3 is fixed by Y9**: after the barrier interrupt of
  the AES accelerator the kernel reads +0x30 of that block, and goes on
  only when it reads the bits of the BARRIER command that raised the
  interrupt. The bootstrap thread waited behind that operation. The AES
  model came into this branch with the merge of `next` (#2776), and the
  register is built in it.
- **Z3. MS4 is reached on the committed build.** Commit `5eecda778`, built
  with no hook, RAM disk root (run `r3`): the kernel prints the line of
  `load_init_program` for launchd at about 9.6 s of kernel time and starts
  pid 1, launchd. A build with the logging hooks shows its returns to EL0.
- **Z4. Stop Y10 is open**, behind MS4: launchd dies by signal 4 and the
  kernel panics (`initproc failed to start`) at about 10.2 s. What is
  known is in "Y10".
- **Z5. W3 does not stop this boot.** With the RAM disk root the kernel
  reaches launchd before the 26 s at which the committed build stopped at
  W3 (MC6x X2). W3 itself is unchanged.

## The stops

Times are of the kernel's clock on the scratch build, RAM disk root, 8
vCPUs, emulated.

| Stop | Time | What the kernel does | Cause | Fix |
|---|---|---|---|---|
| Y4 | 9.2 s (was 65 s) | every SPMI command runs into its timeout, the watchdog driver starts late and the real build resets at 66 s | the kernel unmasks the controller's lines in the seventh word of the interrupt areas, the model had them in the ninth | `CONTROLLER_LINE = 192` in `apple/spmi.rs`: the `interrupts` of the controller nodes of the J274 tree and of the J293 registry start at line 192 |
| Y5 | about 9 s | one thread reads +0x0 and +0x8 of the second `reg` block of an SPMI controller in a loop (1.4 M reads each second) | no device at the second block: it is a second queue, and the kernel takes replies while its status does not say "receive FIFO empty" | `spmi::SecondQueue`: the status says both FIFOs empty, writes are dropped |
| Y6 | about 9 s | after its link timeout a thread reads +0x30 of the LTSSM block of PCIe port 1 in a loop | a sweep of the 32 single bits: bit 12 alone ends the loop, and the kernel then logs that the tracer is empty | `pcie::Ltssm` at the `reg` index 7, 12 and 17 of `apcie` |
| Y7 | 9.0 s | panic: link training timeout of port 1 (the port of the tree's xHCI node) | the link of a port that the tree gives a device stays down | an xHCI with no device behind port 1 (`map::APCIE_XHCI_PORT`) |
| Y8 | 9.2 s | the same panic for port 2 (the port of the tree's Ethernet node) when the description has no NIC | as Y7 | under a kernel collection the Broadcom function is behind port 2 with no cable |
| Y3 | 9.65 s | the root is mounted, then no line of launchd and no return to EL0 in 60 s, every vCPU idle | Y9 | Y9 |
| Y9 | about 9 s | the AES driver acks the barrier interrupt, reads +0x30 once and never writes again | the model had no register at +0x30 | `aes::BARRIER_TAG`: the bits of the last BARRIER with the interrupt bit, below that bit |
| Y10 | 10.2 s | pid 1 dies by signal 4, panic | open | open |

## Y9: the barrier register of the AES accelerator

*Measured* on the scratch build with a hook that prints the offset of each
access and the opcode of each command, no value:

- The driver runs one operation: SET_KEY with a key of the hardware,
  SET_IV, CRYPT of one block, BARRIER, GET_IV, BARRIER with the interrupt
  bit. The model runs all of it and raises the line.
- The driver reads the interrupt status, acks `FLAG`, reads +0x30 one
  time, and then nothing in 30 s.
- With +0x30 reading the low bits of the BARRIER that raised the
  interrupt, the driver stops the device and starts its next operation,
  whose barrier has other low bits. With +0x30 held at the first value the
  second operation stalls in the same way. With a value that matches no
  barrier the driver reads +0x30 in a loop.
- With the register latched per barrier (below), the driver ran 24
  operations in 60 s and the bootstrap thread went on to launchd.

The change (`5eecda778`, `apple/aes.rs`): the state has `barrier_tag`,
which a BARRIER with `BARRIER_IRQ` sets to its bits below that bit
(`BARRIER_TAG_BITS`) and which `BARRIER_TAG` (+0x30) reads. A reset clears
it, a snapshot keeps it, and a snapshot from before the register restores
with 0. The test uses tags of ours. The first proof was a scratch hook on
the tree of #2776. The proof of the commit is run `r3`.

The width of the field is *inferred*: every bit below the interrupt bit.
m1n1 (`hw/aes.py`) names the interrupt bit of BARRIER and no register at
+0x30.

How the cause was found: a dump of the guest's RAM at 30 s through the
emulator's own process, a scan for chains of frame records, each return
address named by the kext it is in and, in the kernel, by the nearest
exported symbol. No instruction was read. The bootstrap thread sleeps in
the platform function that `IOSecureBSDRoot` calls (`SecureRootName`,
XNU `IOKitBSDInit.cpp`), and the start of the AES driver calls the same
platform kext, which calls back into the crypto family. A chain of a page
can hold frames of an earlier call, so the chain alone was no proof. The
proof is the run with the register.

## Y10: launchd dies

Scratch run with a hook that prints the cause of each exception from EL0
and the call number in x16 (the public tables of XNU):

- Page faults of the loader's own pages, `mprotect` (74), two Mach traps
  (-28, -26), `thread_selfid` (372), one machine dependent call,
  `shared_region_check_np` (294).
- Then one undefined instruction in the loader's image. The word that the
  emulator names in its warning is a fixed trap word, so the loader stops
  on purpose. It is not an instruction that the emulator lacks.
- No `open` comes before the trap, so the loader did not go on to look
  for a shared cache file.
- The kernel logs that `vm_shared_region_start_address` failed for pid 1.
  The J293 logs the same call for its launchd with a result.

Candidates, not tested: what the kernel gives the process at exec (the
`apple` strings, the commpage, a CPU capability that the loader checks),
or a result of one of the calls above.

## Risks

- **R1.** `next` with #2776 is merged into this branch (`cf7a4270f`). The
  one conflict was the end of this file, and both sections are kept.
- **R2.** The SPMI notify line: the Asahi Linux driver
  (`spmi-apple-controller.c`) and the public pages describe a later
  generation with other lines. A Linux guest whose tree gives the
  controller an interrupt sees line 192 now.
- **R3.** The xHCI behind port 1 is seen by every guest of the `j274`
  machine, also Linux. Its IDs are those of QEMU's xHCI (mark D), not of
  the Mac's part.
- **R4.** The Broadcom function without a cable has a MAC of ours
  (`UNPLUGGED_ETHERNET_MAC`) and exists only under a kernel collection.

## Slips in the handling of Apple material

Each one stayed in the session of this card. None is in a commit.

- **S1.** Masked kernel log lines of the guest and some reply words of the
  model were printed in the session during the SPMI work, with register
  addresses that the kernel used on the PMU.
- **S2.** A part of the J293's own boot log around its image verifier was
  printed with a build date and a version in it.
- **S3.** Two worklog entries of the card name small values of the AES
  barrier test.

## The runs

Scratch tree up to `z5`: `origin/card-2776` (`795ab127c`) plus the diff
of this branch plus hooks, built to `b2778/target-s` on helios. From `r1`
on: the commit of this branch. Folders under
`b2778/runs`.

- `y1` to `y13`, `s*`, `sl0` to `sl31`: Y4 to Y8 and the sweep of Y6.
  `y13`: the RAM dump (removed at the end of the card).
- `z1`, `z2`: the AES accesses, 40 s and 30 s, no return to EL0.
- `z31`, `z3100`, `z3101`: three values at +0x30.
- `z4`: the latched register as a hook, 60 s: launchd, then the panic of
  Y10.
- `z5`: the exceptions from EL0.
- `r1`: `5eecda778` with the logging hooks and the scratch pass of W3,
  30 s: launchd, Y10.
- `r2`: the same without the scratch pass of W3, 40 s: launchd, Y10.
- `r3`: `5eecda778` with no hook, 40 s: launchd, Y10. The run of Z3.

## Questions for the operator (MC6z)

- **Q1.** Answered by the merge of #2776: Y9 is built in this branch.
- **Q2.** Y10: may the next card read which check of the loader fails, by
  the loader's public source (dyld is open source) and the calls it makes,
  with no decode of the binary?

## Sources read (MC6z)

- XNU `xnu-8796.141.3`: `bsd/kern/bsd_init.c`, `bsd/kern/kern_exec.c`,
  `iokit/bsddev/IOKitBSDInit.cpp`. The call numbers of Y10 are those of
  `bsd/kern/syscalls.master` and `osfmk/kern/syscall_sw.c`, named from
  memory and not read again in this card.
- m1n1: `proxyclient/m1n1/hw/spmi1.py`, `hw/aes.py`, `src/pcie.c`.
- Asahi Linux: the SPMI page of the documentation,
  `drivers/spmi/spmi-apple-controller.c`.
- The J274 device tree of the boot set and the registry of the J293
  (`ioreg`), for the SPMI `interrupts` and `reg` and the `apcie` `reg`
  indexes.

# MC7a: the first program of macOS runs (MS4): its loader switches its memory through SPRR from EL0, and the model had that undefined (Y10), with three more stops behind it (Y11 to Y13); the restore system of the RAM disk now waits for NVRAM and for its storage

Card #2780. Base: `next` at `883650665` (with #2776). **Card #2778 was
not in `next`** when this card ran, and its worker committed Y9, the
barrier register of the AES model, on its own branch during this card
(`5eecda778` of `card-2778`, its review finding F1). So this branch does
not commit Y9 a second time. Every run of this section is of the tree of
`card-2778` at `5eecda778` (taken with `git archive` into `b2780` on
helios) plus this branch's diff: that sum is what `next` holds once both
branches are merged, and "the real build" below means it, with no
scratch hook. The four fixes of this branch are in the CPU model and
need nothing of #2778 to build or to pass their tests.

By V6 and MD10 this section holds names, sizes, counts, offsets, bit and
field numbers, times and lines of the guest's own output. No Apple
binary was disassembled or changed (MD2, MD3): the loader's functions
are named from its own symbol table and from the published source of
dyld, and what it did is read from our model's trace (addresses, loads,
register accesses, call numbers). No setting turns a check of the guest
off (ST5).

## The result in short

- **G1. Y9 passes on the real build.** Run `r1` (the tree of `card-2778`
  with its Y9 commit, no hook): the wait behind the AES operation is
  gone, pid 1 starts, and the run ends in the panic of Y10.
- **G2. Y10 is a fault of our CPU model, not B4.** The RAM disk holds no
  shared library cache (MU21 below), so the failure of
  `shared_region_check_np` is the normal case of the first process: the
  published loader takes it and goes on (`dyld/dyldMain.cpp`,
  `handleDyldInCache`). The next step of the published `start` makes the
  loader's allocator writable (`lsl/Allocator.h`, `makeWriteable`), and
  it does so through TPRO when the kernel put `dyld_hw_tpro` into the
  strings of the process (`bsd/kern/kern_exec.c`). The 13.5 loader finds
  that string, loads one byte of the kernel's shared page three times
  (+0x10c, a field that the published headers do not name), and then
  reads `SPRR_PERM_EL0` at EL0. The model made every SPRR name undefined
  at EL0, so pid 1 took an undefined instruction in `start` and the
  kernel panicked. The trap word that MC6z names for Y10 is the kernel's
  own panic trap (`TRAP_DEBUGGER` of `osfmk/kern/debug.c`), not a word
  of the loader.
- **G3. Four fixes, each with a test** (Y10 to Y13 below): EL0 reaches
  `SPRR_PERM_EL0`; the counter alias reads at EL0; and under a lock bit
  of `SPRR_CONFIG_EL1` the permission registers take the two writes that
  the kernel makes from EL2.
- **G4. MS4 is reached on the real build.** Runs `r2` (150 s) and `r3`
  (300 s): the console has `load_init_program: attempting to load
  /sbin/launchd`, pid 1 runs to the end of the run with no panic and no
  reset, launchd logs its boot tasks, and it starts more programs:
  `xpcproxy` and `syslogd` as pid 3 and the restore daemon of the RAM
  disk as pid 4 (`restored_external`), which sets sysctls, runs two children that exit
  with status 0 (`/sbin/mount_tmpfs`, a firewall helper) and opens two
  listening sockets. `MS4-REPORT.md` has the pass line.
- **G5. The last stop is a wait, Y14, open.** The restore daemon waits
  for the IOKit resource `IONVRAM` (40 lines in 300 s) and then prints a
  line that it waits for the NAND service (28 times). The machine of the
  runs has no disk and no NVRAM. Nothing panics.

## The stops

Times are the last time of the kernel's log at the stop. Y10 is of the
real build. Y11 to Y13 were found on the scratch build (the same code
plus hooks that print our model's own events) and each fix was then run
on the real build.

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| Y10 | 11.3 s | pid 1 dies by a signal in the loader's `start`, the kernel panics "initproc failed to start" | The loader reads `SPRR_PERM_EL0` at EL0 for its TPRO switch. The model had the name undefined at EL0 | `2009af16e` |
| Y11 | 9.2 s | pid 1 dies in `mach_absolute_time`, after the first `open` of the loader's `ignite` | The published `mach_absolute_time` of a program reads `ACNTVCT_EL0` (`S3_4_C15_C10_6`) where the kernel's shared page says `USER_TIMEBASE_NOSPEC_APPLE`. The model served that encoding at EL1 and EL2 only | `428b416a2` |
| Y12 | 11.4 s | after `ignite` returns, a store of the loader takes a permission fault, pid 1 dies | After a wait of the thread the kernel's guarded code writes `SPRR_PERM_EL0` with the TPRO field read-only, then the kernel writes the thread's own value from EL2, not guarded, under the lock bit 4. The model dropped that write | `62a480722`, then `dab4642ba` |
| Y13 | 11.5 s and on | pid 1 never leaves its loader: `getfsstat64` returns 2 without a buffer and EFAULT with one, 4 million times in 240 s (`FileManager::reloadFSInfos` retries for ever) | The buffer is in the loader's TPRO memory. Around its copy the kernel writes its own permission register from EL2, not guarded, with the field of index 9 read-write, under the lock bit 5: 451,863 writes in 40 s, all dropped by the model | `dab4642ba` |
| Y14 | to 299 s | the restore daemon waits | `IONVRAM` is not published, and no NAND service: the machine has no NVRAM and no disk | open |

## The design

- **D1. EL0 and `SPRR_PERM_EL0`.** While SPRR is on, EL0 reads and
  writes the permission register of its own level by that one name: of
  the EL0 of EL2&0 under `HCR_EL2.TGE`, else of EL1&0. Every other name
  stays undefined at EL0. Sources: Sven Peter's post "Apple Silicon
  Hardware Secrets: SPRR and Guarded Exception Levels (GXF)" (a test
  program writes and reads the register from a plain program on an M1,
  and the system's JIT function writes it), and the trace of the 13.5
  loader. Mark TR.
- **D2. The locks have open fields.** A lock bit of `SPRR_CONFIG_EL1`
  holds its permission registers against the normal level and EL0, but
  for the field of index 9 in every register and the field of index 5
  in those of EL0. The guarded level writes everything, as before.
  Index 9 is the one that the published pmap calls the XO index used for
  TPRO mappings (`osfmk/arm/pmap/pmap.c`), and both kernel writes of the
  trace change that field alone. Index 5 is the field that the JIT
  function of the post changes. Mark TR for the two writes of the trace,
  D for the rest.
- **D3. The counter alias at EL0** follows the bit that opens
  `CNTVCT_EL0` to EL0 (EL0VCTEN of `CNTKCTL_EL1`, or of `CNTHCTL_EL2`
  in the regime of EL2). The published kernel sets the two counter bits
  when its timebase type is not "none" (`osfmk/arm64/machine_routines.c`).
  That the alias follows the bit of the virtual counter is ours (D).
- **D4. What the chip does instead of D2's two constants (found last,
  not built).** m1n1's list names two more registers,
  `SPRR_UMPRR_EL1` and `SPRR_PMPRR_EL1`, which the model stores without
  a meaning (`apple/trace_rows.rs`). Scratch run `s12` shows what the
  kernel writes to them: the first from its guarded code, 3,423 times in
  60 s, either 0 or one bit among the bits 16 to 19, and the second 8
  times from EL2, not guarded, with one bit among the same four. Two bits
  for each SPRR index puts index 9 at the bits 18 and 19. So they read
  as masks of what a locked permission register lets a write change: the
  first for the registers of EL0, set for a thread that uses TPRO and
  cleared for one that does not, the second for the kernel's own. That
  fits the probe on the J293 (R2) too. Recommended for the next card:
  move the two registers into the SPRR model (two more words of its
  snapshot) and take the open bits from them. It replaces the constants
  of D2 and closes R1.

## What the RAM disk holds (MU21, *measured*: names, counts, sizes)

The payload of the RAM disk is an APFS container that 7-Zip lists on
helios: about 2,300 files, about 340 MB. `usr/lib/dyld` is about 1 MB
and `sbin/launchd` about 0.6 MB. There is no shared library cache in
it: the libraries are single files (`usr/lib/system/libdyld.dylib` and
the like). Two files have "cryptex" in their names, both libraries
(`usr/lib/libcryptex_interface.dylib`, `usr/lib/libcryptex_trampoline.dylib`).
The loader's `ignite` runs, logs through the console and returns, and
the loader goes on with the libraries of the root. **So MS4 on B6a does
not measure B4 or MU17**, as BR1 of the design expected: nothing on this
path attaches an image that is signed for one machine.

## The tests

- `gxf::tests::the_names_reach_the_registers_of_the_level_under_their_conditions`
  (`vmlab-hv-tcg-aarch64`): EL0 reads and writes `SPRR_PERM_EL0` in both
  regimes and no other name, not with SPRR off. Under a lock bit a write
  of every bit from the normal level changes the open fields alone, in
  the four permission registers, and so does one from EL0. The guarded
  level still writes everything. All values are made up.
- `apple::cpu::tests::the_counter_alias_reads_the_machine_counter_with_the_virtual_offset`
  (`vmlab-hv-vmm`): at EL0 the alias is undefined with the counter bits
  clear and with the bit of the physical counter alone, reads the count
  less the offset under EL0VCTEN of `CNTKCTL_EL1`, the whole count in
  the regime of EL2 under the bit of `CNTHCTL_EL2`, and takes no write.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| EL0 reads and writes `SPRR_PERM_EL0` | TR, and the post | none seen |
| The open field of index 9 under a lock, both kinds of register | TR | a write of another field that the kernel needs: the model drops it silently (R1) |
| The open field of index 5 of the EL0 registers | E (the post), not run by a guest of ours | a JIT in the guest that fails |
| The counter alias at EL0 under EL0VCTEN | T3 for the two halves, D for the tie | a kernel that opens the alias another way: an undefined instruction in `mach_absolute_time` |

## Risks

- **R1. A dropped write is silent.** Under a lock the model drops a
  change of any other field from the normal level. If a later step of
  the kernel changes another field that way, the stop will look like
  Y12 or Y13 did: a permission fault or an EFAULT far from the cause.
  D4 is the way out.
- **R2. EL0 can change more here than on the chip.** With the lock set
  a program changes the whole fields of the indexes 5 and 9. On the
  J293 (macOS 26, a probe of ours, a plain program without TPRO) one
  bit of the field of index 5 changes and nothing else. The guest's
  kernel still decides which pages have these indexes.
- **R3. Speed.** Each write of a permission register makes the model
  drop its translations. With Y13 fixed the kernel writes its own
  register twice around every copy to or from the loader's memory. The
  first process still starts within 12 s of kernel time.
- **R4. The merge.** This section and MC6z of #2778 are both appended
  at the end of this file: a merge has a conflict here, and both
  sections stay, MC6z first.
- **R5. Linux guests of `j274`** see D1 to D3 too: a Linux program can
  read `S3_6_C15_C1_5` at EL0 once its kernel turns SPRR on (Linux does
  not), and the counter alias under EL0VCTEN.

## The runs

All on helios, in `b2780`, the 13.5 boot set, 8 GiB, 8 vCPUs, no NIC,
no disk, the RAM disk and its trust cache read in place from
`b2756/set`.

| Run | Build | Result |
|---|---|---|
| `r1` | real, the tree of `card-2778` | Y9 passes, the panic of Y10 at 11.3 s |
| `s1`, `t1`, `s2` | scratch (the exceptions from EL0, the guest trace, the EL0 accesses of SPRR names) | the trap is in `start` behind `__simple_getenv`; three loads of +0x10c of the shared page; one read of `SPRR_PERM_EL0` at EL0 |
| `s3` | scratch, EL0 access, a log of the writes of vendor registers | the loader goes on to `ignite`; Y11 |
| `s4`, `s5` | scratch with `2009af16e` and `428b416a2` | Y12, and the order of the writes of the EL0 permission register |
| `s6` to `s10` | scratch with `62a480722` | no panic to 150 s; Y13: the results of `getfsstat64`, the rights of the two registers at the kernel's faults, the dropped writes |
| `s11` | scratch with `dab4642ba`, 240 s | launchd, `xpcproxy`, the restore daemon; 3,362 distinct call sites from EL0, with `fork`, `execve` and `posix_spawn` among them; Y14 |
| `s12` | scratch, the mask registers, 60 s | D4 |
| `r2` | real with `62a480722`, 150 s | pid 1 runs, no panic: MS4 by the card's line |
| `r3` | real with `dab4642ba`, 300 s | the lines of G4 and G5, no panic to 299.6 s; 84 distinct AIC lines unmasked (68 at `r1`); vCPUs 0 to 3 run, 4 to 7 stay parked; about 10.5 billion instructions; the watchdog is written last at 8.7 s of host time and does not reset the machine |

The J293 (connection `m1`, macOS 26) was read two times with programs
of ours, as no public text gives the facts: the byte at +0x10c of the
shared page (the same as on the model), and which bits of
`S3_6_C15_C1_5` a plain program can change (R2).

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `883650665`. Both are
checked again after the last commit, with the result in the card's
report. The files taken out of the RAM disk for this card (the payload,
the listing, `usr/lib/dyld` and `sbin/launchd`, read for their symbol
tables and load commands only) were in `b2780/rd` (mode 0700) and are
removed after the runs, with the builds. No `vmlab-hv` of the work
folder runs.

What left helios: vmlab-hv's own log lines, counts, times, names of
functions of the loader with offsets, call numbers, and lines of the
guest's console through the filter of #2775. Slips, none in a commit:

- **S1.** The probe on the J293 printed the rights of all sixteen fields
  of its EL0 permission register into the session, and one scratch
  summary printed the value that the kernel first wrote to the model's.
- **S2.** A count of launchd's boot task lines printed those lines
  whole, with the time stamps of the guest's clock.
- **S3.** Lines of the restore daemon and of launchd (through the
  filter) and one address of the first process were printed into the
  session.
- **S4.** A worklog entry of the card names the small value of the
  byte at +0x10c.
- **S5.** A first try to run `python3` on the J293 asked macOS for its
  developer tools: a dialog may be open on that Mac's screen. Nothing
  was installed.

## Questions for the operator (MC7a)

- **Q39. The next card.** Recommended: Y14 together with D4. For Y14:
  what publishes `IONVRAM` on a real M1 (the NVRAM of the SPI flash and
  the tree's `nvram-proxy-data`, to be read from the tree and the open
  drivers), and a disk on the ANS2 model for the NAND service. Whether
  the restore daemon needs more than those two before it waits for a
  host is not known.
- **Q40. How far on B6a.** The restore system expects a host on USB
  that sends the images (B6c: ST3 by construction). MS4 is proven here.
  Recommended: go on with B6a only as far as it proves devices that the
  installed system needs too (NVRAM, the NVMe), and put the rest of the
  effort on B6b.
- **Q41. D2 as it stands.** The two constants of D2 are a rule of ours
  from one trace. Recommended: accept them until the card of D4.

## Sources read (MC7a)

`DESIGN.md` and `MC6-REPORT.md` of this repo, the cards and worklogs of
#2776 and #2778, `gxf.rs`, `mmu.rs`, `apple/cpu.rs` and
`docs/guest-trace.md`. T3, the XNU source of `xnu-8796.141.3`, for facts
only: `bsd/kern/kern_exec.c` (the `dyld_hw_tpro` string),
`osfmk/arm/pmap/pmap.c` (the comment on the XO index and TPRO),
`osfmk/arm64/machine_routines.c` and `osfmk/arm/cpu_capabilities.h` (the
timebase types), `libsyscall/wrappers/mach_absolute_time.s` (the
encoding of `ACNTVCT_EL0`), `libsyscall/mach/mach_init.c`,
`libsyscall/custom/errno.c`, `osfmk/kern/debug.c` (the panic trap), and
`osfmk/arm64/machine_routines_asm.s` (the copy routine). Apple's
published dyld (`dyld-1066.8`): `dyld/dyldMain.cpp`,
`dyld/DyldProcessConfig.cpp`, `dyld/DyldDelegates.cpp`,
`lsl/Allocator.h`, `common/FileManager.cpp`. Apple's published
libpthread (`src/pthread.c`, the set-up of the first thread). T2, m1n1
v1.9.9: `src/cpu_regs.h`. T1, the Asahi page "SPRR and GXF". Sven
Peter's post named in D1. Nothing was copied.

# MC12c: the first boot of the 13.5 image from a composed disk: Apple's NVMe driver reads the disk of the ANS2 model after five fixes (S1, S3, S4, S5, S8), the kernel takes the composed system volume as its boot device after two more (S6, S7), and the boot stops at the authentication of the root volume (S9: B3 with the manifest of B4, the operator question)

Card #2782, 2026-12-19. Base: `next` with the branch `card-2780` (MS4
fixes) merged. Work folder on helios: `b2782`.

By V6 and MD10 this section holds names, sizes, counts, offsets, register
and field numbers, command numbers, and what the guest's own output says,
in our words. No Apple binary was disassembled or changed (MD2, MD3).
What the drivers do is read from our model's own log (register accesses,
NVMe commands, mailbox messages), from the guest's console, and from one
trace of the names that a driver reads. No setting turns a check of the
guest off (ST5).

## The result in short

- **H1. The disk composes.** The steps of the MC14 build up to the seal,
  on the 13.5 restore image: `OS` member 7,481,685,376 bytes, a disk of
  19,050,563 sectors in 7 tables (8,113 LZFSE chunks, 167 raw, 4
  ignored). The composed disk has 21,474,836,480 bytes (8.6 GiB used),
  made in 81 s. The checker of MC12a accepts it: 0 violations, 0 notes.
  Four volumes: system (role 0x1), data (0x40), Preboot (0x10), VM (0x8).
  The agent of MC13 for `macos-aarch64` is not built on helios, so the
  disk holds the made-up agent of the test.
- **H2. K3 and B7 pass.** Apple's NVMe driver starts on the ANS2 model,
  identifies the namespace and reads the composed disk. It took five
  fixes of our model (S1, S3, S4, S5, S8).
- **H3. The kernel takes the composed system volume as the root.** With
  `boot-uuid` and `apfs-preboot-uuid` in `/chosen` (S6, S7) the published
  `IOFindBSDRoot` gets its boot device: the system volume of the composed
  container.
- **H4. Apple's APFS driver mounts the composed container** (MU20, as far
  as the root mount asks): it finds the checkpoint, on the partition and
  again on the container's own disk at the root mount.
- **H5. The stop is the authentication of the root volume (S9).** The
  driver finds no `root-snapshot-name` and no `system-volume-auth-blob`
  in the device tree, mounts the system volume without a snapshot, says
  that the root volume needs root hash authentication, and the published
  kernel panics after the root mount: the root is not authenticated
  (`bsd/kern/bsd_init.c`). No process runs. The Preboot objects, the
  cryptex (B4, MU17) and the data volume (B5, MU15, MU22) are not
  reached.
- **H6. MU14 is answered in its second half.** On this chip the driver
  takes the value from the device tree: the properties
  `system-volume-auth-blob` and `root-snapshot-name` of `/chosen`, which
  iBoot fills. The file of the restore image has neither filled.
- **H7. The system volume of the restore image has no seal.** Measured
  with the reader on the composed disk: not sealed, no integrity object,
  0 snapshots, no volume group. So B3's sentence "with an unmodified
  system image and the matching value of the restore image the check
  holds by itself" does not hold as it is: there is no hash tree on the
  volume to compare a value with. Apple's installer makes the seal and
  the snapshot after it restores the image.

## The stops

The console of this kernel has no time stamps. S1 to S5 are at about 8 to
9 s of kernel time by the earlier runs of the phase (the start of the
storage drivers). S6 to S9 follow at once: the root mount.

| Stop | What | Cause | Fix |
|---|---|---|---|
| S1 | No panic to 60 s. Apple's NVMe driver probes and its start waits for an IOKit service named after the coprocessor's first application endpoint. The kernel touches no register of the NVMe coprocessor | The driver of the coprocessor (RTBuddy) reads `pre-loaded`, `running`, `segment-names`, `segment-ranges`, `region-base` and `region-size` of the nub `iop-ans-nub`. iBoot writes them for a coprocessor that it loaded. The file of the restore image has none, so the driver waits for a firmware service of user space. With the two flags alone it panics in its firmware load | `801f2742d` (V3z): the six fills, with segments and a region of zeros of ours, 1, 2 and 4 pages below `mem_size`. `d0851d759` corrects the page count of the S1 test |
| S2 | (none) | A wrong reading of mine: that the kernel reads an ASC mailbox in words of 32 bits. It reads 64 bits | `7709326ca` reverted by `c43836cb7` |
| S3 | After the start of the coprocessor's CPU the kernel takes the mailbox interrupt without end and panics after 20 s: no response | The kernel takes no message while the count and the pointers of the control register of the receive side read 0, and it reads messages for as long as the count in the second half of a received message says | `095582b4c`: the mailbox of an ASC has the fill fields of m1n1's `R_MBOX_CTRL` and `R_OUTBOX1`, and keeps the enable bit. The SEP's mailbox is unchanged |
| S4 | RTKit boots. The NVMe driver still waits for the endpoint's service | The kernel publishes a service for each endpoint of the map. The model announced the system endpoints only | `6f7b3a1db`: the ANS model announces the application endpoint 0x20 |
| S5 | The driver says that the drive is initialised and that it found 0 namespaces. No I/O | (a) The driver takes the count of namespaces of identify controller in a narrow field: the 256 of the NVMe core reads as 0. (b) Its vendor admin command 0xd8 (its tunnel command, here to send the time) is refused, and then it fails the start of the controller and repeats. Also refused: vendor admin 0xc2 and set features 0xc3 | `8ad8f8d8d`: the ANS2 counts 3 namespaces (2 and 3 inactive) and completes 0xc2, 0xd8 and feature 0xc3 with success and no effect (mark D: no public source says what they carry) |
| S6 | The driver reads the disk (42 reads). The kernel waits for an HFS volume | `/chosen` has no `boot-uuid` | `0e73b2fd0`: the boot stage reads the one system volume of the `apple_nvme` disk at each start (`apfs::write::disk::boot_volume`) and writes its identifier as text |
| S7 | The kernel roots by `boot-uuid` and waits for the boot media | The driver that publishes the boot media says that it uses `apfs-preboot-uuid`. With the Preboot volume's identifier there it publishes the Preboot volume, and the root mount fails. With the system volume's it publishes the system volume. The system volume of the image names no volume group | `e80972be2`: `apfs-preboot-uuid` names the system volume, as `boot-uuid` |
| S8 | At the root mount every read fails with a device error, and the driver finds no valid checkpoint | Ours: the NVMMU model refused a tag above `NUM_TCBS`. The driver of macOS writes 63 there and submits tags from 64 up on its I/O queue of 257 entries | `1a06d1fe1`: `NUM_TCBS` is kept and bounds no tag |
| S9 | The kernel panics after the root mount: the root is not authenticated | H5 to H7: the root volume needs root hash authentication, the tree has no `system-volume-auth-blob` and no `root-snapshot-name`, and the volume has no seal and no snapshot | open: Q1 |

## The design

- **V3z.** The six properties of `iop-ans-nub` are written where the
  machine has the ANS2. The memory is ours and holds zeros: no Apple
  firmware runs (KX2). `ANS_FIRMWARE_PAGES` (1, 2, 4) is our choice.
- **The mailbox fill** is on the mailboxes of the ASC model only
  (`Mailbox::with_fill`). Source: m1n1 `proxyclient/m1n1/hw/asc.py`
  (MIT), the field layout only.
- **The count of namespaces** is 3 because that is the count the boot was
  run with. Linux and m1n1 use namespace 1 whatever the count. Whether 1
  works for Apple's driver was not run.
- **The vendor commands** are completed, not modelled. The time that the
  tunnel command carries is dropped. If a later stop needs an answer of
  the tunnel, that is new work with no public source.
- **`boot-uuid` and `apfs-preboot-uuid`** come from the disk at each
  start, through a read-only open that ends before the ANS2 opens the
  disk. No value of the disk is kept or logged (V6). A disk with no
  container or no single system volume, as a new empty one, gets neither
  property. The published kernel also has a getter for
  `apfs-preboot-uuid` (`IOGetApfsPrebootUUID`). Its callers were not
  read, so whether the folder of the Preboot volume must carry this name
  is open (FB12: the composer names it by its own group when the system
  volume names none).
- **Shared interface changed:** none of `vmlab-hv-proto`. New public
  items: `Nvme::with_namespace_count`, `Nvme::with_apple_vendor_commands`,
  `Mailbox::with_fill`, `apfs::write::disk::boot_volume`,
  `macos_tree::Inputs::{ans_firmware, boot_uuid}`.

## The tests

- `mailbox/tests.rs`: the fill fields with and without `with_fill`.
- `ans/tests.rs`: the endpoint map with the application endpoint, the
  commands of Apple's driver in order (S5), a tag above `NUM_TCBS` runs
  and a TCB array at 0 is refused (S8).
- `macos_tree/tests.rs`: the nub's six properties (S1), `boot-uuid` and
  `apfs-preboot-uuid` (S6, S7).
- `apfs/write/disk_tests.rs`: `boot_volume` on a composed disk, on its
  container alone, in a group, and on a disk with no container.
- `kernel_collection/tests.rs` and `s1_apple_macos.rs`: the layout below
  `mem_size` with the 7 pages of V3z.

## The runs

All on helios in `b2782`, 8 vCPUs, 8 GiB, no NIC, the composed disk on
the ANS2, no RAM disk root.

| Run | Build | Result |
|---|---|---|
| k1 to k4 | the branch at the base | S1 |
| s1 to s10, t1 to t4, u1 to u4 | scratch (hooks that set tree properties and log our model's events), with traces | S1, S3, S4 found and their fixes tried |
| s11 to s15 | scratch, a log of the NVMe commands | S5 |
| k5 | the branch with S1 to S6 | S7 |
| k6 to k8 | scratch: three choices of `apfs-preboot-uuid` | S7 settled, S8 |
| k10 to k13 | scratch, a log of refused I/O | S8 cause |
| k14 | the branch with S1 to S8, no hook | S9, the panic, then the machine resets and repeats |
| k15 | scratch: the seal state of the system volume | H7 |

## Measured for Q1

- The composed system volume: not sealed, no integrity object, 0
  snapshots, no group (H7).
- On the J293 (`m1`), `/chosen` has `system-volume-auth-blob` of 208
  bytes, `root-snapshot-name` as text of 84 characters,
  `boot-manifest-hash` of 48 bytes and `boot-objects-path` as text of 139
  characters. That machine's `boot-uuid` and `apfs-preboot-uuid` are the
  same volume.
- What the 208 bytes are is in no public text that I know. By the names
  in the driver's lines it is a root hash with a manifest.

## Questions for the operator (MC12c)

- **Q1. How to go past S9.** The kernel of 13.5 wants an authenticated
  root on this path. Options:
  - **O1. Seal the volume ourselves and hand our own value over.** The
    composer builds the hash tree and the integrity object over the
    system volume and a snapshot (a seal writer, size L), and the boot
    stage fills `system-volume-auth-blob` and `root-snapshot-name`. Open:
    the format of the blob is not public, and if the driver checks a
    signature of Apple in it, this ends at ST3.
  - **O2. First measure what the driver does with a blob.** A boot with
    the root hash file of the restore image (BD1) as the blob, on the
    unsealed volume, and a trace of what the driver reads of it. Size S.
    It tells whether O1 can work before the seal writer is built.
  - **O3. Take the stop as ST3** and keep the RAM disk route (MS4) as the
    end of the phase.
  My recommendation: O2, then decide O1 or O3 on its result.
- **Q2.** The count of namespaces (3) and the completed vendor commands
  are choices with no public source (mark D). Accept, or ask for a run
  with 1 namespace.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0, `git status
  --porcelain` empty. After: see the card's result.
- The composed disk and every file taken from the restore image stayed
  in `b2782` on helios and are removed at the end of the card.
- Slips, none in a commit: (a) one line of the console with a build date
  came into the session through a trace tool, which now drops such
  lines. (b) Console lines were printed more widely than a question
  needed several times (driver lines with function names, audio lines).
  (c) The registry of the J293 was read for the nub: property names and
  sizes, two flag values of 1, the text of `segment-names` and three
  sizes of the firmware of that machine's macOS. (d) The first byte of
  two properties of the J293's `/chosen` was printed with their sizes.

## Sources read (MC12c)

- m1n1 `proxyclient/m1n1/hw/asc.py` (MIT): the mailbox registers.
- XNU `iokit/bsddev/IOKitBSDInit.cpp` (APSL, published): `IOFindBSDRoot`,
  `boot-uuid`, the getters of `apfs-preboot-uuid` and its neighbours.
- The registry of the J293 through `ioreg`: names and sizes.
- Our model's logs and the guest's console.

# MC7b: the SPRR mask registers (D4), IONVRAM for the restore daemon (Y14), and the stops behind it

Card #2784. Base: `next` at `64fb7ba15` (with #2780). Card #2782 (MC12c,
the ANS2 under Apple's NVMe driver) ran beside this card and was not in
`next`. "The real build" below is this branch alone. "The merged scratch
build" is this branch with `card-2782` merged into it in a clone on
helios, never pushed: it shows what `next` does once both are merged.

By V6 and MD10 this section holds names, sizes, counts, offsets, bit and
field numbers and times. No Apple binary was disassembled or changed
(MD2, MD3): what the drivers do is read from our models' own access
logs. No setting turns a check of the guest off (ST5).

## The result in short

- **H1. D4 is built.** The two mask registers are in the SPRR model and
  say which bits a locked permission register takes. The two constants
  of MC7a's D2 are gone. MS4 holds on the real build (run `r1`).
- **H2. Y14, `IONVRAM`, is fixed.** The kernel publishes that resource
  only when a controller of the NVRAM registers, and on the M1 that
  driver sits on the node `anvram` of the NOR flash behind the SPI
  controller `spi1`. The machine now has that controller, a flash of
  ours with the empty NVRAM store, and the fill of `reg` on `anvram`.
  The wait lines of the restore daemon went from 38 to 0 (run `n6`).
  MU10 is answered: the tree's copy alone is not enough.
- **H3. Y15, the NAND service, is #2782's.** With a blank disk on the
  ANS2 the real build still waits, and the kernel touches no block of
  the ANS2: Apple's NVMe driver does not start. That is stop S1 of
  #2782, fixed in its branch. On the merged scratch build the wait ends.
- **H4. The last stop is Y16, open.** On the merged scratch build the
  restore daemon goes on, asks for a reboot at about 83 s of kernel
  time, launchd shuts the system down, and at 114.8 s the kernel panics
  in its restart path: its watchdog driver expects the PMU driver to do
  the restart, and no driver registered a restart routine. The kernel
  never touches the SMC's block.

## The stops

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| Y14 | from the start of the restore daemon to the end of the run | the daemon waits for `IONVRAM`, 38 lines in 150 s, then gives that wait up | no controller of the NVRAM registers: no SPI controller, no flash | `6f731b4a5`, `e963e8da5` |
| Y14a | 9.6 s of host time | the flash driver reads the status and the identification and sends nothing more, with no line on the console | chip select is pin 45 of `pinctrl_ap` as an output, which the model did not wire: the flash took the second command as bytes of the first | `6f731b4a5` (the output pin), `e963e8da5` (the wire) |
| Y14b | the same | the same, with chip select wired | the driver does not know the made-up identification | `e963e8da5` (the identification of a public data sheet) |
| Y14c | each transfer of more than 16 words | the driver fills the transmit FIFO, reads the status about ten times, gives the transfer up and waits 5 s | bit 1 of the status (a FIFO crossed its threshold) was never set | `6f731b4a5` |
| Y15 | to 240 s | the daemon waits for the NAND service, 52 lines | Apple's NVMe driver does not start (S1 of #2782) | #2782 |
| Y16 | 83 s the reboot request, 114.8 s the panic (merged scratch build) | the kernel panics in the restart | no PMU driver registered a restart routine; the SMC's block is never touched | open |

## D4: the masks

- **What was measured** (scratch run `d1`, 60 s, the constants of MC7a
  still applied, each locked write logged with the bit numbers of its
  mask and of its change). The kernel writes `SPRR_UMPRR_EL1` from its
  guarded code only, 3,369 times, with bit 18 or with 0, and
  `SPRR_PMPRR_EL1` 8 times from EL2, not guarded, with bit 18. 26,032
  locked writes changed a permission register: 2,914 of the EL0
  register of EL2 and 23,118 of EL2's own. Each changed bit 36 and no
  other, and at each the mask of that register had bit 18.
- **The rule.** A mask has two bits for each of the sixteen indexes.
  Bit `2i + b` of the mask opens bit `4i + b` of the permission
  register, `b` 0 or 1: the two bits of a field that the rights of the
  normal level differ by. `SPRR_UMPRR_EL1` is the mask of the EL0
  permissions and `SPRR_PMPRR_EL1` of the privileged ones. Under a lock
  bit a write from the normal level or EL0 changes the open bits and no
  other. The rule fits every one of the 26,032 writes exactly. A rule
  that opens a whole field for a mask bit fits them too and is wider
  than needed, so it was not taken.
- **What changed against D2.** The field of index 5 of the EL0 registers
  is not open any more: no mask of this kernel opens it. R2 of MC7a
  (EL0 changes more here than on the chip) is closed for this kernel: a
  program now changes one bit, and only while its thread's mask has it.
- **Ours (D).** The names reach the masks of the current level, EL2's
  at EL2 and EL1's at EL1, four words in all (the report's D4 said two:
  the names of EL1 reach EL2's registers at EL2 in this model, as the
  permission names do). The masks are stored with SPRR off, since the
  kernel reads the first one before it turns SPRR on. No lock bit holds
  a mask against EL1 or EL2: the 13.5 kernel writes the second mask
  from EL2, not guarded, after it set the lock bits. They are undefined
  at EL0.
- **The snapshot.** The SPRR state has four more words. A state saved
  without them restores with masks of 0. The two rows leave the trace
  rows of the machine (`apple/trace_rows.rs`), so a snapshot of an
  `apple-m1` machine taken before this card names two rows that the
  machine no longer has.

## Y14: what `IONVRAM` needs

- **The source.** T3, `iokit/Kernel/IOPlatformExpert.cpp`:
  `IOPlatformExpert::registerNVRAMController` is the only caller of
  `publishResource("IONVRAM")`, and a controller of the NVRAM calls it
  when it registers. The `/chosen` properties of V3g make the store in
  the kernel (MC6b) and publish nothing.
- **The tree.** `/arm-io/spi1` (`spi-1,spimc`, one `reg` of 0x4000 at
  `0x2_3510_4000`, AIC line 615, `function-spi_cs0` of 16 bytes that
  names pin 45 of `gpio`), its child `spinor` (`nor-flash,spi`) and
  three parts: `firmware`, `anvram` (`nvram,chrp`) and `syscfg`. In the
  file of the restore image each part has an empty `reg`. On a running
  J293 (the registry, names and lengths only) `reg` of `anvram` has 8
  bytes, of `syscfg` 16 and of `firmware` 24, the node is named
  `anvram@700000`, and the drivers are a flash controller on `spinor`,
  a flash device on each part and the NVRAM controller on `anvram`.
- **The SPI controller** (`vmlab_hv_devices::apple::spi`): the registers
  of Linux's `spi-apple.c` and m1n1's `spi.py`. What the 13.5 driver
  does, from the model's access log: both counts the same (full
  duplex), the threshold at one word, no interrupt enabled, the status
  polled for bit 0 and bit 22 (m1n1's place for the end of the transmit
  count; Linux does not use the status), the receive FIFO taken by its
  level in `FIFOSTAT`. It never raises `PIN`.
- **Chip select** is pin 45 of `pinctrl_ap`: the driver makes it an
  output and lowers it around each transfer. The pin controller model
  now tells a device the level of a pin that drives it
  (`Pinctrl::output`).
- **The flash** (`apple::spi::nor`): the command set that serial NOR
  flashes share. Ours: 8 MiB, erased, with the empty store of
  `apple::nvram` at `0x70_0000`, which is where the J293's node name
  and the Linux tree of the T8103 put the NVRAM part. `reg` of `anvram`
  gets that offset and the size of the store (fill class V3g). The
  other two parts keep their empty `reg`: the driver starts without
  them.
- **The identification.** The driver sends nothing after the
  identification for a part that it does not know. A short boot each
  tried eight identifications of public data sheets and one made-up
  one: the driver went on with two of the eight (Winbond W25Q64FW,
  Macronix MX25U6435F). The flash names itself as the first.
- **What the driver then does** (run `n6`): it reads 32 bytes of the
  store, erases the 16 sectors of 4 KiB of the store, reads all 256
  pages, programs 256 pages and reads them back, with the status
  register unlocked before and locked after. So the kernel writes its
  own store into the flash about 10 s after the start.
- **Not built.** The flash lives with the machine's state and starts
  new with each start of vmlab-hv: a store that survives needs a file
  of the machine. The parts `firmware` and `syscfg` are erased flash.

## The tests

- `gxf::tests::the_names_reach_the_registers_of_the_level_under_their_conditions`,
  `a_mask_bit_opens_the_bit_of_its_place_in_the_low_half_of_the_field`
  and `the_state_goes_into_words_and_back` (`vmlab-hv-tcg-aarch64`):
  the masks at EL2, EL1 and EL0, the open bits of a locked write, the
  mask of the moment, the words of a state with and without masks.
- `apple::cpu::tests::the_guarded_level_of_el2_writes_the_sprr_permissions_past_the_locks`
  (`vmlab-hv-vmm`): an image at EL2 writes the mask and then the locked
  register, on both core types.
- `apple::spi::tests` (`vmlab-hv-devices`, 11 tests): the transfer of
  Linux, the transfer of the 13.5 driver over more words than a FIFO
  holds, the interrupts, the chip select by a pin, the flash commands,
  the snapshots.
- `apple::pinctrl::tests::an_output_pin_tells_the_device_that_it_drives_each_change_of_its_level`.
- `apple::tests::the_nor_flash_behind_the_spi_controller_holds_the_nvram_store`
  (`vmlab-hv-vmm`): on the machine's bus, with chip select on pin 45,
  the store is read at the offset that `reg` names, a program changes
  it, a reset keeps it, and both devices are sections of a snapshot.
- `apple::macos_tree::tests` and `apple::nvram::tests`: the fill of
  `reg`, and the flash image.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| The mask rule, bit `2i + b` to bit `4i + b` | TR, 26,032 writes of one boot, all of one bit | a kernel that opens another bit: the write is dropped silently, as before D4 |
| The masks are not locked | D | a guest that relies on a locked mask: none known |
| The SPI controller's registers | T4 (Linux), T2 (m1n1) | none seen |
| Status bit 1, the receive half | TR | a driver that waits for the bit on the transmit side alone |
| Chip select on pin 45 | TR, and the tree's `function-spi_cs0` | a tree of another board with another pin: the flash never answers |
| The identification of the flash | TR, a data sheet value | another macOS version that does not know the part |
| The offset of the store, 0x70_0000 | ours, as the J293's node name | none: the driver takes it from `reg` |

## Risks

- **R1. A dropped write is still silent** (R1 of MC7a, smaller now): a
  locked write outside the mask changes nothing and logs nothing.
- **R2. The merge with #2782.** `card-2782` holds the commits of #2780
  one by one, where `next` holds them squashed. A merge of the two
  branches conflicts in `gxf.rs`, in `apple/cpu/tests.rs` and in this
  file. In all three this branch's side is the one to keep for the
  SPRR parts.
- **R3. The log.** vmlab-hv's log stops at 64 MiB. A run with the SPI
  controller's trace lines reaches that in 11 s of host time.
- **R4. Linux guests of `j274`.** The controller and the flash are in
  the map on the m1n1 path too. Our own tree does not name them, so a
  Linux guest does not see them.

## The runs

All on helios, in `b2784`, the 13.5 boot set read in place from
`b2756/set`, 8 GiB, 8 vCPUs, no NIC, the RAM disk root.

| Run | Build | Result |
|---|---|---|
| `d1` | scratch (the constants of MC7a, the log of the masks), 60 s | the fit of D4 |
| `r1` | real, D4 (`ed918f5a3`), 150 s | MS4 holds: the load line of the first program, 119 launchd lines, the restore daemon and `syslogd`, no panic, 84 AIC lines unmasked, vCPUs 0 to 3 run, no reset. 38 `IONVRAM` wait lines |
| `n1`, `n2` | work build with the controller and the flash, chip select by `PIN` | two transfers and no more (Y14a); the accesses of pin 45 |
| `n3` | chip select wired, the made-up identification | status and identification, then nothing (Y14b) |
| nine short runs | scratch, the identification from the environment | two of eight data sheet identifications go on |
| `n4` | the accepted identification, 150 s | 0 `IONVRAM` lines; three erase cycles with a timeout of 5 s at each long transfer (Y14c) |
| `n5`, `n6` | work build with status bit 1 (the tree of `e963e8da5`), 30 s and 200 s | the driver reads, erases, programs and reads back the store. 0 `IONVRAM` lines, 40 NAND wait lines, no panic, 84 AIC lines, vCPUs 0 to 3 run |
| `k2` | real (`e963e8da5`), a blank disk of 16 GiB on the ANS2, 240 s | 52 NAND wait lines; no access of `/arm-io/ans` or `sart-ans` (Y15) |
| `m1` | merged scratch build, the blank disk, 240 s | the NAND wait ends; 200 launchd lines; the reboot request at about 83 s, 36 shutdown lines, the panic of Y16 at 114.8 s. 86 AIC lines unmasked, vCPUs 0 to 3 run (about 15 billion instructions on the first), no reset by the watchdog, no access of `/arm-io/smc` |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `64fb7ba15`. Both are
checked again after the last commit, with the result in the card's
report. No file was taken out of the boot set. The work folder `b2784`
holds scripts, logs of our models, the blank disk and the builds, which
are removed after the runs. No `vmlab-hv` of the work folder runs.

What left helios: vmlab-hv's own log lines, counts, times, bit numbers,
offsets in our flash, and names of flash commands. Slips, none in a
commit:

- **S1.** A search of the kernel log through the filter of #2775 with a
  pattern that was too wide printed twelve lines of a time sync driver
  into the session.
- **S2.** The older tool `panic.py` printed the head of the panic text
  of run `m1` into the session without a filter: the panic line, the
  build and version lines, identifiers of the boot and addresses. The
  tool was not used again.

## Questions for the operator (MC7b)

- **Q42. Y16.** The restart of the restore system panics because no
  PMU driver registered a restart routine, and the kernel never touches
  the SMC. An installed system restarts and shuts down the same way.
  Recommended: a card for the SMC under Apple's driver, starting from
  what #2782 found for the NVMe coprocessor (its S1: the nub of a
  coprocessor has to say what iBoot says of one that it loaded).
- **Q43. Why the restore daemon reboots** was not read from its lines.
  It expects a host on USB (Q40). Recommended: no more work on B6a
  beyond Y16.
- **Q44. A store that survives.** Recommended: a file of the machine
  for the flash when a guest needs a variable to survive a start of
  vmlab-hv. Not before.

## Sources read (MC7b)

`MC6-REPORT.md` (MC7a) and `DESIGN.md` (H7, MU10) of this repo, the
card and worklog of #2782, `gxf.rs`, `apple/trace_rows.rs`,
`apple/nvram.rs`, `apple/macos_tree.rs`, `apple/pinctrl.rs`,
`apple/i2c.rs`. T3, `xnu-8796.141.3`: `iokit/Kernel/IOPlatformExpert.cpp`
(`registerNVRAMController`, `publishNVRAM`). T4, Linux:
`drivers/spi/spi-apple.c` (the registers, the transfer),
`drivers/pinctrl/pinctrl-apple-gpio.c` as the pin controller model
names it. T2, m1n1: `proxyclient/m1n1/hw/spi.py` (the registers by
name, bit 22 of the status). The data sheets' command set of serial NOR
flashes and the identifications of eight parts. The J293's registry
(connection `m1`): names of nodes, drivers and properties, and lengths.
Nothing was copied.

# MC7c: the SMC under Apple's driver and the restart routine (Y16): the nub of the SMC said that the coprocessor was not loaded; with two fills the SMC starts, the PMU driver registers the restart routine, and the restore system restarts the machine. One restart in five then hangs in the shutdown of the USB host driver (Y17, open)

Card #2789. Base: `next` at `7527b12c9` (with #2782 and #2784). Card
#2787 (MC12d) ran beside this card: nothing of the composer or of the
APFS code is touched.

By V6 and MD10 this section holds names, sizes, counts, offsets, key
names and times. No Apple binary was disassembled or changed (MD2, MD3):
what the drivers do is read from our models' own logs and from the
kernel's log, described in our own words. No setting turns a check of
the guest off (ST5).

## The result in short

- **H1. Y16a: why the kernel never touched `/arm-io/smc`.** The nub
  `iop-smc-nub` of the file of the restore image has `pre-loaded` as 0
  and no `running`. RTBuddy then does not start the coprocessor. iBoot
  leaves both as 1. Two fills (V3aa) fix it: the kernel starts the
  mailbox at about 8.7 s.
- **H2. The SMC starts under Apple's driver with no change of the
  protocol.** RTKit boots in Apple's order, endpoints 1, 2, 4 and 0x20
  start, `INITIALIZE` is answered, and the kernel uses the shared buffer
  in SRAM at the address of that answer. The model now says why it
  refuses a message.
- **H3. Y16 passes.** The PMU driver on the node `smc-pmu` below the nub
  starts once the keys endpoint is there, asks for the info of `MBSE`
  and registers the restart routine. At the restart of the restore
  system the kernel writes `MBSE` = `rest` and then `MBSE` = `phra`, the
  machine resets, and the boot runs again to the same point. No panic.
- **H4. The last stop is Y17, open.** In 10 of 48 restarts the action
  `phra` never comes: the shutdown of the USB host driver of one or of
  both USB controllers does not end, and 30 s after the warning the
  kernel panics with a halt and restart timeout. Then the watchdog
  resets the machine, so the loop goes on after a panic.

## The stops

Times are host times of vmlab-hv. The kernel's time is within a second
of them.

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| Y16a | 8.7 s | the kernel touches no register of `/arm-io/smc` | `pre-loaded` = 0 and no `running` on `iop-smc-nub` | `23e14e046` (V3aa) |
| Y16 | 110 to 125 s (the restart), 30 s after launchd starts the shutdown | the panic of MC7b in the restart path | no restart routine: the PMU driver below the SMC never started | gone with Y16a |
| Y17 | the same time, in 10 of 48 restarts; the panic 30 s later | after `rest` the action never comes; the kernel says that the restart still waits on the USB host driver (2 lines for one controller, 4 for both), then panics: halt and restart timed out | see "Y17" | open: Q45 |

## Y16a: the nub of the SMC (V3aa)

- **The chain of drivers on the J293** (the registry, names only): the
  ASC wrapper on `smc`, the nub, RTBuddy, an endpoint service, the keys
  endpoint, an interface on `smc-pmu`, and the PMU driver on it.
- **The tree.** `/arm-io/smc` has three `reg` entries and four
  interrupts (400 to 403), with empty `clock-gates` and `power-gates`.
  The nub of the file has 15 properties, among them `pre-loaded` (4
  bytes, 0), `region-base` and `region-size`. On the J293 the nub has
  `pre-loaded` and `running`, 4 bytes each with 1, and no segment: the
  SMC runs its own firmware from before iBoot.
- **The fill.** `pre-loaded` and `running` are written as 1 where the
  tree has the nub (`Source::Running`). `region-base` and `region-size`
  stay as the file has them: the driver starts with them.

## The SMC under Apple's driver (K2, KX1)

- **RTKit** (run `a1`): the client sends the power state `INIT`, answers
  the hello, starts endpoints 1, 2 and 4 before it answers the first
  page of the endpoint map, sends the buffer request of the crash log
  back as it got it (so it takes the SMC's place in SRAM), sets the AP
  power state, acknowledges a system log entry and starts endpoint 0x20
  about 0.5 s later. The model needed no change for this order.
- **The keys** (run `a1`, 40 s: 446 messages on endpoint 0x20). The
  kernel asks for the info of about 60 keys. Answered: `NTAP` (written
  as 1), `MBSE` (info, twice), `gP09`, `gP0d`, `gP0f` (info). Not there
  and answered with the error (K2): keys of a battery, a charger, a lid
  and a button (names that start with `B0`, `BC`, `CH`, `AC-`, and
  `bHLD`, `MBSW`, `MESS` and others), which Linux's `macsmc-power` and
  `macsmc-hid` name for laptops, and thirteen sensor keys (`mTPL`,
  `Te3z`, `Ts5z`, `Ta1z`, seven `Tp?z`, `tGAM`, and the write of
  `tGMD`) that a sensor driver asks for once each second for the whole
  run. No open text gives these sensor keys a meaning for the Mac mini.
- **GPIO commands that no open driver sends.** A write of command 0 with
  a field in bits 23:16 on `gP0d`, the read of the interrupt mode
  (command 6) on `gP08` and on `gPfa`, and the interrupt enable
  (command 4) on `gP08`. `gpio-macsmc.c` names the three commands and
  uses the read of the interrupt mode only to tell an input from an
  output, where a failure means an output. All GPIOs of the model are
  outputs, so the read fails as that text expects. All are refused with
  a warning (KX1's third answer). No stop follows from them.
- **The log.** A key that the SMC lacks is one line at the debug level
  with the key's name. Every other refusal is a warning with its reason
  (`Access`, `Size`, `Command`, `Message`) and the bytes written. The
  answer is the same code for each, as before (mark D).
- **At a panic** the kernel writes `MBSE` = `panb` and `MBSE` = `pane`.
  The model keeps them and does nothing, as for every code that is not
  an action.

## Y16: the restart

- **Who registers the routine.** The PMU driver below the SMC's nub. The
  watchdog driver is the kernel's halt and restart handler and calls
  that routine (the panic text of MC7b said so). With the SMC started
  the PMU driver asks for the info of `MBSE` twice at about 9 s.
- **The restart** (run `a2`, and 37 more restarts). In the shutdown
  notification the kernel writes `MBSE` = `rest`. Then the NVMe driver
  flushes, deletes its I/O queues and shuts the controller down (three
  commands and the shutdown bits of `CC`). 80 to 300 ms after the
  warning the kernel writes `MBSE` = `phra` through the mailbox, which
  it polls here, and the model resets the machine.
- **The boot after it** runs as the first: the seven other CPUs start
  8 s after the reset, the ANS2 9 s after it, the SMC conversation is
  the same, and the restore system asks for the next restart after the
  same time. The NOR flash keeps the NVRAM store over the reset.

## Y17: the shutdown of the USB host driver (open)

- **What is seen.** In 10 of 48 restarts (runs `a4`, `g2`, `g5`, `m6`,
  `m8`, `p2`, `p4`, `q1`, `v1`, `v3`) the warning `rest` is written, the
  NVMe shutdown completes as in a good restart, and then nothing: all 8
  vCPUs idle, the kernel's periodic work goes on, the SMC is polled.
  After 4 s the power management root says that the restart still waits
  on the USB host driver of the T8103. It happens at the first restart
  as well as at a later one.
- **Where the two cases part: at 13 s, not at the restart.** Each USB
  controller is brought up once at boot (PHY, DART, xHCI reset and
  setup, run, save of the registers, stop, PHY down: 145 accesses of
  `usb-drd`, the same sequence in every run) and is not touched again,
  also not at a good restart. In a controller that later hangs, the PHY
  comes up a second time 20 ms after the first power-down, the DART is
  set up again and the xHCI is reset and set up again (58 more accesses
  of `usb-drd`), and the sequence ends after the read of the pipe
  handler's mux control (+0xc of the block at +0x804000 of the
  controller), where the first bring-up went on 100 ms later. The
  controller then stays up until the restart, whose shutdown does not
  end.
- **A lead for the trigger.** In run `v3`, between the first power-down
  of controller 0 and its second bring-up, the kernel handled AIC lines
  850 and 851 (`apciec1` and its DART). In the good run `v2` it handled
  none of the two in that window. So the order of the start of the
  Thunderbolt PCIe controller and of the idle power-down of the USB
  controller may be the race. Not followed further.
- **Not the cause:** the SMC (it answers during the hang), the NVMe
  shutdown (the same in both cases), a lost interrupt of the mailbox.
- **What it needs** is K4 of the design (USB under Apple's driver: the
  PHY, the pipe handler, the port controllers), which is not built.

## The tests

- `apple::macos_tree::tests::the_nub_of_the_smc_says_that_the_coprocessor_runs`
  (`vmlab-hv-vmm`): the two fills over a file that says 0, no segment,
  what the file has stays, a tree without the nub gets no node.
- `apple::smc::tests::the_client_of_macos_boots_the_smc_and_restarts_the_machine`
  (`vmlab-hv-devices`): RTKit in the order of run `a1`, `INITIALIZE`,
  the error with the id for keys that a Mac mini lacks, the GPIO
  commands that the SMC refuses, the info of `MBSE`, and `rest` then
  `phra` as the reset.
- The reset of the machine by `MBSE` on the machine's bus was a test
  before this card
  (`apple::tests::the_smc_resets_or_powers_off_the_machine_by_the_pmic_flag_on_the_spmi_bus`).

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| `pre-loaded` and `running` = 1 on `iop-smc-nub` | TR (the trace), and the J293's registry for the sizes and the values | another macOS version that wants a segment or a region for the SMC |
| `rest` then `phra` restarts | E (Linux's `macsmc-reboot.c`), TR (the kernel writes the same) | none seen |
| Keys of a battery and a lid get the error | E (Linux names them for laptops), D that a Mac mini's SMC lacks each | a driver of the installed system that needs one of them |
| The thirteen sensor keys get the error | D | the sensor driver logs a failure each second; a thermal policy of the installed system may want values |
| GPIO commands 0, 4 and 6 refused | D | a driver that needs a pin of the SMC as an interrupt |

## What the RAM disk system does now

One boot, from run `a2` and `a4`: 88 AIC lines unmasked, vCPUs 0 to 3
run (10, 4.4, 3.5 and 1.3 billion instructions in 150 s) and 4 to 7
stay near idle (about 14 million each), the watchdog is written at boot
only and resets nothing in a good restart. launchd starts the shutdown
about 30 s before the restart. The system restarts in a loop, about
every 110 s of host time with one run on the host: it expects a host on
USB (Q40, Q43).

## Risks

- **R1. Y17.** One restart in five ends in a panic and a watchdog reset
  in place of a clean reset. The loop goes on either way.
- **R2. The counter is not reset.** After a reset of the machine the
  kernel's time goes on from the time before the reset: the model's
  counter does not start at 0 again as a real M1's does. No stop
  follows from it here.
- **R3. The power-off path is not run.** The restore system only
  restarts. Linux powers off with `MBSE` = `off1` after it set the
  PMIC's shutdown flag. Whether Apple's PMU driver does the same is not
  seen.
- **R4. An early panic under load.** In 1 of about 60 boots (run `n1`,
  ten runs side by side on the host) the kernel panicked at 16 s, wrote
  `panb` and `pane`, and the watchdog reset the machine. The panic text
  was gone after the reset. Not seen again.
- **R5. The SMC never notifies.** The kernel writes `NTAP` = 1. No
  event of the SMC (a button, a lid, a sensor limit) reaches it.

## The runs

All on helios, in `b2789`, the 13.5 boot set read in place from
`b2756/set`, 8 GiB, 8 vCPUs, no NIC, the RAM disk root, a blank disk of
16 GiB on the ANS2 for each run. "Scratch" is the branch with log lines
that are in no commit.

| Run | Build | Result |
|---|---|---|
| `a1` | V3aa, 40 s | the SMC starts: 446 messages on endpoint 0x20, 439 errors for keys |
| `a2` | V3aa, 150 s | the restart at 114 s: `rest`, `phra`, the reset, the second boot |
| `a3` | V3aa and the new log, 25 s | the refused GPIO commands with their bytes |
| `a4` | the same, 285 s | the first restart good, the second hangs: Y17, the panic 29 s after the warning |
| `a5`, `h1`, `g1` to `g6` | scratch (NVMe lines), 240 s, up to six side by side | 11 good restarts, 2 hung (`g2`, `g5`); the NVMe shutdown is the same in both cases |
| `k1` to `k6`, `m1` to `m8`, `p1` to `p6`, `q1` to `q6` | scratch (every device access after the warning, or of the USB range), 128 to 150 s | 21 good, 5 hung; no access of a USB controller after 60 s in either case |
| `n1` to `n10` | scratch, ten side by side, 130 s | too slow for a restart; R4 |
| `u1`, `v1` to `v6` | scratch (the USB range from the start), 60 and 150 s | 4 good, 2 hung (`v1` controller 1, `v3` controller 0); the second bring-up at 13 s |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `7527b12c9`. Both
are checked again after the last commit, with the result in the card's
report. No file was taken out of the boot set. The work folder `b2789`
holds scripts, logs of our models and the builds. The runs, the blank
disks and the builds are removed after the last run. No `vmlab-hv` of
the work folder runs.

What left helios: vmlab-hv's own log lines, counts, times, key names of
the SMC protocol, addresses of the public map, and kernel log lines
through the masks of #2775. Slips, none in a commit:

- **S1.** The summary file `g-m1.txt` of card #2784, read at the start
  of this card for its run script, printed the panic line of run `m1`
  into the session.
- **S2.** The tool that prints masked lines of the serial log printed
  two lines of the restore daemon with a time of day. The mask did not
  know that form.

## Questions for the operator (MC7c)

- **Q45. Y17.** One restart in five hangs in the shutdown of the USB
  host driver, because a USB controller was brought up a second time at
  13 s and stays up. Recommended: a card for the USB controllers under
  Apple's driver (K4), starting from the lead above: the order of the
  Thunderbolt PCIe controller's start and the USB controller's idle
  power-down, and what the pipe handler's mux control is read for.
- **Q46. The counter at a reset (R2).** Recommended: start the counter
  at 0 at a reset of an `apple` machine, in a card of its own, with a
  test, since a snapshot and the timers hang on it.
- **Q47. The thirteen sensor keys.** Recommended: leave the error
  answer until a stop of the installed system needs a value. A value of
  ours would be marked D.

## Sources read (MC7c)

`MC6-REPORT.md` (MC7b, MC12c) and `DESIGN.md` (KX1, K2, K4) of this
repo, `apple/smc.rs`, `apple/rtkit.rs`, `apple/asc.rs`, `apple/ans.rs`,
`nvme/mod.rs`, `apple/cpu.rs`, `apple/pmgr.rs`, `apple/macos_tree.rs`.
T4, Linux: `drivers/gpio/gpio-macsmc.c` of the Asahi tree (the command
numbers, the fields of the configuration command, `get_direction`), and
the sources that `smc.rs` names. T3, `xnu-8796.141.3`:
`iokit/Kernel/IOPlatformExpert.cpp` (`PEHaltRestartInternal`: the
timeout thread and its panic) and `iokit/Kernel/IOPMrootDomain.cpp`
(`handlePlatformHaltRestart`), from memory of the published source. The
xHCI specification for the register offsets of the access log. The
J293's registry (connection `m1`): names of nodes, drivers and
properties, lengths, and the values of five flags of 4 bytes on
`iop-smc-nub`. Nothing was copied.

# MC12d: the root authentication (S9) measured, a seal writer, and the chain behind it (card #2787)

## The result in short

- **S9 is passed on the committed build.** The 13.5 kernel roots from the
  snapshot of a system volume that our composer sealed, and its APFS
  driver says that it validated the on-disk root hash (run n1, no scratch
  hook). No ST3 at S9: the driver checks no signature of Apple in the
  blob. It compares the blob with the seal of the volume.
- The composer now makes the system volume again: sealed, with one
  snapshot, its file data at the addresses of the user's image. The boot
  stage reads the root hash and the snapshot's name from the disk at each
  start and writes two properties.
- S10 (the Preboot volume refused for its feature flags) is fixed.
- **S11 and S12** (the exec of the first process fails) had one cause:
  the seal writer ordered the file extent tree as bytes. Fixed. The
  design D2 (a compressed file becomes plain data, as on Apple's sealed
  volumes) is built too.
- **The first process of the composed OS root starts** (run n3). **The
  chain stops at S13**: its dynamic loader finds no system library. That
  is the cryptex stop (B4, MU17). It is not built: see "S13" below.
- Q1 of MC12c is answered: O2 was done, then O1 was built.

## Measured for S9 (names, counts, sizes, offsets only)

- **F1. The root hash file.** An IM4P of 229 bytes with a payload of 208
  bytes: a header of 16 bytes, the same in all 5 root hash files of the
  restore image, then 3 slots of 64 bytes, each a SHA-256 in its first 32
  bytes. The files of the volumes that the image ships sealed (the
  BaseSystem and the two cryptexes) fill slot 0 only. The file of the OS
  image fills 3 slots. Slot 0 of the BaseSystem's file equals the root
  hash in the integrity object of the BaseSystem's volume (answers O20).
  A slot is not the digest of an `mtree` file.
- **F2. Where the driver reads.** `system-volume-auth-blob` is a property
  of `/chosen/secure-boot-hashes`, not of `/chosen` (a trace of names:
  the driver walks the children of `/chosen`). `root-snapshot-name` is a
  property of `/chosen`. The two names lie at `__PRELINK_TEXT+0x8e4792`
  and `+0x8e47af` of the kernel collection.
- **F3. The OS volume as the image has it (not sealed), runs a0 to a3.**
  Without the properties: S9 as MC12c saw it. With the payload of the OS
  image's root hash file in the right node the driver takes the blob
  without complaint, then finds no snapshot to root from, mounts the live
  volume, and the kernel panics as before.
- **F4. The Apple-sealed BaseSystem volume with its own blob, no
  snapshot (run b1):** the driver itself panics: no root snapshot.
- **F5. The same with one scratch snapshot and its name (run b2):** the
  driver roots from the snapshot, validates the root hash, and the first
  process of a composed root starts.
- **F6. What is compared.** One bit of slot 0 changed (run b3): panic,
  root hash not validated. Either half of the header zeroed (runs xh0 to
  xh2): authentication error. Snapshot present and no name (run b4):
  panic, no root snapshot. So the header, slot 0 and both properties are
  required, and slot 0 is compared with the seal of the snapshot.
- **F7. The layout of an Apple-sealed volume (the BaseSystem).** The
  file-system tree is hashed and headerless (tree flags 0x1c2, node flags
  0x1a leaf, 0x18 index, 0x19 root), its 5557 nodes are named by object
  map entries with the no-header flag, an index value is 40 bytes (the
  child's identifier less the root's, then the hash of the child). The
  integrity object is version 2, hash type 1, root hash at offset 128.
  The file extent tree is physical with keys and values of 16 bytes. 89
  nodes carry free lists, so the shape of Apple's tree cannot be made
  again from the records.
- **F8. File data hashes (O9, answered).** 130,582 of 130,582 records
  hold: the key is the logical byte offset, a multiple of 4 blocks, each
  record covers at most 4 blocks, they follow each other from zero to the
  size rounded up to a block, a record may span two extents, and the hash
  is SHA-256 over whole blocks. The checker now holds a sealed volume to
  this (rule `file-data-hash`).
- **F9. The OS volume.** 1,415,435 records in 35,813 nodes, 241,171 file
  extents over 185,677 streams (94,315 of inodes, 91,362 of attributes),
  no hole, no flag bit, no crypto identifier, no shared block.

## The design

- **D1. Our own seal (O1).** The root hash of the restore image's file
  is the hash of the tree that Apple's installer builds, and F7 says that
  tree cannot be made again. So the composer seals the volume with its
  own tree and the boot stage hands the kernel the hash of that tree.
  The header of the blob is not in the repository: the build puts the
  user's root hash file on the Preboot volume, and the boot stage takes
  the 16 bytes from there at each start (C2). ST5 holds: no check is
  off. The driver compares the blob with the volume as on a Mac, and a
  changed volume fails (the driver's own check, F6).
- **What stands in for what.** On a Mac iBoot writes the blob after it
  checked the root hash file against the machine's manifest (B3). Here
  nothing checks the user's image against Apple: the composer made the
  volume from it. That is the same position as MC14's boot set.
- **The table rule of Q8 = O2.** The fills wrote one property of a
  manifest node, `BNCH`. `system-volume-auth-blob` is a second row under
  the nodes that the table test guards (`secure-boot-hashes`). The card
  asks for it. The test now holds the table to these two rows. See Q1.
- **D2 (built).** The remake writes each compressed file as plain data:
  it decodes the file, places the data in blocks past the last file
  extent of the source, gives the inode a data stream, clears the
  compressed flag, and drops the two attributes and the resource fork's
  stream. The data is decoded again when the disk is written and is held
  nowhere (`inplace::Made`, `reseal::Decoded`). Size: 108,474 files,
  91,362 of them with the data in a resource fork stream (9.56 GB decoded
  from 4.44 GB), 17,112 of kind 9 (stored data behind one marker byte)
  with 1.5 MB in all. The compose of the real image takes 201 s with it,
  74 s without.
  **What D2 rests on:** the Apple-sealed volume of the restore image has
  0 compressed files and 0 attribute streams, and the same file is plain
  data there. **What it does not rest on:** a boot that fails without
  it. The failure that led to it (S11) had the cause of S12. Whether the
  13.5 driver reads a resource fork stream of a sealed volume was not
  tested after the fix of S12.

## What was built

- `apfs::write::btree`: `TreeSpec::hashed` (`Hashed`), the hashed
  headerless tree.
- `apfs::write::volume`: `VolumeSpec::seal` (`Seal`), `VolumeSpec::
  features`, `file_info`, `file_infos`: the file extent tree, the file
  data hashes, the integrity object, the superblock's fields.
- `apfs::write`: a volume of the caller's records may keep file data at
  blocks the caller names (`omap_of`, `write_around` places its objects
  around them).
- `apfs::write::reseal`: `remake`, the user's volume as a sealed
  `VolumeSpec` with a snapshot, the kept ranges and the made files
  (`MadeFile`, `Fork`, `Decoded`). `apfs::write::inplace`: `Made`,
  `Composed::made`. `content::decompressed` reads decmpfs kind 9.
- `apfs::write::disk`: `compose` uses it (`Disk::system` is now
  `System`). `boot_volume` gives `RootAuth` (the snapshot's name and the
  blob), `auth_blob`, `root_hash_member`.
- `apfs::volume`: `Volume::entries`. The key order of file extents,
  sibling links and file data hashes is by number.
- `apfs::check`: the rule `file-data-hash`, and the key order of the
  file extent tree (`volume::fext_key_order`).
- `vmm::apple::macos_tree`: `Inputs::root_auth` (`RootAuth`), two rows
  V3f. `vmm::apple`: `user_tree` fills them from the disk.
- `template::macos`: `boot_objects` takes the OS member and adds its
  root hash file. `compose_disk` reads it from the restore image.
- No change of `vmlab-hv-proto`.

## The stops

| Stop | What | Where | Kernel time | State |
|---|---|---|---|---|
| S9 | the root is not authenticated | the kernel's mount of the root, after the APFS driver found no blob and no snapshot | 43.958 s | **passed** (D1) |
| S10 | the Preboot volume is refused: unsupported incompatible features | the APFS driver's mount of the second volume, after the first process started (run b2) | not read | **fixed**: a case-insensitive volume carries the case flag alone, as Apple's do |
| S11 | the exec of the first process fails with errno 8, after a read of an attribute of the file fails with errno 2 | `kern_exec.c`, the load of the init program | not read (the console of run n1 gave no time) | **fixed** with S12 (the same lookup, on the resource fork's stream) |
| S12 | with D2: the exec of the first process fails with errno 2, after the driver's block map of the file fails with error 2 at offset 0 | the same place (run n2) | not read | **fixed**: the file extent tree is ordered by the stream and the address as numbers |
| S13 | the first process starts and its dynamic loader ends it: the system library is not loaded | user space, then the kernel's panic that the init process failed to start (run n3) | not read | **open**: the OS cryptex (B4, MU17), not measured |

- **S11, the cause (measured).** The first process's file on the OS
  volume is a compressed file: the compressed flag, a `com.apple.decmpfs`
  attribute of 16 bytes, and the data in `com.apple.ResourceFork`, a
  stream of 1 extent. On the Apple-sealed BaseSystem volume the same
  file is a plain data stream with no attribute, and that volume has 0
  attribute streams. An open driver (linux-apfs-rw) reads an attribute
  stream of a sealed volume through the file extent tree, as our volume
  has it, so the layout is the documented one.
- **S12, the cause (measured: structural numbers of the file extent
  tree, Apple's and ours).** Apple's keys rise as two numbers, the
  stream and the logical address. Ours were sorted as bytes, so stream
  256 came before stream 17, and a lookup by number found nothing. The
  checker had no order rule for this tree. It has one now, and the seal
  tests fail on the old order.
- **S13 (open).** The kernel loads the first process and its dynamic
  loader from the composed root, and the loader ends the process: the
  system library is not loaded. The kernel panics: the init process
  failed to start, exit reason namespace 6 (the loader's). Measured on
  the composed root (names and modes only): the volume has no system
  library file and no `System/Library/dyld`, and `System/Cryptexes/OS`
  and `System/Cryptexes/App` are symbolic links (the first with the
  attribute `com.apple.fs.altlink`). So on 13.5 the shared cache with
  the system library is only in the OS cryptex, one of the two cryptex
  images of the restore image, each with a root hash file (F1) and a
  trust cache. What is not known: who makes the cryptex reachable before
  the first process runs (the kernel, from which volume and by which
  properties), and whether that step checks a manifest that Apple signs
  for one machine (ST3). This card did not measure it. The next step is
  the measurement of O2's kind: a trace of names of what the kernel asks
  for between the root mount and the load of the first process, then a
  design. No design is written here, because the measurement decides
  between a graft of the image (the Mac's way) and files on a volume.
- Two more differences seen and left, with no stop tied to them: the
  integrity object's identifier is the root's less 2 on Apple's volume
  and less 1 on ours, and Apple's tree info has the flag 0x2 (sequential
  insert) that ours has not. The 12 bytes after `apfs_fext_tree_type` of
  Apple's superblock are not zero, and ours are (the reserved type and
  identifier of the reference).
- The machine restarts after the panic and repeats (run n1 saw 3
  rounds). The console of the runs n1 to n3 carried no kernel time, so
  the table has none for S11 to S13.

## The tests

- `seal_tests` (5): a sealed volume with a snapshot is accepted and
  reads back, the unsealed form is unchanged, a changed byte is refused
  by name (`file-data-hash` twice, `node-hash`), a sealed volume of the
  caller's records and blocks, the index value of a hashed tree.
- `disk_tests`: the composed disk's system volume is sealed with the one
  snapshot, the file data blocks are the user's, the boot volume gives
  the made-up header with the volume's root hash, a disk without a root
  hash file gives the root and no authentication, the three volumes of
  the composer carry the case flag alone, a sealed source is sealed
  again, and a compressed file (data in a resource fork stream of three
  chunks, a stored one, an empty one) reads back as plain data.
- `macos_tree::tests`: the two properties are written from the inputs
  and stay away without them, and the table test of the manifest nodes.
- `template::macos::tests`: the build of a made-up machine puts the root
  hash file on the Preboot volume, and the boot objects are the boot set
  and that file.
- The reader and the checker are the ones of MC12a, written apart from
  the writer (AW12).
- On the real image (helios, `VMLAB_MACOS_COMPOSE_WORK`): the disk
  composes in 74 s and the checker accepts it in 7 s. A first run was
  refused for 7356 streams by `file-data-hash`: the writer ordered the
  keys of file data hashes as bytes. Fixed, with a made-up file past 64
  KiB.

## The runs

| Run | Disk | Blob | Snapshot name | End |
|---|---|---|---|---|
| a0 | OS volume kept, not sealed | none | none | S9 |
| a1 to a3 | the same | payload of the OS image's file, variants | none, or a name | blob taken, no snapshot, S9 |
| b1 | Apple-sealed BaseSystem volume kept | its payload | none | the driver's panic: no root snapshot |
| b2 | the same with a scratch snapshot | its payload | the snapshot's | rooted, hash validated, first process, then S10 |
| b3 | the same | one bit of slot 0 changed | the snapshot's | panic: root hash not validated |
| b4 | the same | its payload | none | panic: no root snapshot |
| xh0 to xh2 | the same | half of the header zeroed | the snapshot's | authentication error |
| t1, f1 | OS volume | payload | none | name trace and the offsets of F2 |
| n1 | composed by the committed build | filled by the boot stage (208 bytes) | filled by the boot stage | S9 passed, S11 |
| n2 | the same with D2 | the same | the same | S9 passed, S12 |
| n3 | the same with the file extent tree in order | the same | the same | S9 passed, the first process starts, S13 |

## Questions for the operator (MC12d)

- **Q1.** The rule Q8 = O2 let the fills write one property of a
  manifest node. This card adds `system-volume-auth-blob` under
  `/chosen/secure-boot-hashes` by its own text. Confirm that the rule
  now reads "`BNCH` and the root hash of the volume on the disk", or
  name another place for the decision.
- **Q2.** D2 changes how the disk holds the user's files: a compressed
  file becomes plain data, as Apple's sealed volumes hold them. The
  bytes a program reads are the same, the system volume takes 9.56 GB
  more, and the compose takes 201 s. It is not proven needed (see D2).
  Keep it, or take it out and test a boot without it.
- **Q3.** S13 is where this card ends, by the size of the run and not
  by an ST3 stop: nothing measured so far says that the cryptex needs
  Apple's signature. A next card should measure it first.
- **Q4.** The made-up agent: the compose on helios found no agent of
  MC13 for `macos-aarch64` and used made-up bytes. MS5 needs the real
  one installed there.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0, `git status
  --porcelain` empty. After: see the card's result.
- The root hash files, the composed disks and every file taken from the
  restore image stayed in `b2787` on helios and are removed at the end
  of the card. No hash, header byte or other value of them is in a
  commit: the tests use made-up payloads.
- Slips, none in a commit: (a) console lines of the APFS driver with its
  function names were printed into the session more widely than a
  question needed, several times (the first baseline printed more than
  40 lines over repeated boots, runs n1 and n2 printed 16 each, and a
  window of run n2 printed 23 lines of an audio driver's errors and one
  line of the APFS driver with a file's two sizes). (b) Lines of the
  kernel log about power management came with a summary tool's tail.
  (c) A loose pattern let one unrelated driver line a run through in the
  header test. (d) The names and sizes of the properties of
  `secure-boot-hashes` of the J293 were read with `ioreg`.

## Sources read (MC12d)

- Apple File System Reference (published): sealed volumes, the
  integrity metadata, the hashed tree, the file extent tree, file info
  records, snapshots.
- XNU (APSL, published): `bsd/kern/bsd_init.c` and `kern_exec.c` for the
  panics' places, `bsd/kern/decmpfs.c` and `bsd/vfs/vfs_xattr.c` for the
  attribute read.
- linux-apfs-rw `xattr.c`, `extents.c`, `compress.c` (GPL, read for
  behaviour only, nothing copied): where an open driver finds the
  extents of an attribute stream on a sealed volume.
- The registry of the J293 through `ioreg`: names and sizes.
- Our model's logs and the guest's console.

# MC14a: the composed disk holds the built `macos-aarch64` agent or the build refuses, and the directory of the agent's log is written (card #2795, Q4 of MC12d)

Card #2795, 2026-12-19. Base: `next` at `0ac4cc512`. Work folder on
helios: `b2795`. By V6 and MD10 this section holds names, counts, sizes
and modes only. Nothing of an Apple file was printed or read here but the
names of the four volumes and the table names of the `OS` member, which
MC12c printed before. No Apple binary was read, and no setting turns a
check of the guest off.

## The result in short

- **A1. The made-up bytes came from a test, not from the build.** The
  build (`template::macos::prepare`) asked
  `agent_asset::ensure_agent_asset` and refused without an agent. The
  compose on helios in MC12c and MC12d was the test
  `the_users_restore_image_composes_a_disk_the_checker_accepts`, which
  caught that refusal and put bytes of its own. It no longer does.
- **A2. Why no agent was found on helios.** The lookup reads
  `$VMLAB_GUEST_ASSET_DIR/agent/macos-aarch64/`, then
  `/usr/share/vmlab/guest/agent/…`, then
  `~/.local/share/vmlab/guest/agent/…`. On helios the variable was
  unset and neither folder exists. The merge bar builds the agent
  (`just ci::guest-macos-cross-build`), but into
  `$VMLAB_TARGET_ROOT/ci-agent-dist/macos-aarch64/`: a layout with no
  `agent/` level, which no value of the variable can name.
- **A3. The fix of the lookup.** The gate's dist folder has the layout of
  `guest/dist` now (`ci-agent-dist/agent/macos-aarch64/`), so
  `VMLAB_GUEST_ASSET_DIR=$VMLAB_TARGET_ROOT/ci-agent-dist` gives a macOS
  M1 build the agent of the gate with its `VERSION` stamp, the way
  `VMLAB_GUEST_ASSET_DIR=guest/dist` gives a developer's.
- **A4. The build refuses what is not the agent.** `template::macos::agent_in`
  is the one place the build takes the agent from. It refuses a missing
  agent and a missing stamp with the words of `agent_asset` (the folders
  searched and `guest/build-agent.sh macos-aarch64`), and it refuses a
  file that the machine cannot run (`check_agent`: a thin 64-bit Mach-O
  executable for arm64 that names a code signature), naming what is wrong
  and the same command. The build asks for the agent before it hashes the
  restore image, so the refusal comes at once.
- **A5. One fault in the launch description's surroundings, fixed.** The
  description names `/var/log/vmlab-agent.log` as the daemon's standard
  error. launchd makes that file when it is missing, and no directory
  above it. The composed data volume had `private/var` and nothing in it
  (FB2). The composer writes `private/var/log` now, mode 0755,
  root:wheel. The rest of the description is as launchd asks (table
  below).
- **A6. The real disk holds the built Mach-O.** On helios the composed
  disk's data volume gives back the agent with 704,272 bytes, equal to
  the built file byte for byte, and `scripts/macho_signature.py` accepts
  the file read back (arm64, ad hoc signed).

## The launch description against launchd's open documentation

Sources: launchd.plist(5) and launchctl(1) as published with macOS, and
Apple's "Creating Launch Daemons and Agents" (Daemons and Services
Programming Guide). Not measured on a boot: the composed disk stops at
S13 (#2793) before launchd reads `/Library/LaunchDaemons`.

| # | What launchd asks | The composed data volume | Result |
|---|---|---|---|
| L1 | A third-party daemon's description is in `/Library/LaunchDaemons` | `Library/LaunchDaemons/dev.vmlab.agent.plist`, under the firmlink that covers `/Library` | as asked |
| L2 | The description is owned by root and not writable by group or others | 0644, root:wheel, and each directory above it 0755, root:wheel | as asked. The guide's text also says "600 or 400" in brackets, which is narrower than its own sentence. 0644 is what the Intel installer writes, and that one is verified live on macOS 26 |
| L3 | `Label` is there and unique. By convention the file has the label's name | `dev.vmlab.agent` in `dev.vmlab.agent.plist` | as asked |
| L4 | `ProgramArguments` starts with the program's path | `/Library/vmlab/vmlab-agent`, absolute. The file is at `Library/vmlab/vmlab-agent`, 0755, root:wheel | as asked |
| L5 | `StandardErrorPath`: launchd creates the file when it is missing. The text names no directory | `/var/log/vmlab-agent.log`. `/var` is the system volume's link to `private/var`, and `private/var/log` was not on the data volume | **fixed**: the directory is written |
| L6 | `RunAtLoad`, `KeepAlive`, `EnvironmentVariables` | as the Intel installer's text, byte for byte (a test compares the two) | as asked |

What the open texts do not say, and stays open until a boot: whether
launchd of 13.5 starts a daemon whose log directory is missing (the fix
makes the question moot), and whether the background task management of
13 holds back a description that no installer registered.

## The change

- `src/template/macos.rs`: `agent_in` and `check_agent`, and `prepare`
  takes the agent through them, before the check of the restore image.
  The helios compose test takes the agent the same way and fails with the
  build's refusal when there is none. It reads the agent back from the
  composed disk, compares it, prints its size, mode and owner, and leaves
  it in the work folder as `agent-on-disk`.
- `.just/ci/mod.just`: `agent_assets` and `agent_dist` (A3).
- `hv/crates/vmlab-hv-firmware/src/apple/apfs/write/content.rs`:
  `LOG_DIR`, written by `data_files`. A firmlink list that covers no
  `/private/var/log` is refused by that name, as one that covers no
  `/Library` was. FB2 and FB4 say it.
- `…/apfs/volume.rs`: the reader's `Inode` gives `owner` and `group`
  (`j_inode_val_t`, page 74), for the tests.

## The tests (made-up bytes only)

- `template::macos::tests`: the build takes the built agent with its
  stamp from the first folder that holds one. A build without the agent,
  or without its stamp, refuses and names the build command and the
  folder. A file that is not the agent is refused in six forms: the
  made-up bytes that MC12c put on the disk, a short file, another CPU, a
  file that is no executable, an unsigned one, and a table of load
  commands past the end. The Mach-O of the tests is a header and two
  commands that the test writes from the published format's numbers.
- `content_tests`: on a made-up composed volume, L1 to L5 hold: the
  label's file name, the program path, the owner and mode of the
  description, of the agent and of every directory above them, and the
  log directory with no log file in it. A firmlink list without the log
  directory is refused.

## The runs on helios (`b2795`, commit `0745e307a`)

| Run | Agent in reach | End |
|---|---|---|
| r0 | none (`VMLAB_GUEST_ASSET_DIR` unset) | the test fails in 0.01 s with the build's refusal: the folders searched and `guest/build-agent.sh macos-aarch64`. The work folder stays empty |
| r1 | `VMLAB_GUEST_ASSET_DIR=$VMLAB_TARGET_ROOT/ci-agent-dist`, built by `just ci::guest-macos-cross-build` (704,272 bytes, stamp `agent=0745e307a`) | disk of 21,474,836,480 bytes, four volumes, the checker of MC12a: accepted, 0 violations, 1 note. Agent on the disk: 704,272 bytes, 0755, owner 0:0. `cmp` with the built file: exit 0. `scripts/macho_signature.py --arch arm64` on the file read back: exit 0, ad hoc. Launch description 631 bytes, 0644, owner 0:0. Log directory 0755 |

Run r1 took 1307 s to compose and 256 s to check: a debug build on a
host with a load of 19. MC12d measured 201 s.

## Open

- **O1.** The checker gave 1 note in r1 and 0 in MC12c. The test prints
  the count only, and MC12d changed the system volume between the two
  (the seal). Which change brings the note was not measured.
- **O2.** A real `vmlab template build` of a macOS M1 template on helios
  was not run: it ends at the seal, in the template store. The steps up
  to the seal ran (r1). Whoever runs the full build on helios sets
  `VMLAB_GUEST_ASSET_DIR` as in A3, or installs the agent into
  `~/.local/share/vmlab/guest/agent/macos-aarch64/`.
- **O3.** L5 and the two open points under the table wait for a boot
  that reaches launchd's scan (behind S13, #2793).

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0, `git status
  --porcelain` empty. After: see the card's result.
- The composed disk, the boot set and `agent-on-disk` stayed in `b2795`
  on helios and are removed at the end of the card. No VM and no daemon
  was started.
- Slips: none with an Apple file. The session ran one `git fetch
  --dry-run` in the workspace against the card's rule. It printed nothing
  and changed nothing.

## Sources read (MC14a)

- launchd.plist(5), launchctl(1) (published man pages): the keys, where
  descriptions lie, the ownership rule, `StandardErrorPath`.
- Apple, "Creating Launch Daemons and Agents" (published guide): the
  folders and the ownership rule.
- hier(7): `/var` on macOS.
- `mach-o/loader.h`, `mach/machine.h` (published): the four numbers of
  `check_agent`, the same that `scripts/macho_signature.py` uses.
- Our own code: `src/agent_asset.rs`, `guest/build-agent.sh`,
  `src/template/bootstrap/macos-install.sh`.

# MC12e: the OS cryptex (S13) passed by the shared cache on the sealed system volume (O3), launchd runs from the composed root, and the chain to S16: the data protection of the SEP (card #2793)

Card #2793, 2026-12-19. Base: `next` at `b05f2dcae` (MC12d and MC14a
merged). Work folder on helios: `b2793`. Two workers: the first measured
S13, built S13a, D3 and S14 and found S15; the second built D4 (S15),
measured S16 and wrote this section. By V6 and MD10 this section holds
names, counts, sizes, roles and offsets only. The console has no kernel
time on these lines, so the times are host seconds from the start of a
run. No Apple binary was read or patched, and no setting turns a check
of the guest off (ST5).

## The result in short

- **S13 is passed on the real build, by O3** (run c0): the composer puts
  the dyld shared cache files of the OS cryptex into
  `System/Library/dyld` of the system volume it seals again (design D3).
  The loader of the first process finds them there, and **launchd runs
  from the composed root**. No ST3: on this path nothing asks for a
  manifest signed for the machine.
- S13a (the Preboot directory not found), S14 (the boot task fsck fails)
  and S15 (no xART volume) are fixed, one commit and a test each.
- **The chain stops at S16**: the boot task of data protection fails
  because the SEP holds the state it needs. That is the SEP (B5, EM4,
  DP2), not an Apple signature. The model has no SEP service (Q14 = O1),
  and E4 leaves EO1 and EO2 to the operator. Q1 below.
- The agent (MS5) was not reached: launchd panics at S16 before the
  launch daemons.

## Measured for S13

- **The open sources (T3: XNU 8796.141.3, dyld 1066.10).** The open
  kernel grafts no cryptex at boot. The dynamic loader of the first
  process asks for it: in pid 1 it calls `ignite()` of libignition
  (closed, linked into dyld), which returns a cache directory and the
  cryptex root. The kernel side is the `graftdmg` call, then
  `FSIOC_GRAFT_FS` of the APFS driver with a manifest and a payload file
  (`vfs_syscalls.c`). When `ignite()` returns no cache and an error that
  does not halt, dyld goes on to the system cache directory
  `/System/Library/dyld/` (`DyldProcessConfig.cpp`). The kernel maps a
  cache file there when its code directory hash is in a trust cache of
  the static or boot cryptex kind, or else when root owns it and it has
  the restricted flag (`vm_unix.c`).
- **The boot (run m0, the build of MC12d).** libignition mounts the
  Preboot volume itself and fails to open the directory of the group
  with error 2. The name it asks for is the identifier of the system
  volume (equality only). That was S13a. With S13a (run g0) the next
  stage of libignition looks for the cryptex files in that directory,
  ends with error 8, and dyld disables ignition and goes on to the
  system cache directory: the non-halting path of the source.
- **The OS cryptex member (names, sizes, flags).** A raw APFS container
  of 4,431,282,176 bytes (no UDIF, no GPT), with one sealed volume,
  case-insensitive. Its cache directory holds 14 files, 10,832,939,686
  bytes decoded. Each is compressed (decmpfs kind 14, LZBITMAP, its data
  in the resource fork), owner 0, group 80, with the restricted flag.
  So an Apple-sealed volume holds compressed files, which D2 of MC12d
  had assumed it did not.

## The options weighed (S13)

| Code | Option | What was measured | Outcome |
|---|---|---|---|
| O1 | the cryptex composed by us with its own root hash and trust cache | the graft is asked for from user space, by a closed library, with a manifest whose check is not in the open source | not built: O3 needs neither the graft nor a manifest |
| O2 | a Permissive policy signed by the SEP stand-in (Q38 = O1) | the graft is never reached: libignition stops on the missing files before any policy is read | not built |
| O3 | the cache where dyld also looks | the path exists in dyld 1066.10 and the kernel maps a root-owned, restricted file there | **built (D3), S13 passed** |

## The designs

- **D3 (S13).** The composer reads the cache directory of the OS cryptex
  (`disk::Inputs::cryptex`), decodes each file through our LZBITMAP
  decoder (`apple::lzbitmap`, decmpfs kinds 13 and 14), and writes it as
  plain data into `System/Library/dyld` of the system volume it seals,
  with the owner, group, mode and flags of the cryptex's file less the
  compressed flag. The seal covers the new files. The template build
  takes the cryptex member out of the restore image into the work
  directory and removes it after the compose. The disk's default size is
  40 GiB (`template::macos::DEFAULT_DISK`).
- **D4 (S15).** The composer adds a second GPT partition after the main
  one, of the iSC type, named `iBootSystemContainer`, 1 GiB and 1 MiB,
  with an APFS container of three empty volumes: `iSCPreboot` (Preboot
  role), `xART` (role 0x100) and `Hardware` (role 0x140), as on the disk
  of an Apple silicon Mac (the Asahi Linux documentation of the
  partition layout). The boot stage still takes the one partition of
  the APFS type.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S13a | libignition does not find the Preboot directory of the group | user space, the loader of pid 1 (run m0) | not read | **fixed**: with no group, the directory is named by the system volume's identifier |
| S13 | the system library is not loaded, the init process fails | the loader of pid 1 (runs m0, g0) | about 14 s | **passed** by D3 (run c0) |
| S14 | the boot task fsck (pid 2) exits 3, the kernel panics | launchd's first boot task (run c0) | 16.7 s | **fixed**: every volume gets the first document identifier as its next one (run c1) |
| S15 | the boot task mount-phase-1 exits 74: no iSC container with an xART volume | launchd (run c1) | 51.5 s | **fixed** by D4 (run d0) |
| S16 | the boot task data-protection (`seputil`, pid 5) exits 2: no gigalocker file on the xART volume | launchd (runs d0, d1) | 17.7 s | **open**: Q1 |

- **S16, measured.** After D4 the mount task mounts the three volumes of
  the iSC container, `xART` at `/System/Volumes/xarts`. Then the boot
  task of data protection looks for a gigalocker file there, named by a
  UUID with the suffix `.gl`, does not find it, and exits 2. The kernel
  panics on the failed boot task.
- The UUID (equality and structure only): the same in two boots (d0,
  d1); a version-5 UUID (name-based); equal to no partition GUID,
  container UUID, volume UUID or group UUID of the disk; absent from the
  disk in every form (text, raw, UTF-16) and from every file of the boot
  set and the run. So the guest derives it from inputs that do not
  change between boots, and the composer cannot take it from the image.
- **A scratch run (e1, not committed).** The iSC container with a file
  of that name, 4096 zero bytes, put into a copy of the disk: the task
  finds the file, an assertion in it fails, and it exits 17. In both
  cases the SEP device logged no message but the boot ROM's one (the
  HMAC invalidation): the task fails before it reaches the mailbox. The
  console shows the SEP key store driver started, the SEP manager
  registered, and the class of the SEP's anti-replay service not found.
  The gigalocker is the SEP's own state for anti-replay. A real Mac's
  installer makes it with the SEP. The model runs no SEP firmware (KX2),
  so nothing can make it or read it.
- Seen and left, not fatal: the kernel notes that the allocation count
  of the empty volumes (the VM volume and the three of the iSC
  container) differs from its own count, and that a checkpoint of the
  iSC container and of the main one has more data blocks than it
  expects (4 against 2).

## The tests

- `lzbitmap` tests: a stream written by hand decodes, the encoder's
  streams decode to their input, a new period is read from the first
  area, and a broken stream never panics.
- `disk_tests`: the system volume gains the shared cache of the cryptex
  (D3), a cryptex the composer cannot take the cache from is refused by
  name, the Preboot directory is named by the system volume's identifier
  with no group (S13a), every volume's next document identifier is at
  least the first one (S14), and the disk has the iSC container with its
  three volumes of the right roles, which the checker accepts (S15).
- `tests` (the writer): the next document identifier of a written
  volume is the first one (S14).
- `template::macos::tests`: the build puts the shared cache of the
  cryptex member on the system volume, and a missing member is refused
  by name.
- On the real image (helios, `VMLAB_MACOS_COMPOSE_WORK`, the agent built
  by `guest/build-agent.sh macos-aarch64`): the disk with D3 and D4
  composes in 368 s, 14 cache files, and the checker accepts it with 0
  violations. The agent on the disk is 704,272 bytes, mode 0755,
  root:wheel.

## The runs

| Run | Disk | End |
|---|---|---|
| m0 | the committed build of MC12d | S13a, then S13 |
| g0 | m0 with S13a | ignition disabled (error 8), S13 |
| c0 | S13a and D3 | **launchd runs from the composed root**, S14 |
| c1 | c0 with S14 | the boot tasks fsck and the first mounts pass, S15 |
| d0, d1 | c1 with D4 and the built agent (compose-d) | the iSC volumes mount, S16 at 17.7 s |
| e0 | scratch: d0 with a gigalocker file | invalid: the scratch container was written at a wrong offset |
| e1 | scratch: the same, at the right offset | the file is found, the task exits 17, S16 |

## Questions for the operator (MC12e)

- **Q1 (S16, the SEP, DP2).** The boot task of data protection needs
  the SEP's anti-replay state, a gigalocker that the SEP makes and
  reads. The model has the SEP device of Q14 = O1, which answers one
  boot ROM request and nothing else. The options:
  - **O1.** EO2 of the design: a SEP model that serves the key store and
    the anti-replay service. Its protocol is in no open text. It could
    be learned only from a trace of a real SEP (MQ9, MD4) or a
    disassembly (MD3: no). Size XL, and the outcome is uncertain.
  - **O2.** Decide that the model is a machine with no SEP (EO1) and say
    what changes in the tree for it (E5 keeps the node today). Whether
    13.5 then skips data protection or fails earlier is not measured.
  - **O3.** Stop the macOS M1 chain at S16, with launchd running from
    the composed root as its result.

  Recommendation: O2 as a measurement first, one card, because it is
  cheap and tells whether 13.5 has a path with no SEP at all. O1 only
  if O2 fails and a trace of a real SEP is allowed.
- **Q2.** The disk is 40 GiB by default now (the cache needs about 11
  GB more on the system volume). Confirm the size, or name another.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 (run by the first
  worker). After: see the card's result.
- The composed disks, the OS cryptex image, the boot set and the runs
  stayed in `b2793` on helios. The cryptex image is removed after each
  compose. No byte, hash or value of an Apple file is in a commit: the
  tests use made-up containers and caches, and the UUID that names the
  gigalocker file was compared on helios and never printed.
- Slips, none in a commit: the second worker printed into the session a
  window of the panic log of run d0 (about 120 lines) that held the
  kernel's version lines and the list of loaded kernel extensions with
  their versions, and one line of the SEP key store driver with its
  build date. Narrower windows were used after.

## Sources read (MC12e)

- XNU 8796.141.3 (APSL, published): `bsd/vfs/vfs_syscalls.c` (the graft
  call), `bsd/vm/vm_unix.c` (the shared region's check of a cache file).
- dyld 1066.10 (APSL, published): `DyldProcessConfig.cpp` (the cache
  directory, the handling of the `ignite()` errors).
- linux-apfs-rw `compress.c` (GPL, read for the framing of decmpfs kinds
  13 and 14 only, nothing copied).
- The Asahi Linux documentation: the partition layout of an Apple
  silicon disk (the iSC container, its volumes and its type).
- Apple File System Reference (published): volume roles, the document
  identifier.
- Our model's logs and the guest's console.

# MC7d: the USB hang of the restart (Y17) is fixed, the counter starts at 0 at a machine reset (Q46), and USB under Apple's driver (K4) is carried to the enumeration of the hub, the keyboard and the tablet. The open stop is Y21: no HID driver takes the two input devices

Card #2792. Base: `next` at `0c33fbcb7` (with #2789). Card #2787 and
its follow-up ran beside this card: nothing of the composer, of the
APFS code or of the NVMe path is touched.

By V6 and MD10 this section holds names, sizes, counts, offsets, line
numbers and times. No Apple binary was disassembled or changed (MD2,
MD3): what the drivers do is read from our models' own logs, described
in our own words. No setting turns a check of the guest off (ST5). No
real USB device of helios was claimed: the devices are the model's hub,
keyboard and tablet of asahi:N19.

## The result in short

- **H1. Q46: the counter starts at 0 at a machine reset.**
  `Peripherals::reset` sets the machine's clock to 0 before the devices
  take their reset. The watchdog's sets and the CPUs count from that 0.
  In a run the kernel's time starts again after a restart.
- **H2. Y17 is fixed.** Cause: Apple's XHCI driver reads the mux
  control of the pipe handler of the type C PHY and waits for a
  selected PHY. The model read 0 there. The driver's power change
  failed, the controller came up a second time, and a restart then
  waited on it. Under a macOS kernel the pipe handler now starts on the
  dummy PHY, the state in which the boot stage hands it over. Hangs
  before: 10 of 48 restarts (MC7c), and on this card's first builds 3
  of 6 and 4 of 8. Hangs after: 0 of 68 restarts on the last commit
  with code (`fb9130548`), 35 with no USB device and 33 with the
  hub, the keyboard and the tablet in port 0, and 0 of 24 on
  `2102858fb` before it.
- **H3. Y18, found on the way: the panic of MC7c's R4.** A panic of
  the scheduler about a time that goes back between CPUs, in 6 of 16
  boots at 15 to 30 s once the hang no longer hid it. Cause: each
  emulated vCPU read the machine's counter and the host's clock in two
  steps of its own, so two CPUs could differ by the time between the
  steps. All vCPUs now take one anchor of the machine's clock.
- **H4. K4: USB under Apple's driver runs to the enumeration.** Three
  stops fixed in a chain (the DMA of the xHCI core, Y19 the root
  ports, Y20 the interrupters). The kernel then gives the hub, the
  keyboard and the tablet a slot and an address each, reads their
  descriptors, configures all three and enables their remote wakeup,
  in about 0.5 s, with every transfer complete.
- **H5. The open stop is Y21.** After the configuration the kernel
  sends no HID class request and opens no endpoint of the keyboard or
  of the tablet in the 100 s until the restore system restarts the
  machine. See "Y21".

## The stops

Times are host times of vmlab-hv with one to four runs on the host.
The kernel's time of the USB bring-up was about 18 s in run `k1`.

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| Q46 | each reset | the kernel's time went on from the time before the reset | the machine's clock was not reset | `e4efe6a64` |
| Y17 | 11 to 13 s (the bring-up), the hang at the restart | a restart waits on a USB controller that came up twice | the mux control of the pipe handler read 0: no PHY selected | `05b93d543` |
| Y18 | 15 to 30 s | the scheduler's panic: time not monotonic between CPUs | two-step read of the counter in each vCPU | `f7ff97321` |
| (port controllers) | 10 s after the bring-up | the type C driver waits 10 s for a USB device on a port that the controller reports as connected | each `hpm<n>` reported a device, with or without one | `2102858fb` |
| DMA | 11 to 12 s | the xHCI core halts with a host controller error at its first ring access | the model did the DMA through stream 0 of the first DART, the m1n1 path's | `5d6c2e042` |
| Y19 | 12 s | nothing enumerates, the controller powers down after about 0.6 s | the driver looks at root ports 1 and 2 only. The model had eight root ports with the hub in root port 6 | `af46bddff` |
| Y20 | 12 s onward | every control transfer ends by a timeout of the driver, 0.5 s or 5 s | transfer events go to a secondary interrupter. The model raised a line for interrupter 0 only | `fb9130548` |
| Y21 | 12.3 s onward | no HID class request, no endpoint of the input devices opened | open | open: Q48 |

## Y17: the pipe handler's mux control

- **The trace.** Run `a2` with a scratch log of every access of the
  USB range: after the PHY's start the driver reads the pipe handler's
  register at offset `0x0c` (Linux `atc.c`: the mux control), waits
  100 ms, reads it again, waits again, and then goes a way that ends
  in a hardware exception handler of the controller and a second
  bring-up. Runs `e1` to `e3` with the register reading the dummy
  selection: the driver starts once, with 145 accesses in place of
  203, and no restart hung.
- **The texts.** Linux `drivers/phy/apple/atc.c`: the data select in
  bits 2:0 and the clock select in bits 5:3 of the mux control, the
  value 2 and the value 4 for the dummy PHY. m1n1 `src/usb.c` leaves
  the pipe handler on the dummy PHY when it hands a port over with no
  USB 3 link, and the Asahi documents say the same of iBoot.
- **The fix.** `Pipehandler::on_dummy_phy` is the pipe handler of a
  machine that boots a macOS kernel collection: the mux control reads
  the dummy selection from power-on and after a reset. The m1n1 path
  keeps 0, since m1n1 writes the register itself.
- **The port controllers.** A second fault of the model on the same
  path, not the cause of the hang: each `hpm<n>` reported a plug and a
  USB data connection for an empty port. The type C driver of macOS
  then waits 10 s for a device. Under a macOS kernel a port controller
  now reports a device only when the description puts one into the
  port (`Cd321x::empty`, `typec_occupied`).

## Y18: one anchor of the counter for every vCPU

`sync_counter` of an emulated vCPU read the machine's counter value
and then the host's monotonic clock. Two vCPUs that synchronised at
different moments kept origins that differed by the time between the
two reads, and the kernel's scheduler compares the time of CPUs.
`MachineClock::anchor` now gives the pair (counter value, host
instant) of the last start of the clock, and every vCPU builds its
clock from that one pair. `raspi` and `virt` take the same change.

## K4: the DMA of the xHCI core under macOS

- **The tree.** `dart-usb<n>` has one child, `mapper-usb<n>`, with
  `reg` = 1, and `usb-drd<n>` names it as its `iommu-parent`. The node
  has two register blocks, the two DART instances.
- **The trace.** The kernel sets stream 1 of the second instance up:
  translate in the TCR, a TTBR, the mappings. It writes no
  `STREAMS_ENABLE` and invalidates nothing, the order of MC6y's Y2.
- **The fix.** Under a macOS kernel the xHCI core reads and writes
  through a bus (`usb::BusMemory`, `DartBus`) that walks the tables of
  stream 1 of the second instance at each access, and the stream is
  enabled from power-on. The m1n1 path keeps the window of stream 0
  of the first instance.

## Y19: the root ports of a type C port (design)

- **The tree.** `usb-drd<n>` has two port nodes: the high speed node
  with `port` = 1 and the SuperSpeed node with `port` = 2. The kernel
  reads the port status of root ports 1 and 2 and of no other.
- **The design.** `XhciController::as_type_c_host`: two root ports,
  the USB 2 port first, in the structural parameters and in the two
  protocol capabilities. Under a macOS kernel the hub of the keyboard
  and the tablet is in root port 1. A USB network adapter of the same
  type C port goes behind that hub (its port 3), since the port has
  one USB 2 root port. On a port with no input device the adapter has
  root port 1 for itself and `device_del` and `device_add` move it as
  before. Behind the hub the adapter stays in: the two verbs do not
  find it (R3).
- **The m1n1 path** keeps the eight root ports of qemu-xhci and the
  root ports of cards Z14 and Z17.

## Y20: one line for each interrupter (design)

- **The tree and the trace.** `usb-drd<n>` has four interrupts in a
  row (AIC lines 777 to 780, and 857 to 860 for port 1). The kernel
  registers and unmasks all four. It reads the management registers
  of interrupters 0, 1 and 2, and the event of a transfer came only
  after a timeout of the driver, when a command made interrupter 0
  raise its line.
- **The design.** A DWC3 host has one interrupt output for each
  interrupter. `XhciController::set_interrupter_lines` gives each
  secondary interrupter a level line and makes the structural
  parameters report the interrupters with a line: four for a type C
  port under a macOS kernel, on the lines from `DWC3_IRQ[n]` on. A
  reset of the controller and a write of the command register move
  every line.
- **The result.** Run `s1`: 66 control transfers from the first
  descriptor of the hub to the configuration of the tablet in 0.47 s.

## Y21: no HID driver takes the input devices (open)

- **What is seen.** Runs `s1` and `t1`: after `SET_CONFIGURATION` and
  the remote wakeup feature on the keyboard and on the tablet the
  controller sees no access for 104 s. No `Configure Endpoint` command
  comes for their two slots (the hub got two), no HID class request
  (report descriptor, idle, protocol), and no port of the hub is
  suspended. The kernel's log ring of run `t1` (314 lines) has no line
  with the word HID.
- **What that means.** The USB stack of the kernel is done with its
  part: the devices are configured. The driver of the interfaces of
  class HID did not start.
- **Not known.** Whether that driver is in the kernel collection of
  the restore system or is a driver extension that user space starts
  (assumed for macOS 13, not checked: the collection is an Image4
  payload, and its list of parts was not read), and whether the
  restore system wants input devices at all.
- **Why the chain ends here.** The model's USB path has no failed or
  open transfer left to follow. The next step needs the list of parts
  of the kernel collection by name, or a restore system that stays
  up: it restarts about 100 s after its start for a reason that
  belongs to the root path of #2787.

## The tests

- `apple::tests::a_reset_of_the_machine_starts_the_counter_at_zero`
  (`vmlab-hv-vmm`): Q46.
- `apple::atcphy::tests::a_pipe_handler_handed_over_by_the_boot_stage_is_on_the_dummy_phy`
  (`vmlab-hv-devices`): Y17.
- `virt::tests::every_cpu_takes_the_same_anchor_of_the_counter_while_the_clock_runs`
  (`vmlab-hv-vmm`): Y18.
- `apple::cd321x::tests::a_port_made_empty_says_no_plug_and_no_data_connection_until_a_plug`
  and
  `apple::tests::a_port_controller_under_macos_reports_a_device_only_for_an_occupied_port`:
  the port controllers.
- `usb::tests::a_controller_with_a_bus_does_its_dma_through_the_bus`
  and
  `apple::tests::the_xhci_of_a_type_c_port_under_macos_walks_stream_1_of_its_second_dart`:
  the DMA, with the kernel's order and with the first DART not asked.
- `usb::tests::a_type_c_host_has_one_usb2_root_port_and_one_usb3_root_port`
  and
  `apple::tests::a_type_c_port_under_macos_holds_its_devices_in_usb2_root_port_1`:
  Y19, with the m1n1 path as before.
- `usb::tests::an_event_for_a_secondary_interrupter_raises_the_line_of_that_interrupter`:
  Y20.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| The counter at 0 at a reset | E (the system counter of an Arm SoC starts at a reset), TR (the kernel's time) | a snapshot taken across a reset |
| The mux control on the dummy PHY at the handover | E (Linux `atc.c`, m1n1 `usb.c`), TR (runs `e1` to `e3`) | a kernel that wants the USB 3 PHY selected for a SuperSpeed device: the model has none on a type C port |
| One anchor of the counter | E (one system counter for all CPUs) | none seen |
| A port controller reports what the port holds | E (the TPS6598x data sheet: no plug, no connection), D for the choice of what counts as held | a hot plug under macOS: only the adapter's verbs change the report |
| Stream 1 of the second DART instance for the xHCI | TR, and the tree (`reg` of the mapper) | another tree with another mapper number: the constant is `DWC3_MACOS_STREAM` |
| Two root ports, USB 2 first | TR, and the tree (`port` of the two nodes), E (the xHCI protocol capabilities) | none seen |
| Four interrupters with a line each | TR (four lines unmasked, events to a secondary interrupter), D that interrupter n is line 777 + n | the order of the lines: only interrupters 0 and 1 were seen to signal |
| The adapter behind the hub | D | a user who unplugs that adapter under macOS: R3 |

## What the RAM disk system does now

As in MC7c, with a clean restart each time: the system restarts the
machine about every 110 s of host time, the kernel's time starts at 0
again, and with a keyboard and a tablet in the description the USB
controller of port 0 stays up with three configured devices.

## Risks

- **R1. Y21.** The keyboard and the tablet are not usable in the
  restore system. Nothing here says that they will be in the installed
  system.
- **R2. A watchdog reset with no panic record.** Run `j6` (one of 8
  side by side, `2102858fb`) had a reset by the watchdog at 18 s of
  host time, with no panic key written and no restart warning. The
  boot after it ran as the others. Not seen in the 68 restarts of the
  last runs (0 watchdog resets there) nor in ten scratch runs that
  would have held the reset. Cause not known.
- **R3. The adapter behind the hub cannot be unplugged.** Under a
  macOS kernel a USB network adapter on the type C port of the input
  devices is behind their hub, and `device_del` answers that the
  machine has no such adapter. The hub model has no detach.
- **R4. The m1n1 path is as it was.** Its port controllers report a
  device for an empty port, and its xHCI has eight root ports and one
  line. Linux boots with that (cards Z14 to Z17). Q49.
- **R5. Interrupters 2 and 3.** Their lines are a decision by the
  order of the tree's interrupts. No event for them was seen.

## The runs

All on helios, in `b2792`, the 13.5 boot set read in place from
`b2756/set`, 8 GiB, 8 vCPUs, no NIC, the RAM disk root, a blank disk of
16 GiB on the ANS2 for each run. "Scratch" is a build with log lines
that are in no commit. "Input" is a run with the display, the USB
keyboard and the tablet in the description.

| Run | Build | Result |
|---|---|---|
| `a1` to `a6` | Q46, scratch (the USB range), 150 to 290 s | the kernel's time starts again after a reset. 3 of 6 first restarts hung |
| `b1`, `b2` | scratch | the access sequence of the bring-up, the reads of the mux control |
| `c1` to `c8` | the port controllers alone, scratch | 4 of 8 hung: not the cause |
| `d1` to `d6`, `e1` to `e3` | scratch with the mux control masked by an environment value | with the dummy selection the driver starts once |
| `f1` to `f8`, `g1` to `g8` | Y17 fix, scratch | no hang. 6 panics of the scheduler at 15 to 30 s: Y18 |
| `h1` to `h8` | Y17 and Y18, scratch, 290 s | 16 restarts, 0 hangs, 0 panics, 0 watchdog resets |
| `j1` to `j8` | `2102858fb`, no scratch, 420 s | 24 restarts, 0 hangs, 0 panics, 1 watchdog reset (`j6`, R2) |
| `k1`, `k2` | the DMA fix, scratch, input | the xHCI runs and takes line 777. Root ports 1 and 2 only: Y19 |
| `l11` to `l41`, `n1`, `p1`, `q1` | Y19, scratch, input | three slots and addresses. 8 restarts with the devices, 0 hangs. The timeouts of Y20 |
| `r1` | scratch with the AIC's mask writes, input | lines 777 to 780 and 857 to 860 unmasked |
| `s1`, `t1` | Y20, scratch, input | the enumeration in 0.47 s, then Y21. 1 restart, good |
| `u1` to `u6`, `w1` to `w6` | `fb9130548`, no scratch, 440 s | 35 restarts, 0 hangs, 0 panics, 0 watchdog resets |
| `v1` to `v6`, `x1` to `x6` | the same, input | 33 restarts, 0 hangs, 0 panics, 0 watchdog resets |

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `0c33fbcb7`. Both
are checked again after the last commit, with the result in the card's
report. No file was taken out of the boot set. The work folder `b2792`
holds scripts, logs of our models and the builds. The runs, the blank
disks, the scratch clone and the builds are removed after the last
run. No `vmlab-hv` of the work folder runs.

What left helios: vmlab-hv's own log lines, counts, times, offsets of
registers in the public map, AIC line numbers, the names of USB
requests of the USB 2.0 specification with their lengths, and property
names with structural values of the tree (`reg` of the mapper, `port`
of the two port nodes). Slips, none in a commit:

- **S1.** The tool that prints masked kernel log lines printed lines
  of Apple's USB and type C drivers into the session in runs `a1`,
  `d2`, `d3` and `d6`, and the first line of one panic. The mask kept
  the words.
- **S2.** The access sequence of run `a2` was printed once with the
  values that Apple's driver wrote to registers of the xHCI, the DWC3
  and the pipe handler. The later tools print offsets and directions
  only.

## Questions for the operator (MC7d)

- **Q48. Y21.** Recommended: a card that reads the names of the parts
  of the restore system's kernel collection on helios (names and
  counts only) to learn whether a HID driver for USB is in it, and
  that decides after it whether the input devices matter before the
  installed system runs (MS5).
- **Q49. The m1n1 path (R4).** The port controllers, the root ports
  and the lines are truthful under a macOS kernel only. Recommended:
  leave the m1n1 path as it is. Linux runs on it, and a change there
  needs the asahi gate.
- **Q50. The adapter behind the hub (R3).** Recommended: leave it
  until a macOS guest needs a USB network adapter. The Broadcom
  function on PCIe is the NIC of a macOS guest.

## Sources read (MC7d)

`MC6-REPORT.md` (MC7c, MC6y) and `DESIGN.md` (K4, MN23) of this repo,
`apple/atcphy.rs`, `apple/cd321x.rs`, `apple/dart.rs`, `usb/dwc3.rs`,
`usb/xhci.rs`, `usb/ring.rs`, `usb/hub.rs`, `vcpu/emulated.rs`,
`virt.rs`. T4, Linux: `drivers/phy/apple/atc.c` (the pipe handler's
registers and the dummy PHY), `drivers/usb/dwc3/dwc3-apple.c`,
`drivers/usb/typec/tipd`. m1n1: `src/usb.c` (the handover of a port,
the DART instance and the stream), `proxyclient/m1n1/hw/dwc3.py`,
`proxyclient/experiments/trace_atc.py`. The xHCI specification (the
structural parameters, the protocol capabilities, the interrupter
target of a TRB) and the USB 2.0 specification (chapters 9 and 11).
The tree of the boot set as the model fills it: names of nodes and
properties, lengths, AIC line numbers, and the two structural values
above. Nothing was copied.

# MC12f: EO1 measured: no form of the machine with no SEP service passes S16; two forms skip the gigalocker, and the same boot task then stops at the load of the SEP firmware (S17). The operator question (card #2808)

Card #2808, 2026-12-19. Base: `next` at `2f32432cd`. Work folder on
helios: `b2808`. This card changes no code: no form passed S16, so by its
step 4 nothing was built. By V6 and MD10 this section holds names, counts,
sizes and offsets only. The console has no kernel time on these lines, so
the times are host seconds from the start of a run. No Apple binary was
read or patched. Every form was a change of the tree in memory for one
boot, made by a scratch patch of the boot stage that is in no commit.

## The result in short

- **No form of EO1 passes S16.** Seven boots: the build as it is, five
  forms of the tree, and one scratch disk.
- Two forms fail **earlier** than S16: the tree with no SEP node (F-a)
  panics in the start of AppleImage4 at 3.9 s, and the tree that says the
  SEP firmware is not loaded at boot (F-b) panics in AMFI at 9.1 s.
- One form changes nothing (F-c).
- Two forms **skip the gigalocker** (F-d, F-e), and the same boot task
  then fails at its next step with exit 5: it opens the SEP firmware file
  on the `iSCPreboot` volume to load it into the SEP. That is stop **S17**.
  With a file of that name on a scratch disk (F-f) the task fails one step
  later with exit 1, and nothing reaches the SEP's mailbox.
- So the boot task of data protection needs a SEP that takes its firmware
  and then serves the key store. EO1 ends here. Q1 below asks the
  operator to choose between a SEP model (O1) and the end of the chain
  (O3).

## Measured for EO1: what decides the steps (names and counts only)

- **The open texts.** T3 (XNU 8796.141.3) has no code of data protection:
  launchd, `seputil`, the SEP manager and the key store are closed. An
  older published XNU (tag `xnu-8019.41.5`, `tests/data_protection.c`,
  not in the 13.5 tag) reads `/defaults` `content-protect` of the device
  tree as "content protection is supported". T1 (the Asahi pages "SEP",
  "Stock SSD Partition Layout", "Introduction to Apple Silicon"): the
  SEP's xART manager endpoint owns the gigalocker and the key store
  cannot start without it, the xART volume holds one `.gl` file that is
  the SEP's storage, and the SEP firmware is kept on the iSC container
  and is loaded by iBoot and again by the OS. Published restore logs of
  third parties show the tool that makes the gigalocker
  (`seputil --gigalocker-init`) running against a live SEP. No text says
  what makes the boot task skip a step: that was measured.
- **The tree of the boot set, as the model fills it** (names, sizes, and
  whether a value is zero):
  - `/arm-io/sep`: 17 properties and 1 child, `iop-sep-nub`, which has 5
    properties and 3 children: `Ocelot`, `xART` and `InvalidateHmac`.
  - `/chosen`: `sepfw-load-at-boot` (4 bytes, 1), `protected-data-access`
    (4 bytes, 1), `enable-sep-rm`, `effective-production-status-sep` and
    `effective-security-mode-sep` (4 bytes each, zero).
  - `/defaults`: `content-protect`, `no-effaceable-storage` and
    `ean-storage-present`, each of size 0.
  - `/osenvironments`: 6 children. Two of their entry names are
    `no-sepfw-load-at-boot` and `no-protected-data-access`, each with a
    `property_name` and a `value`: the tree itself describes
    environments in which those two `/chosen` properties are replaced.
    The values were not read.
  - No property of the tree has `xart` in its name. The only node that
    names xART is the child of the SEP's nub.
- **What decides, measured:** the gigalocker step runs when the SEP's nub
  has the `xART` child and `protected-data-access` is not zero. The load
  of the SEP firmware runs in every form that reaches the task. The key
  store answers requests at kernel start only when `sepfw-load-at-boot`
  is not zero.

## The forms

Each is one boot of the disk of MC12e (compose-d, with the built agent)
on the build of `next` with the scratch patch.

| Form | The tree | End | Host time | Against S16 |
|---|---|---|---|---|
| r0 | as built | S16 as in MC12e: the gigalocker file is not found, the task exits 2 | 17.7 s (38.8 s with a second run beside it) | the baseline |
| F-a | no `/arm-io/sep` (form (a) of the card) | the kernel panics in the start of AppleImage4: a REQUIRE on its device tree entry (`ih_config_init`), console line 38 of 136 | 3.9 s | fails earlier, before the root mount |
| F-b | `/chosen` `sepfw-load-at-boot` = 0 (form (b): the SEP node kept, the firmware said not to be loaded at boot) | the key store says that the SEP is not booted and does not process the request. AMFI panics: it gets no local signing public key. Console line 360 | 9.1 s | fails earlier, before the root mount |
| F-c | no `/defaults` `content-protect` | no change: the gigalocker file is not found, exit 2 | 22 s (two runs) | S16 unchanged |
| F-d | `/chosen` `protected-data-access` = 0 | the task skips the gigalocker without a line, then cannot open `SFR/current/sep-firmware.img4` on `iSCPreboot` and exits 5 | 18.7 s | the gigalocker passed, the task fails: S17 |
| F-e | the SEP's nub without its `xART` child | the task says that xART is not supported on the platform and skips the gigalocker, then the same open fails, exit 5 | 17.7 s | the gigalocker passed, the task fails: S17 |
| F-f | F-e, on a scratch disk whose `iSCPreboot` has a file of that name (the bytes of the boot set's SEP firmware member, which is not the personalized form) | the task finds the file, an assertion three source lines after the one of F-e fails, exit 1 | 16.8 s | S17 unchanged |

- In every run the SEP device logged one message, the boot ROM's HMAC
  invalidation (E5). In F-f too: the load of the firmware fails before
  anything is written to the mailbox.
- The kernel panics on the failed boot task in r0, F-c, F-d, F-e and
  F-f, as in MC12e.

## Which rule each form meets

| Form | ST5 | Other rules |
|---|---|---|
| F-a | Close to ST5, as MC6g said of its O3: a node is removed so that drivers do not start. It is also true of the machine (no SEP runs) | It needs MQ4, which is not answered. Measured only, by the card's step 2 |
| F-b | Not ST5 by purpose: it says what the boot stage did, which loaded no SEP firmware into a SEP. The tree names this replacement itself | V3e (the security state of a production machine) is not touched: the property is not a security mode |
| F-c | Not ST5: the open text gives its meaning, "the machine supports content protection". False of a machine with no SEP | none |
| F-d | **ST5.** The property is part of the security state of `/chosen` (V3e), and its only effect measured is that a step of the guest does not run. Not allowed without the operator. Measured only | V3e |
| F-e | Not ST5 by purpose: it says that the SEP of this machine has no xART service, which is true of E5's device (no service). It removes a node of the tree in memory | It needs MQ4. Measured only |
| F-f | none: a file of made-up standing on a scratch disk | C2: the file stayed on helios and was removed |

Q38 = O1 (the Permissive setting with authenticated root off, the
LocalPolicy signed by the SEP stand-in) is not used by any form: no form
reads or writes a policy.

## S17: the load of the SEP firmware (open)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S16 | the gigalocker of the xART volume | the boot task data-protection (`init_data_protection`, pid 5) | 17.7 s | skipped in F-d and F-e only. On the committed build it stands |
| S17 | the same task opens `SFR/current/sep-firmware.img4` on `iSCPreboot` and loads it into the SEP | the same task, its next step | 17.7 s (F-e) | **open**: it needs a SEP that takes firmware |

- On a real Mac that file is the SEP firmware in its personalized form,
  with a manifest that Apple signed for the machine (T1, B4). The
  restore image has only the member without a manifest. The SEP checks
  that manifest, not the kernel (T1), so on our model the signature is
  the SEP model's question and not ST3 of the guest.
- After the load, by T1, the SEP runs its system and the key store
  endpoint starts. F-b shows that the kernel's AMFI asks the key store
  for a key, so a SEP with no key store does not carry the boot either.
- So the smallest thing that passes the task is a SEP model that
  (1) answers the boot conversation and takes the firmware, (2) answers
  the endpoint discovery, and (3) serves the key store requests of the
  boot: the local signing key of AMFI, the keybag, the keys of the data
  volume. With F-e it needs no xART service and no gigalocker. That is
  EO2 without its anti-replay store.

## Questions for the operator (MC12f)

- **Q1 (S16 and S17, the SEP, DP2).** EO1 cannot pass the boot task of
  data protection. What was tried and what each did is in "The forms".
  The options:
  - **O1. A SEP model (EO2).** A device model at E5's place that takes
    the firmware (the boot conversation), answers the discovery and
    serves the key store, with keys of our own (MQ6, as `swtpm`). It
    would need:
    1. the operator's answers to MQ6 (a SEP with a secret of its own)
       and to MQ4 for F-e (the nub without `xART`), or else the xART
       service and the gigalocker as well.
    2. the protocol of the boot conversation and of the key store
       endpoint. T1 has the boot flow and message types of the xART
       fetch, and guesses for 15 endpoints. It has no format of a key
       store request. The only sources are a trace of a real SEP under
       the m1n1 hypervisor's SEP tracer (T2, MQ9, MD4: a reference M1)
       or a disassembly (MD3: no).
    3. a reply that says the SEP accepted its firmware. No firmware
       runs (KX2), so that reply is the model's own statement (MC6g O2).
    4. the firmware file on `iSCPreboot`, in a form the model accepts:
       the member of the restore image, put there by the composer, with
       no Apple manifest.
    Size XL. The outcome is uncertain: each key store request that the
    boot makes after the first is unknown until the one before it is
    answered.
  - **O3. Stop the macOS M1 chain at S16**, with launchd running from
    the composed root (MC12e) as its result. MS5 is not reached.

  **Recommendation: O3 now, and O1 only if a trace of a real SEP is
  allowed and at hand** (MQ9, a reference M1 under m1n1). Without a
  trace O1 has no source for the key store's messages, and the work
  would be guesses against a closed client. If the operator chooses O1,
  the first card is a measurement: the trace of the boot conversation
  and of the key store endpoint during one boot of 13.5 on the
  reference machine, names and counts only, and from it the list of
  requests the model must answer. F-e is the form to build with it.
- **Q2.** F-e and F-a need MQ4 (may the boot stage remove from the tree
  in memory a node whose device the model lacks). MQ4 is still open.
  It matters only under O1.

## What was built

Nothing. The scratch patch (an environment variable of the boot stage
that removed a node, removed a property or set one to zero for one
boot) and the scratch test that wrote the `iSCPreboot` file were used on
helios only and are in no commit. The model, the tree filler and the
composer are as on `next`.

## The runs

| Run | Form | End |
|---|---|---|
| r0 | the build as it is | S16, exit 2 |
| fa | F-a | panic at 3.9 s, AppleImage4 |
| fb, fb2 | F-b (fb2 with a longer wait for the panic line) | panic at 9.1 s, AMFI |
| fc | F-c | S16, exit 2 |
| fd | F-d | S17, exit 5 |
| fe | F-e | S17, exit 5 |
| ff | F-f | S17, exit 1 |

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `2f32432cd`. After:
  see the card's result.
- The disk and the boot set were copy-on-write copies of those of
  `b2793` in `b2808`, and were removed at the end with the scratch disk.
  The logs of the runs stay in `b2808` on helios. No VM and no daemon of
  this card is left.
- No byte, hash or value of an Apple file is in a commit: this card
  commits this section only.
- Slips, none in a commit. (1) In the reading of run fe a filter that
  was too wide printed about 40 console lines into the session, masked
  for addresses, UUIDs, dates and versions: lines of drivers and of the
  file system, among them the name of the update snapshot of the image.
  (2) A window of 14 lines of run fb held three lines of coprocessor
  drivers with the time of day of a build stamp (the date was masked).
  (3) The names of the entries under `/osenvironments` (about 40 lines, names
  only) were printed where two were wanted. Narrower filters were used
  after each.

## Sources read (MC12f)

- T1, the Asahi Linux documentation: "SEP" (the boot flow, the
  endpoints, the xART manager), "Stock SSD Partition Layout" (the iSC
  container and the `.gl` file), "Introduction to Apple Silicon" (where
  the SEP firmware is kept and who loads it).
- T2, m1n1 v1.9.9: `src/kboot.c` (`dt_set_sep`) and
  `proxyclient/m1n1/hv/__init__.py` (the copy of the `SEPFW` region).
- T3, XNU 8796.141.3: searched for data protection, nothing found. XNU
  `xnu-8019.41.5`, `tests/data_protection.c` (APSL): the property
  `content-protect` of `/defaults`, for the fact only.
- Published notes of third parties, for names only and not relied on
  for a rule: restore logs that show `seputil --gigalocker-init` and
  its lines, and a published text of the device tree of Apple's macOS
  virtual machine, which has no SEP node under `arm-io` and no
  `content-protect`. It is another machine with another kernel
  configuration, so it says nothing certain about the J274.
- `DESIGN.md` (E1 to E5, ST1 to ST6, MQ4 to MQ6) and `MC6-REPORT.md`
  (MC6g, MC12e) of this repo.
- Our model's logs and the guest's console, on helios.

# MC7e: Y21 measured again with the PMP model and named: the kernel defers the match of the two USB HID interfaces until the IOKit daemon of user space reports in, and no root that boots today starts that daemon. Found on the way and fixed: the root port reset that the driver repeated thousands of times (Y22)

Card #2810, 2026-12-19. Base: `next` at `b0926fda8` (with the PMP model
of #2802, the composed disk of MC12e and MC12f, and the USB fixes of
MC7d). Work folder on helios: `b2810`. The composer, the APFS writer,
the boot tasks, the GPU, PMGR and PMP models and the display models are
not touched.

By V6 and MD10 this section holds names, counts, sizes, offsets and
times. No Apple binary was disassembled or changed (MD2, MD3). What the
drivers do is read from our models' own logs and from the kernel's
console, and described in our own words. No setting turns a check of
the guest off (ST5). No real USB device of helios was claimed: the
devices are the model's hub, keyboard and tablet.

## The result in short

- **H1. Y21 stands, and the PMP was not its cause.** With the PMP model
  the kernel still sends no HID class request and opens no endpoint of
  the keyboard or of the tablet (run `a1`).
- **H2. The cause of Y21 is named.** The kernel prints, for each of
  the two interfaces of class HID, that the match of
  `IOUSBHostInterface` is deferred by `AppleUserHIDDevice`. By the open
  kernel source a deferred match starts when the IOKit daemon of user
  space has reported that it loaded its drivers' descriptions. That
  daemon runs on no root that boots today. See "Y21".
- **H3. Q48 of MC7d is answered.** The kernel collection of the 13.5
  boot set has 352 entries, and the kernel drivers for USB HID are
  among them by name: `com.apple.driver.usb.IOUSBHostHIDDevice`,
  `com.apple.iokit.IOHIDFamily`,
  `com.apple.driver.usb.AppleUSBHostCompositeDevice`. They are not
  chosen: the description that wins the match is the one of the
  DriverKit driver.
- **H4. Y22, found while measuring, is fixed.** The xHCI model
  completed a root port reset inside the write. The driver then reset
  the port again and again for about 45 ms: 2146 to 3963 resets and as
  many port events in a boot. In 3 of 10 boots with the IOKit log on,
  the driver restarted the controller in a loop after that and
  enumerated nothing. A root port of a type C port under a macOS kernel
  now holds its reset for 50 ms. After: 1 reset in each of 18 boots,
  and all 18 enumerate. Commit `67faa990c`.
- **H5. The chain ends at Y21 for an operator decision** (Q51). A key
  press cannot reach the HID event system before user space starts the
  IOKit daemon, and that is behind S16 and S17 of MC12f (#2808).
- **H6. Seen beside the task, not changed here:** each restart of the
  RAM disk system now ends in a panic of the PMP's driver (F1 below).
  It is on `next` without this card's commit too.

## The stops

Times are host times of vmlab-hv with one to eight runs on the host.
The console of these runs has no kernel time on the lines in question.

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| Y21 | 12.4 s onward (RAM disk), 16.4 s onward (composed disk) | no HID class request, no endpoint of the input devices opened | the match of both interfaces is deferred until the IOKit daemon of user space reports in. No root starts it | open: Q51 |
| Y22 | 11.6 s, for 45 ms | 2146 to 3963 resets of root port 1 and as many port status change events. In 3 of 10 boots with the IOKit log on, no enumeration at all | the model completed a port reset inside the write. The driver repeats the reset until the time of a root port's reset has passed | `67faa990c` |

## Y21: the match of the HID interfaces is deferred

- **Measured again (task 1).** Run `a1`, the RAM disk root, 95 s, the
  PMP model in the machine: the hub, the keyboard and the tablet take
  `SET_CONFIGURATION` and the remote wakeup feature by 12.45 s. After
  that: no `Configure Endpoint` for slots 2 and 3, no `SET_IDLE`, no
  read of a report descriptor, no `SET_PROTOCOL`, no doorbell of an
  interrupt endpoint of the two devices. The same as runs `s1` and
  `t1` of MC7d.
- **The threads (task 2).** RAM of run `a2` at 80 s, read as #2802
  read it for G1: 370 pages hold a chain of four or more frames. One
  chain has frames in the hub driver and in `IOUSBHostFamily`. No
  chain has a frame in `IOUSBHostHIDDevice`, `IOHIDFamily` or the
  composite driver. Nothing sleeps in a USB or HID driver, and nothing
  of the USB path sleeps in `ApplePMGR`.
- **The kernel's own lines.** The console of run `a1` has three lines
  of the form that `IOService.cpp` of the open kernel source prints
  ("matching deferred by"): `IOUSBHostInterface` deferred by
  `AppleUserHIDDevice`, twice, and `IOHIDInterface` deferred by
  `AppleUserHIDEventService`, once. The first two are the interface of
  the keyboard and the interface of the tablet. The third does not
  come from the USB devices: run `h1`, which stopped before the USB
  host started, has it too.
- **What the open source says** (XNU 8796.141.3, `IOService.cpp` and
  `OSKext.cpp`). A driver description with `IOMatchDefer` is not
  started while the kernel waits for the IOKit daemon. The provider is
  put on a list, and `iokitDaemonLaunched` starts the deferred matches
  when the daemon of user space has loaded its descriptions. The
  kernel expects no daemon only when the boot argument `-restore` is
  given.
- **The RAM disk root has no such daemon.** In run `b1`, to its
  restart at 113.8 s, no console line names `kernelmanagerd` or a
  DriverKit daemon.
- **The RAM disk root with `-restore`** (runs `g1`, `g2`). The kernel
  defers nothing, and the restore system then takes the type C ports
  as a USB device, the role a restore has: the device controller
  driver of the port appears in the console, the xHCI of port 0 is
  stopped 64 ms after its start, and nothing enumerates. A restore
  system has no USB keyboard by design.
- **The composed disk** (run `h2`, a copy-on-write copy of the disk
  and boot set of `b2793/compose-d`, with the input devices). The USB
  host starts at 14.3 s, the three devices are configured by 16.4 s
  with one port reset, the kernel prints the same two deferral lines,
  and the machine stops at S16 (17.7 s alone in run `h1`, 29.7 s with
  four runs on the host). 21 console lines name launchd, none names
  the IOKit daemon. The RAM disk root lives longer (113 s against 18
  s), and neither starts the daemon.
- **What that means.** The USB path of the model is done up to the
  point where the kernel hands the interface to a driver. The driver
  that the kernel chose runs in user space. Y21 is passed when a root
  boots far enough to start the IOKit daemon. Nothing in the USB
  model, the hub, the HID devices, their DART or their interrupts can
  bring that forward.

## Y22: a root port holds its reset (design)

- **The trace.** A scratch log of each write of a port status
  register. After the connect change the driver writes Port Reset to
  root port 1. The model set the port enabled and the reset change in
  the same write. The driver cleared the change and wrote Port Reset
  again, 3796 times in 45 ms in run `b1` (3963, 2165, 3204 and 2146 in
  runs `b2` and `c1` to `c3`), each with a port status change event
  and a reset of the hub model. Up to 4096 events waited for the event
  ring at one time.
- **The failure.** With the IOKit log on (the boot argument `io=0x7`
  or `io=0x3f`, a log only) the kernel is slower, and in runs `a3`,
  `a5` and `d3` the driver then stopped and reset the controller again
  and again (19 `No Op` commands in 6 to 8 s, one after each start),
  and gave up with no device enumerated. In run
  `d1` the enumeration came 6 s late. 3 of 10 such boots failed.
  Without the log no boot failed (MC7d's 33 restarts, and this card's
  runs), so the fault was hidden by timing.
- **The texts.** USB 2.0, 7.1.7.5: a root port drives a reset for at
  least 50 ms (TDRSTR). xHCI 4.19.5 and 5.4.8: Port Reset reads 1
  until the reset has ended, then the port is enabled and the reset
  change is set. 4.19.1.1: the port is not enabled while it resets.
  The loop of the driver ends after about the time of TDRSTR: it takes
  a change that comes earlier as a reset cut short.
- **The design.** `XhciController::set_port_reset_time`: the write of
  Port Reset resets the device, leaves the bit at 1 and the port
  disabled, and a poll after the time enables the port, sets the reset
  change (the warm reset change for a warm reset) and sends one event.
  A second write of the bit while the reset runs starts nothing. A
  reset of the controller ends the port's reset. The time is not in
  the snapshot: a port restored with the bit set completes at the next
  poll. The type C ports of a machine that boots a macOS kernel
  collection take 50 ms (`apple::ROOT_PORT_RESET`). Every other
  machine, the m1n1 path among them, keeps the reset that completes
  inside the write, as qemu-xhci's does.
- **The result.** 1 reset and 2 port events (the connect and the
  reset) in each of 18 boots: 13 with `io=0x7` (`e1` to `e3`, `e5`,
  `e6`, `f1` to `f8`), 4 on the RAM disk without it (`e7`, `e8`, `j3`,
  `j4`) and 1 on the composed disk (`h2`). All 18 enumerate the three
  devices.

## The tests

- `usb::tests::a_root_port_with_a_reset_time_holds_its_reset_and_reports_one_change`
  (`vmlab-hv-devices`): the bit held, no event while the reset runs,
  no second reset for a second write, one change and one event after
  the time, a whole reset again after it, and the end by a reset of
  the controller. The count 3796 in its comment is this section's, of
  run `b1`.
- `apple::tests::a_root_port_under_macos_holds_its_reset_and_the_m1n1_path_does_not`
  (`vmlab-hv-vmm`): the type C port of a macOS machine and the one of
  the m1n1 path.
- Y21 has no test: nothing was changed for it.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| A root port reset of 50 ms under a macOS kernel | E (USB 2.0 7.1.7.5, xHCI 4.19.5), TR (runs `b1` to `f8`) | a driver that waits less than 50 ms for the change. A warm reset of the USB 3 root port: the model gives it the same time, and no SuperSpeed device was in a run |
| The reset ends at a poll of the machine | D | a machine loop that polls rarely: the reset then lasts longer than 50 ms, which the texts allow |

## Seen beside the task

- **F1. The restart of the RAM disk system panics in the PMP's
  driver.** Runs `b1`, `j1` to `j4`: at 113 to 122 s, when the restore
  system asks for the restart, the kernel panics because the PMP did
  not become idle in the 10 ms its driver gives it, and the watchdog
  resets the machine 0.1 s later. 5 of 5, on `next` without this
  card's commit too (`j1`, `j2`). MC7d's 68 restarts, before the PMP
  model, were clean. The PMP model belongs to #2806: not changed here.
- **F2. An early stop in 2 of 24 boots with `io=0x7`.** Runs `a4`
  (10.4 s) and `e4` (18.3 s, eight runs on the host): the kernel takes
  the trap of a panic before the USB host starts. The text was not
  caught: the runs stopped 0.3 s after the trap, and eight more runs
  with a longer wait did not show it. One was before the fix of Y22
  and one after. Not seen without the IOKit log.

## Risks

- **R1. Y21.** The keyboard and the tablet are usable under macOS only
  once user space starts the IOKit daemon and the DriverKit HID
  driver. What that driver then asks of the model's devices is not
  measured: the stops after Y21 are unknown.
- **R2. F1** makes each restart of the RAM disk system a watchdog
  reset in place of a clean one.
- **R3. The reset time is host time.** A snapshot taken inside the 50
  ms completes the reset at once on restore.

## The runs

All on helios, in `b2810`, the 13.5 boot set read in place from
`b2756/set`, 8 GiB, 8 vCPUs, no NIC, a blank disk of 16 GiB on the
ANS2, the display, the USB keyboard and the tablet in the description.
"Scratch" is a build with log lines that are in no commit: one line
for each xHCI command, control request (by the names of the USB 2.0
and HID 1.11 specifications, no payload), doorbell and port write.

| Run | Build and root | Result |
|---|---|---|
| `a1` | `next`, scratch, RAM disk, 95 s | Y21 as in MC7d. The three deferral lines |
| `a2` | the same, 80 s, the RAM kept for the read | 352 entries, 370 chains, none in a HID driver |
| `a3`, `a5` | the same with `io=0x3f` and `io=0x7` | 19 `No Op` commands in 6 to 8 s, no enumeration |
| `a4` | the same with `io=0x7` | F2 |
| `b1` | scratch with the port writes, 300 s asked | 3796 resets in 45 ms. F1 at 113.8 s |
| `b2`, `c1` to `c3` | the same with `io=0x7`, 40 s | 3963, 2165, 3204, 2146 resets, all enumerate |
| `d1` to `d4` | the same, the port lines sampled | `d3` never enumerates, `d1` 6 s late, `d2` and `d4` good |
| `e1` to `e6`, `f1` to `f8` | the fix, scratch, `io=0x7` | 13 of 13 that reach USB: 1 reset, enumerated. `e4`: F2 |
| `e7`, `e8` | the fix, scratch, 60 s | 1 reset, enumerated |
| `g1`, `g2` | `next` and the fix, with `-restore` | the ports in device mode, no enumeration |
| `h1`, `h2` | `next` and the fix, the composed disk of `b2793/compose-d` | S16 at 17.7 s and 29.7 s. `h2`: enumerated, the two deferral lines |
| `j1`, `j2` | `next`, 135 s | F1 at 113 s |
| `j3`, `j4` | the fix, scratch, 135 s | 1 reset, enumerated, F1 at 121 and 122 s |

## Questions for the operator (MC7e)

- **Q51. Y21 (the end of this chain).** The HID path needs a root
  whose user space starts the IOKit daemon. O1: leave USB input until
  MS5 is reached (Q1 of MC12f, the SEP decision), then a card that
  measures what the DriverKit HID driver asks of the model. O2: stop
  USB input under macOS with the chain of MC12f (its O3).
  Recommended: O1. `DESIGN.md` already places MN23 after MS5, and the
  model is ready up to the hand-over of the interface.
- **Q52. F1.** Recommended: a card for the PMP model's owner (#2806):
  the PMP's answer to the request that its driver sends before a
  restart.
- **Q53. The reset time on other machines.** Recommended: leave every
  other machine on the reset that completes inside the write. Linux,
  Windows and EDK2 enumerate with it, and a change there needs the
  gates of those machines.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `b0926fda8`. Both
are checked again after the last commit, with the result in the card's
report. No file was taken out of the boot set. The composed disk was a
copy-on-write copy of the one of `b2793`, removed after its run. The
work folder `b2810` holds scripts, logs of our models and the builds.
The runs, the blank disks, the RAM file of run `a2` and the builds are
removed after the last run. No `vmlab-hv` of the work folder runs.

What left helios: vmlab-hv's own log lines, counts, times, the names
of USB requests with their lengths, the names of the entries of the
kernel collection (about 70 names with USB, HID or display in them, where
three were wanted), IOKit class names, and the open source words
"matching deferred by". Slips, none in a commit:

- **S1.** A filter for the word "panic" on run `a4` printed six
  console lines of drivers into the session (addresses masked): four
  of a display port adapter class, one of an error handler and one of
  the watchdog.
- **S2.** The read of the three deferral lines of run `a1` printed a
  fourth line, of a temperature sensor class, with them.
- **S3.** The first line of the panic of run `b1` was printed with the
  name and line number of a source file of the driver. The later reads
  print the count of panic lines only.

## Sources read (MC7e)

`MC6-REPORT.md` (MC7d, MC12e, MC12f) and `MS7-REPORT.md` (G1) of this
repo, `usb/xhci.rs`, `usb/hub.rs`, `usb/tests.rs`, `apple.rs`. XNU
8796.141.3 (open source): `iokit/Kernel/IOService.cpp` (the deferred
match, `iokitDaemonLaunched`, `startDeferredMatches`) and
`libkern/c++/OSKext.cpp` (`iokitDaemonAvailable`). The USB 2.0
specification (7.1.7.5, chapters 9 and 11), the HID 1.11 specification
(the class requests by name), the xHCI specification (4.19.1.1, 4.19.5,
5.4.8). Our model's logs and the guest's console, on helios. Nothing
was copied.

# MC6p (card #2813): m1n1 asks the port controller for the device role, the model has a USB host on a type C port that enumerates m1n1's proxy, and one visit to the Mac is written

The report of card #2813. The card's name is MC6p, which card #2738
used before for the SPMI controllers (above): this section is the one
of the USB proxy. The source is the operator's answer O1 to Q1 of MC12f:
the SEP model learns from a trace of the real SEP under the m1n1
hypervisor (card #2815), and that needs m1n1's USB proxy on the J293
Mac, which MC6o left with no fix. The method, the sources and the
operator's steps are in `M1N1-SETUP.md`, section "The device role of the
USB-C ports, and the next visit", and its codes (`H`, `B`, `T`, `W`,
`MR`) are used here. Every *measured* fact is from helios on
2026-12-19, as the account vmlab, in the work folder `b2813`, and from
the Mac `m1` over its connection, read-only.

## The result in short

- **F1. The sources have no command that sets a data role on a plain
  cable** (H1 to H3). The Linux driver and m1n1 read what the
  controller decided. The only commands that change a role are the
  swaps of USB Power Delivery: `SWUF` for the device, `SWDF` for the
  host (`tps6598x_dr_set`). So the card's assumption, that m1n1 lacks
  one command that the HPM waits for, is not exact: what m1n1 can ask
  is a swap, and a swap needs a partner that speaks Power Delivery.
- **F2. m1n1 differs from Linux in a second point: the order** (H4).
  Linux brings the PHY and the USB controller up after the port
  controller reports a connection, because a connection resets what is
  between the PHY and the connector. m1n1 brings the PHY up right
  after `SSPS`, with no wait.
- **F3. The patch does both** (B1): a wait for the plug, `SWUF` where a
  plug has no USB 2.0 connection in the device role, and a second PHY
  bring-up before the USB controller starts. It is
  `hv/scripts/m1n1-usb-role/vmlab-usb-role.patch`, on top of the
  screen page patch, with the build option `VMLAB_USB_ROLE=1`, and its
  page shows the state before and after and the result of the command
  (B2).
- **F4. Built on helios** (B3): `m1n1.bin`, 3,866,624 bytes, SHA-256
  `1ce3620c`, in `/home/vmlab/src/stc/b2813/m1n1-1.9.9/build`, by
  `hv/scripts/m1n1-usb-role/build.sh`. zeus was not needed.
- **F5. Tested in the model with a fake host** (T1, T2). The M1 machine
  of vmlab-hv got a type C port with a USB host on its cable
  (`apple_typec_host`): the port controller takes the swap, the DWC3
  has a device half, and a host inside the model enumerates the
  gadget. With the build of F4 the controller of that port gets `SSPS`
  and then `SWUF` and nothing else, the port becomes the data device,
  m1n1 starts its gadget, and the host enumerates the device 1209:316d
  with 4 interfaces at address 1. No USB device of helios was opened.
- **F6. Whether it works on the Mac is not known** (T3, H7). The model
  does what the texts say a controller does. If the controller of the
  Mac reports no plug at all, no source has a command for it, and the
  page of the visit says so.
- **F7. The visit is W1 to W9.** The factory copies the boot object to
  the stub's Data volume. At the Mac: make the stub the startup disk
  (it is `Macintosh HD` now, *measured*), one `kmutil configure-boot`
  in the stub's Recovery, the cable in the port nearest the hinge, one
  photo, and `dmesg` on zeus. S8 goes back.

## What was built

| Part | Where | What |
|---|---|---|
| The patch | `hv/scripts/m1n1-usb-role/vmlab-usb-role.patch`, `build.sh` | B1 to B3 |
| The port controller | `vmlab-hv-devices`, `apple/cd321x.rs` | A port that faces a host (`Cd321x::facing_host`), `SWUF` and `SWDF` on it, the status and data status of each role, the link flag, the log of the commands |
| The device half of the DWC3 | `vmlab-hv-devices`, `usb/dwc3/device.rs` | The id of a DWC_usb31, device and endpoint commands, the event buffer, the link by the run bit and the flag, and the host that enumerates |
| The machine | `vmlab-hv-vmm`, `apple.rs`; `vmlab-hv-proto`, `machine.rs` | `apple_typec_host`: its checks, the controller and the DWC3 of that port, and in the tree the second DART and `mapper-usb<n>` that m1n1 starts its gadget by |

A machine without `apple_typec_host` is as before: the swap commands
stay unknown on its controllers, its DWC3 reads the id it read, and its
tree has no mapper.

The marks (HM4): the status of a port that faces a host, the role at
power-on, and the lower half of the DWC3's id are D. `SWUF`, the bits
and the result byte are E (the Linux driver). The events and the phases
of a control transfer are E (m1n1's driver, which is the guest).

## The tests

| Test | Crate | What it shows |
|---|---|---|
| `a_port_that_faces_a_host_becomes_the_data_device_by_swuf_and_logs_its_commands` | `vmlab-hv-devices` | The status and data status of each role, the events, the link flag, the command log, a snapshot, a reset and an unplug |
| `the_host_on_the_cable_enumerates_the_gadget_once_the_port_is_the_data_device` | `vmlab-hv-devices` | A gadget driver of the test, written after m1n1's, is reset and enumerated in six requests, and an unplug ends the link |
| `the_host_gives_up_a_gadget_that_stalls_or_takes_no_address` | `vmlab-hv-devices` | The two ways the host ends early |
| `a_front_end_without_a_device_half_stores_the_device_registers` | `vmlab-hv-devices` | Every other DWC3 is as before |
| `a_type_c_port_with_a_usb_host_on_its_cable_has_the_gadget_nodes_and_a_device_half` | `vmlab-hv-vmm` | The checks of the description, the tree, the id of the two DWC3 |
| `apple_typec_host_stays_off_the_wire_when_absent` | `vmlab-hv-proto` | An older description means what it meant |
| `m1n1_with_the_role_patch_asks_for_the_device_role_and_a_host_enumerates_its_proxy` | `vmlab-hv-tests`, `s1_apple` | F5, with the Mach-O of F4 in `VMLAB_HV_TEST_APPLE_M1N1_USB_ROLE`. Not in the merge bar: it needs the build. 1 passed on helios |

## Risks

MR10 to MR14 of `M1N1-SETUP.md`. The largest is F6: the visit may show
that the controller of the Mac sees no plug, or refuses the swap. The
table "What each reading means" names the next step for each line.

## The handling of the files

No Apple file was downloaded, opened or handled, and no Apple binary
was disassembled. `just ci::apple-assets` was green before the work at
`0536b0f3c`, and after it: see the card's result. The folder
`/home/vmlab/src/stc/b2813` on helios holds the source archive of m1n1
v1.9.9, its patched tree and build, a cargo target folder, and the logs
of the model runs. No `vmlab-hv` of the card runs. On the Mac the card
read the names of three folders, the name of the startup volume, the
size of one file of ours and the first 8 digits of its hash, and made
and removed one empty file on the stub's Data volume. For the install
of 13.7.8 it read the name and size of the installer app, the version
that its asset list names, the free space and the list of volumes, and
it made the empty APFS volume `vmlab-ventura` in the container of
macOS (`disk4s8`, `diskutil apfs addVolume`, no root, no resize). No
volume of macOS 26.6 was written, and no identity value of the Mac is
in the repo, the card or the session.

## The install of macOS 13.7.8 (the operator's answers of 2026-12-19)

- **F8. The answers are recorded.** `DESIGN.md` has MQ9 = yes, MQ11 =
  yes (the operator's O1 to Q1 of MC12f) and MQ-T = O2 beside MQ9 and
  MQ11.
- **F9. Prepared on m1 over ssh** (*measured*): the installer is there
  and installs 13.7.8, 413 GB of the container are free, the volume
  `vmlab-ventura` is made, FileVault is off. A USB stick of 31 GB is
  in the Mac, and a `createinstallmedia` that this card did not start
  ran onto it and ended: the stick holds the installer app, 13 GB in
  all. The card left that run alone and ran none of its own.
- **F10. The steps are written:** `M1N1-SETUP.md`, "The install of
  macOS 13.7.8 (I)", I1 to I9, with the order of the whole visit at
  the top of "The steps of the visit (W)". Path 1 starts the installer
  from the stick. Path 2 has no stick: `startosinstall` from the
  stub's Recovery of 13.5 onto `vmlab-ventura`. Path 2 is *untested*,
  and three things about it are not known (the end of that section).
  The install comes before the readings of m1n1 in both paths, so the
  visit ends with the Mac in m1n1.
- **F11. Not known before the visit:** whether the installer of 13.7.8
  takes a volume of a container that macOS 26.6 wrote (MR17), and that
  the install writes a folder of its own in the shared `Preboot` and
  `Recovery` volumes (MR16, *from memory*).

## Questions for the operator (MC6p, card #2813)

None is open from this card. The operator's answers MQ9, MQ11 and MQ-T
are in `DESIGN.md`. One thing for the leader to confirm with the
operator: who started the `createinstallmedia` that F9 saw.

## Sources read (MC6p, card #2813)

The list of `M1N1-SETUP.md`, "Sources", for card #2813: m1n1 v1.9.9,
four files of Linux for command names, register numbers, bit positions
and the order of the bring-up, the Linux tree of the J293, and chapter
9 of the USB 2.0 specification. Nothing was copied, and the patch holds
the context lines of m1n1 that its hunks need.

# MC12g: the SEP model without a trace: the firmware file on `iSCPreboot` (S17), the boot conversation, the discovery and the endpoint table (EO2). The SEP path of the boot task passes on the tree as built, with the `xART` child of the SEP's nub taken out by the removal table (MQ4 = O1), and the next stop is S22, not of the SEP (card #2814)

Card #2814, 2026-12-19 and 20. Base: `next` at `726f6263a`. Work folder
on helios: `b2814`. Source of the task: the operator's answer O1 to Q1 of
MC12f (overseer mail 1998). By V6 and MD10 this section holds names,
counts, sizes, offsets and message types only. The console has no kernel
time on these lines, so the times are host seconds from the start of a
run. No Apple binary was read or patched, and no setting turns a check
of the guest off (ST5). The tree edits BASE and FE named here were
scratch changes for one boot and are in no commit. The one edit that is
committed is the removal of D4.

**The operator's answers of 2026-12-19** (overseer mail 2001, in the
card's text, recorded in `DESIGN.md` at MQ4 and MQ6) came while the
first part of this card ran, and the second part acts on them:

- MQ4 = O1. The boot stage may remove from the tree in memory a node
  whose device is outside the goal line, each one named in a table in
  the code and in the boot log. Form F-e is built this way (D4, S16).
- MQ6 = O1. The SEP model keeps keys of its own per machine in the
  machine folder, like the swtpm state. So the model may give the
  "firmware accepted" reply and serve keys of its own. The formats of
  key store requests still come from the trace of #2815. This card
  builds what the open texts name and stops at the first request whose
  format no open text gives. The chain did not meet such a request, so
  no key and no file in the machine folder is built yet.

## The result in short

- R1. **The firmware file is on the composed disk** (S17): the composer
  writes the SEP firmware member of the restore image to `iSCPreboot`
  as `SFR/current/sep-firmware.img4`, as a whole Image4 with no
  manifest around the member. The guest's loader takes that form and
  refuses the member by itself.
- R2. **The SEP model's boot conversation and discovery are built**, by
  the open texts, and the 13.5 kernel leads the conversation to its end
  on the model: get status, boot TZ0, get status, boot IMG4, the shared
  memory message, the answer to boot IMG4. Five stops on the way are
  fixed, one commit and a test each (S17 and S18 share a commit, since
  one function gives both forms).
- R3. **The endpoint table is built**: T1's 15 endpoints, the messages
  the texts name, a log line for each message with no answer.
- R4. **The boot task of data protection ends without an error on the
  tree as built** (run m1, and run i2 before it in the scratch form
  F-e). launchd goes on through five more boot tasks. After the
  discovery the kernel sends the SEP nothing. The chain did not meet a
  key store request.
- R5. **S16 is fixed by the removal table** (MQ4 = O1, D4): the boot
  stage takes the `xART` child of the SEP's nub out of the tree in
  memory and names it in the boot log. Before the fix (run j1) the task
  looked for the gigalocker before it loaded the firmware, and nothing
  but the HMAC invalidation reached the mailbox.
- R6. **The next stop is S22, and it is not of the SEP**:
  the boot task `mount-phase-2` fails to remount the root for writing.
  Its cause by the published source is the missing volume group of the
  composed disk. Open, Q2 below.
- R7. **`next` at the base of this card did not reach launchd with
  the composed disk** (F1 below). With `next` merged at `b0926fda8` or
  later (the D7 fix of YC7b, #2442) run m1 meets neither stop and
  needs no scratch edit. Two stops of other cards come first: D7 of the
  DCP (#2804, #2812) at 9.9 s, and behind it the 20 s wait of the GPU's
  coprocessor (#2806). Every boot of this card past them had scratch
  tree edits that put the tree back to before those cards.

## Findings about `next` (not of this card)

- F1. Run r0, `next` as it is, the disk of MC12e: the kernel panics at
  9.9 s on the ring buffer check of AppleDataQueue. That is stop D7 of
  YC7 (`MS6-REPORT.md`). Before YC7 the same disk reached the boot
  tasks at about 17 s.
- F2. Runs r1 and g2, with the eight nub properties of YC7's D1 removed
  for the boot (scratch): the boot tasks start, and at 30.6 s and
  41.5 s the kernel panics because the GPU's coprocessor did not start
  in 20 s (RTBuddy of GFX). That is the open stop of GPU YC4.
- F3. With `pre-loaded` of the PMP's nub removed as well (the tree of
  before GPU YC3) neither stop is met. All runs from g3 on used both
  scratch edits (called BASE below). The models of #2806, #2810 and
  #2812 were not touched.

## Measured for S17: what the task checks of the file

- The open texts say where the firmware is kept (T1) and nothing of
  the file's form. The task prints two assertion lines with a source
  line each and no text.
- MC12f's F-f: the member by itself (an Image4 payload, `IM4P`): an
  assertion three source lines after the open fails, exit 1.
- Run g3: the same bytes as a whole Image4 (`IMG4`: the tag, then the
  member, no manifest, 11 bytes more than the member): the task passes
  its checks and hands the file to the kernel. So what the task checks
  is the container's form. It does not ask for a manifest.
- The file is 6,179,065 bytes on the disk, mode 0644, owner root. The
  member has 6,179,054.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S16 | the gigalocker of the xART volume | boot task data-protection (seputil, pid 5) | 38.1 s (run j1, a loaded host) | **fixed**: the removal table takes the `xART` child of the SEP's nub out of the tree in memory (MQ4 = O1, run m1) |
| S17 | the task cannot load `SFR/current/sep-firmware.img4` | the same task | 17.7 s (MC12f) | **fixed**: the composer writes the file as a whole Image4 (run g3) |
| S18 | the kernel panics in AppleSEPFirmware: the file is larger than the `SEPFW` region of the memory map (0x5e48f9 against 0x5e48ee bytes) | the kernel, called by seputil | 16.9 s (g3) | **fixed**: the boot stage puts the same whole Image4 into the region (run g4) |
| S19 | the kernel sends get status, reads no answer and panics in AppleSEPBooter after 50 s with the IOKit timeout code | the kernel | request 19.3 s, panic 69.4 s (g4) | **fixed**: the mailbox has the fill of its queues (run g7) |
| S20 | the kernel panics in AppleSEPBooter on the status it reads out of the answer | the kernel | 42.2 s (g7, loud log) | **fixed**: the data of the answer is 1 in the boot ROM and 2 after boot TZ0 (sweeps sa, sb) |
| S21 | after boot IMG4 the kernel sends type 0x14 to endpoint 0xfe, waits 60 s for the ROM's answer and panics in AppleSEPBooter | the kernel | message 17.4 s, panic 77.4 s (i1) | **fixed**: the model takes the type as the shared memory message and answers boot IMG4 (run i2) |
| S22 | `mount` (pid 7) exits 69: the root, a snapshot mount, cannot be remounted for writing | boot task mount-phase-2 | 19.4 s (i2), 22.8 s (m1) | **open**, not of the SEP: Q2 |

- **S19, measured.** A trace of the mailbox's accesses (run g6, a debug
  line for each): after the reply is in I2A the kernel reads the I2A
  control again and again and never the message. Earlier it wrote bit 0
  of that control. With the count and the pointers of the queue in the
  control, which the mailbox of every other ASC has had since MC12c, it
  reads the reply at once. Four interrupt lines alone (run g5) changed
  nothing: the kernel polls here. The lines are wired all the same
  (mark D), since the node has four.
- **S20, measured.** Run h1 with a distinct value in the parameter and
  in the data of the answer: the kernel's panic line names the data. A
  boot for each value: before boot TZ0 the kernel goes on with 1 and
  panics with 0, 2 to 8, 0x10, 0x20 and 0x40. After boot TZ0 it sends a
  second get status, goes on with 2 and panics with 1 and 3 to 8. No
  text has these values (T2 and T4 read the type only). Marked TR.
- **S21, measured.** The open drivers send type 0x18 to 0xfe. The 13.5
  kernel sends 0x14, with data in the form of a page number, right
  after boot IMG4, and then waits for the ROM's answer. T1 says that
  its tracer assumes an older SEP firmware. The meaning of 0x14 is an
  inference (TR): it stands where the shared memory message stands.
- **S16, fixed and measured.** Run m1: the tree as built at the
  branch's tip with `next` merged, the disk composed at that commit, no
  scratch edit. The boot log names the removal. The model logs eight
  lines, the conversation from the HMAC invalidation to the stage of
  the SEP's system, and no message is left without an answer. The task
  ends without an error, and five more boot tasks run to S22.
- **After the answer to boot IMG4** the model names seven endpoints on
  0xfd. The kernel reads them. In the 0.7 s to S22 it sends nothing
  more, on no endpoint. So this boot asks the key store nothing before
  mount-phase-2, and the card's stop rule (a key store request, or a
  reply that only a firmware would give) was not met.
- **S22, measured.** The console: the APFS driver refuses to
  write-upgrade a snapshot mount, `mount_apfs` reports "Operation not
  supported", `mount` exits 69. The published `mount.c` (diskdev_cmds):
  in phase 2 on macOS, `mount` asks the sysctl `vfs.generic.apfs.rosp`.
  When it is set, it hands over to `apfs_boot_util 2`. When it is not,
  it remounts `/` for writing. So the kernel does not see the composed
  disk as a read-only system volume with its data volume. The composer
  gives the data volume no group when the system volume names none
  (O53 of MC12d), and the restore image's system volume names none.

## The designs

- **D1 (S17, S18).** `boot_set::sep_firmware` gives the form the
  machine holds the SEP firmware in: an Image4 payload becomes a whole
  Image4 around it (`im4p::img4`), any other file stays. The composer
  writes that to `iSCPreboot` (`disk::isc_container`,
  `disk::SEP_FIRMWARE_PATH`, `disk::Inputs::sep_firmware`), and the
  boot stage loads it into the `SEPFW` region. The template build names
  the member of the boot set (`template::macos::SEP_KEY`). No manifest
  is made: who reads one is the SEP, and no firmware runs (KX2).
- **D2 (the model).** `vmlab_hv_devices::apple::sep`: three stages
  (boot ROM, after boot TZ0, the SEP's system), `answer` as a pure
  function of the stage and the message, `ENDPOINTS` with T1's 15
  endpoints, `discovery` for the seven that T1 names by four characters
  (sse, xars, xarm, hibe, pnon, skdl, stac). T1 gives the key store,
  the control endpoint, the biometrics, the credential manager and HDCP
  a description and no such name, so the model names none of them. The
  ping of the trusted accessory endpoint comes back (T1). Replies that
  find I2A full wait in the device, up to 64. The stage, the two page
  numbers and the waiting replies are in the snapshot.
- **D3 (the answer to boot IMG4).** It is the "firmware accepted"
  reply, which MQ6 = O1 allows the model to give: a SEP model with keys
  of its own is its own authority for it (mark D). The model reads
  neither page and runs no firmware (KX2).
- **D4 (S16, the removal table).** `macos_tree::REMOVALS` names each
  node that `macos_tree::fill` takes out of the tree in memory, with
  the reason, and the boot stage logs one line for each node it took
  out. The file on disk is not changed, and a tree without the node is
  left as it is. The one row is the `xART` child of
  `/arm-io/sep/iop-sep-nub`. Why xART is outside the goal line, as this
  card judges it:
  - The goal line is a headless macOS with the agent and then the
    login window (MD5). No stage up to it names the SEP's anti-replay
    storage as a feature.
  - The model has no xART service, and no open text gives the format
    of its requests (T1 calls its notes incomplete). The formats come
    from the trace of #2815.
  - The guest has a path of its own for a platform with no xART: with
    the node gone the task says so and goes on. No check is turned off
    by a setting (ST5): the tree says what the machine is.
  - When a later card builds the xART service, the row goes.

## Marks

| Part | Mark | From |
|---|---|---|
| get status, boot TZ0, boot IMG4, type 0x18 on 0xfe, their answers, the discovery message | E | T2 `hw/sep.py`, T4 `sep.rs` |
| the endpoint table, the ping of 0x18 | E, and T1 calls most purposes guesses | T1 "SEP" |
| the fill of the mailbox's queues | TR | run g6 |
| the status values 1 and 2 | TR | sweeps sa, sb |
| type 0x14 on 0xfe as the shared memory message | TR | runs i1, i2 |
| the four interrupts in the order of the other ASCs | D | the node has four; no trace shows a wait |
| the answer to boot IMG4 with no firmware read | D | MQ6 = O1 |
| the removal of the `xART` child of the SEP's nub | D | MQ4 = O1, runs j1, m1, MC12f F-e |
| the whole Image4 with no manifest | TR | runs g3, g4, MC12f F-f |

## The tests (made-up bytes and messages only)

- `im4p::tests`: the whole Image4 around a payload file, and what it is
  not made around.
- `boot_set::tests`: the SEP firmware is the whole Image4 of a payload
  file, and any other file stays.
- `disk_tests`: the `iSCPreboot` volume holds the file at its path with
  its mode and owner, the checker accepts the container, the two other
  volumes stay empty, no input leaves the volume empty, and a missing
  member is refused by name.
- `template::macos::tests`: the build puts the boot set's SEP firmware
  on the volume.
- `kernel_collection::tests`: the boot stage loads the whole Image4 of
  a payload file.
- `sep::tests` (23): the conversation of the open texts and of the 13.5
  kernel's order, the status values, the discovery against the table,
  the log's names, messages with no answer in each stage, the fill of
  the control, the interrupt lines, replies that wait, the snapshot (an
  old one too) and the reset.
- `macos_tree::tests`: the fill takes the node of the removal table
  out, names it with its reason, leaves the nub, its other child and
  the tree it was given, and removes nothing from a tree without the
  node.
- `s1_apple_macos` (seam S1): the boot log of a made-up tree with the
  nub and the child has the line of the removal.
- On the real image (helios, `VMLAB_MACOS_COMPOSE_WORK`): the result of
  the card names the run.

## The runs

BASE is the scratch tree edit of F3. FE is form F-e of MC12f (the SEP's
nub without its `xART` child). "File" is the firmware file on
`iSCPreboot`, put into a copy of MC12e's disk by a scratch test that
calls the composer's `isc_container`.

| Run | Build and form | End |
|---|---|---|
| r0 | `next` | D7 of the DCP, 9.9 s |
| g1 | `next`, file | D7, 9.9 s |
| r1 | the DCP nubs as before YC7 | the GPU's 20 s wait, 30.6 s |
| g2 | the same, FE, file | the same, 41.5 s |
| g3 | BASE, FE, file, the model | S17 passed, S18 at 16.9 s |
| g4 | g3 with the region's form | S18 passed, S19 at 69.4 s |
| g5 | g4 with interrupt lines | S19 unchanged |
| g6 | g5 with the access log | the kernel polls the I2A control |
| g7 | g6 with the fill | S19 passed, S20 |
| h1 | g7, scratch values in the answer | the status is the data field |
| sa1 to sa12 | the first status value in turn | 1 passes |
| sb1 to sb8 | the second status value in turn | 2 passes, then S21 |
| i1 | the status values in the model | S21, panic at 77.4 s |
| i2 | i1 with type 0x14 taken | the task data-protection ends, S22 at 19.4 s |
| j1 | i2 without FE (the tree as it is, BASE) | S16, exit 2, 38.1 s |
| m1 | the branch's tip with `next` merged and the removal table, the disk composed at that commit, no scratch edit | S16 passed, the SEP's boot to its end, S22 at 22.8 s |

## Questions for the operator (MC12g)

- **Q1 (MQ4, S16): answered.** MQ4 = O1. Built as D4. One point is
  this card's own judgement and is the operator's to confirm: that xART
  is outside the goal line (the reasons are in D4 and in the table).
- **Q2 (S22).** The composed disk has no volume group, so `mount`
  phase 2 tries to remount the sealed root for writing. The options:
  - O1. The composer puts the system and the data volume into one
    group of its own when the user's system volume names none, and
    names the Preboot directory by it. This reverses O53 of MC12d for
    that case. A card of the composer, size S to M, measured by a boot.
  - O2. Leave the disk as it is and find another form of the mount.
  - Recommendation: O1. S22 is the first stop of the tree as built.
- **Q3 (F1 to F3): closed by `next`.** With the D7 fix of YC7b
  merged, run m1 reaches the boot tasks with no scratch edit.
- **Q4 (the TR values).** The status values 1 and 2 and the type 0x14
  are in the model by this card's reading of the chain rule (fix each
  next stop of the SEP path). They are found by tries against the
  kernel, as the reply 0x7f of E5 was, which the operator decided
  (Q14). Confirm, or name the ones to take out.
- **Q5 (a source).** A web search shows forks of the Asahi kernel
  whose SEP driver boots the SEP of an M1 and talks to its key store.
  They were not read: their origin is not known to this card. Whether a
  card may read them for facts is the operator's decision, as MQ8 is.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `726f6263a`. After:
  see the card's result.
- The disk and the boot set were copy-on-write copies of those of
  `b2793`. The copies with the firmware file, the composed disk of the
  real-image test and the logs stayed in `b2814` on helios. The disk
  of run m1 was composed again at the branch's tip. The disks
  were removed at the end. No VM and no daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The tests use
  made-up payload files and messages. The two sizes of S18 are sizes of
  the member, which `template::macos::BOOT_SET` already names.
- Slips, none in a commit. (1) A window of nine console lines before
  S22 held the name of the system volume's update snapshot, which has a
  volume identifier in it. (2) Panic lines of the kernel were read with
  addresses masked: they name the driver's source file and line and
  hold a short message. This section gives the file names and
  paraphrases the messages. (3) Lines of launchd's boot tasks were
  printed with the guest clock's time, which is the model's own.

## Sources read (MC12g)

- T1, the Asahi Linux documentation: "SEP" (the endpoint table, the
  message format, the boot flow, the xART notes, the trusted accessory
  ping).
- T2, m1n1 v1.9.9: `src/sep.c`, `proxyclient/m1n1/hw/sep.py` (the boot
  conversation, the status and reply types, the discovery, the shared
  memory's layout). m1n1's tree on GitHub has no SEP tracer in
  `proxyclient/hv`.
- T4, the Asahi kernel: `drivers/soc/apple/sep.rs` (the same
  conversation, the acknowledgements, the shared memory).
- diskdev_cmds (APSL, published): `mount.tproj/mount.c` (the two mount
  phases and the sysctl that decides phase 2).
- `DESIGN.md` (E1 to E5, KX1 to KX3, MQ4 and MQ6 with their answers) and `MC6-REPORT.md`
  (MC6g, MC6i, MC12c, MC12e, MC12f), `MS6-REPORT.md` (YC7) and
  `MS7-REPORT.md` (GPU YC4) of this repo.
- Our model's logs and the guest's console, on helios.

# MC7f: G4 is an access past the BAR of the xHCI behind the PCIe host: the driver takes the controller for the part that the tree names and touches three words above 0x8000, and the model's BAR ended at 16 KiB. Fixed, and the next stop with it: the model took no command of that controller (Y24)

Card #2818, 2026-12-19. Base: `next` at `300ca8789` (with MC7e, the GPU
work of #2806 and the display work of #2804). Work folder on helios:
`b2818`. The composer, the APFS writer, the SEP device, the boot tasks,
the m1n1 patch, the DCP, IOMFB and AFK models and the PMP model are not
touched.

By V6 and MD10 this section holds names, counts, sizes, reg numbers,
offsets and times. No Apple binary was disassembled or changed (MD2,
MD3). What the driver does is read from our models' own logs, from the
guest's page tables and from the kernel's console, and described in our
own words. No setting turns a check of the guest off (ST5). No real USB
or PCIe device of helios was claimed: the devices are the model's.

## The result in short

- **J1. G4 cannot be seen on `next` as it is.** Every boot of `next`
  takes the panic of D7 (MS6-REPORT.md, YC7: the ring check of the
  display driver, open) at 10.4 to 13.2 s, 13 of 13 boots, with the GPU
  on or off and with four log filters. The links of the PCIe host come
  up at 10.1 to 11.6 s and the first access to the BAR of the xHCI at
  10.7 to 12.4 s, so D7 ends the boot before or just as the driver of
  that xHCI starts. G4 was measured with a scratch build that leaves the
  two display nubs as they were before #2804 (no commit).
- **J2. G4 came, and its cause is named.** With that scratch build, 1
  of 8 boots under the conditions of #2806 took the data abort (run
  `g5`, 15.8 s). The address of the fault is the kernel's mapping of the
  BAR of the xHCI plus 0x80c0. The tree names the controller of a real
  J274, an FL1100, in `compatible` of `pcie-xhci` and in a property
  name of that node, and the
  driver goes by that name, not by the PCI IDs of the model: before it
  starts the controller it reads and writes three words of the BAR, at
  0x8094, 0x80c0 and 0x80ec. The model's BAR was qemu-xhci's 16 KiB, so
  these words were two 16 KiB pages past the kernel's mapping of the
  BAR, in whatever the kernel had mapped there. See "G4".
- **J3. No range, BAR or `reg` of the model overlaps another.** The
  write left the BAR on the guest's side. The third `reg` of
  `/arm-io/pmp` took it in the runs of #2806 because the kernel maps
  that range read-only and, in those runs, right behind the BAR.
- **J4. G4 is fixed** (`fc00050f9`): under a macOS kernel collection
  the BAR of that xHCI is 64 KiB, and the bytes past the xHCI registers
  read 0 and take no write. After: 24 of 24 boots under the conditions
  of #2806 with no abort and the three words inside the BAR.
- **J5. The next stop, Y24, is fixed** (`8b1d8e4df`): the model took no
  command of that controller, the driver gave up after 2.0 s and turned
  the port off. The kernel never enables the stream of the port's DART
  and invalidates nothing, as MC6y found for a type C port. With the
  stream on at power-on and the DMA through a walk of the tables, the
  command completes in 24 of 24 boots.
- **J6. The chain ends with no stop left on this path.** The controller
  has no device. Its driver starts it, powers the eight root ports,
  finds nothing connected, and 2.0 s later saves the registers, stops
  the controller in order and takes PERST# of the port. With a device
  on it (a scratch run, `k1`) the driver enumerates the device to its
  address and stops where the type C ports stop, at Y21.

## The stops

Times are host times of vmlab-hv, with one to eight runs on the host.
The console of these runs has no kernel time.

| Stop | Time | What | Cause | Fix |
|---|---|---|---|---|
| G4 | 15.8 s (run `g5`, eight runs on the host). About 11.1 s in #2806 | a data abort of the kernel, a write permission fault at level 3, in 1 of 8 boots. In the other 7 the same write goes somewhere else and nothing reports it | the driver touches three words above 0x8000 of a BAR that ends at 0x4000 | `fc00050f9` |
| Y24 | the doorbell at 11.70 s, the port off at 14.35 s (run `j3`, alone) | the driver rings the command doorbell, no command completes, 2.0 s later it aborts the command ring, halts the controller, turns MSI-X off and takes PERST# | the stream of the function in `dart-apcie1` was off, and the model's window of it never saw the pages | `8b1d8e4df` |

## G4: three words past the BAR

- **Measured on `next` (task 1).** Runs `a1` to `a6`, `b1` to `b3`,
  `c1` to `c4`: the RAM disk root, 8 vCPUs, 8 GiB, the GPU on and off,
  the log filter of #2806 and three others, six of the runs side by
  side. All 13 take the trap of a panic at 10.4 to 13.2 s. The panic
  text has no data abort. Its backtrace names `IOSlaveProcessor`,
  `AppleFirmwareKit`, `AppleA7IOP` and `RTBuddy`, and the model's log
  has the message of the DCP that YC7 describes for D7. So this is D7,
  and it is in every boot.
- **The scratch build.** Two environment switches in an ignored
  checkout: the tree fill leaves out V3ac and the two DCPs do not run
  at the handover, which is the machine before #2804. One line of the
  CPU core's log for each write fault of the kernel, and one for each
  access of the PCIe xHCI (the offset, no value). None is in a commit.
- **The kernel's mappings.** A walk of the kernel's page tables of a
  paused run (run `e1`; T1SZ 17, 16 KiB pages, 356 tables, 93262 leaves
  that map a device). The first page of the third `reg` of `/arm-io/pmp`
  (`reg` 2, 0x23b500000, 0x80000 bytes) is mapped once, read-only. The
  BAR (0x6c0100000, one page) is mapped once, read and write, among the
  mappings of other devices. What follows it differs from run to run:
  in eight runs the page two after the BAR was unmapped in five, and a
  page of another device in three (`nb.py`, runs `g1` to `g8`).
- **The accesses.** With a BAR of 64 KiB in the scratch build (run
  `f1`) the model's log shows, after the MSI-X table and the capability
  registers: two words of the configuration space at 0xf4 and 0xf8
  written, then 0x80c0 read, written and read, 0x80ec read, written and
  read twice, and 0x8094 read, written and read. Then the driver reads
  USBSTS and starts the controller. With every one of these words
  reading 0 and keeping nothing, it goes on.
- **The abort itself.** Run `g5` (the 16 KiB BAR again, eight runs side
  by side): the panic text names a data abort, the last write fault of
  the kernel is a permission fault at level 3, its address has the page
  offset 0xc0, and the page two before it translates to 0x6c01000c0,
  the BAR. That is the write of 0x80c0. A read of the same address
  passes on a read-only page, which is what #2806 saw.
- **Why the PMP.** #2806 found the address in the third `reg` of the
  PMP. That range is the one read-only device mapping near the BAR. In
  run `g5` the page behind the BAR was another read-only page. In the
  runs with no abort the write went to a writable page or to none
  seen: 7 of 8 here, 9 of 12 in #2806. A write into another device's
  register with no report is the worse half of the fault.
- **The part.** `compatible` of `pcie-xhci` names the part of a real
  J274. Its node has 20 properties and 4 children, one property with
  the part's name in it (`usb-fl1100-gpe-index`). The three offsets are
  no register of the xHCI specification. What they do in the real part
  is in no open text that was read.
- **The fix.** `XhciController::set_bar_size`: BAR 0 takes a larger
  power of two, the registers stay where they are, and the bytes after
  them read 0 and take no write. No state is added, so a snapshot is as
  before. `apple::PCIE_XHCI_BAR` is 64 KiB, the smallest power of two
  that holds 0x80ec and is whole pages of the kernel. Only under a
  macOS kernel collection: the m1n1 path keeps qemu-xhci's BAR, which
  Linux sizes and drives as before.

## Y24: the stream of the function in the port's DART

- **The trace (runs `j3`, `j5`).** After the fix of G4 the driver sets
  up the three interrupters, writes the command ring pointer, runs the
  controller and rings the command doorbell. The model logs the
  doorbell and no command. 2.0 s later the driver writes Command Abort,
  halts, and turns the port off. The log of `dart-apcie1` shows the
  kernel's order: the TTBR of streams 1 to 15 cleared and translate
  set in their TCRs, later a TTBR for stream 1, and no write of
  STREAMS_ENABLE. A trial with the DMA through a walk of the tables
  alone (run `j4`) gave a DART fault ("no TTBR" for stream 1) and a
  panic 2 ms after the doorbell: the stream was off in the model.
- **The cause** is the one of MC6y's Y2 and MC7d's K4 for the type C
  ports, on the other DART: the 13.5 kernel never writes STREAMS_ENABLE
  of a DART that it sets up, and it maps a buffer and invalidates
  nothing. The PCIe xHCI still read its rings through a window of the
  DART that learns of a page at an invalidation.
- **The fix.** Under a macOS kernel collection stream 1
  (`pcie::FUNCTION_SID`) of `dart-apcie1` is enabled at power-on, and
  the xHCI reads and writes through `DartBus`, the walk at each access.
  The m1n1 path keeps the window and a DART with no stream enabled.
- **After it (runs `j6`, `m1` to `o8`).** The No Op command completes
  at once. The driver reads the two protocol capabilities, writes the
  status registers of the eight root ports, takes its events, and
  2.0 s after the start saves the registers of the controller, stops
  the command ring (the model answers with the event for it), halts,
  turns MSI-X off and takes PERST# of port 1. The link stays down for
  the rest of the boot (run `pc1`, 135 s). An orderly end: no abort of
  the command ring, and no error of the DART.
- **With a device (run `k1`, scratch).** The model's tablet left on
  root port 5 of this controller: Enable Slot, Address Device, Evaluate
  Context, Stop Endpoint and Set TR Dequeue Pointer complete, 56 event
  ring updates, no Configure Endpoint, and the port stays on for the 45
  s of the run. That is where the type C ports stop (Y21: the match of
  a HID interface waits for user space). The machine has no description
  key for a device on these ports, and none is added.

## The tests

- `usb::tests::a_controller_with_a_larger_bar_decodes_all_of_it_and_keeps_nothing_past_its_registers`
  (`vmlab-hv-devices`): the sizes that are refused, the size in the
  BAR, the capability registers in place, 0 and no kept write at the
  three offsets and at both ends of the new part, the same snapshot
  bytes after it, and the size after a reset of the controller.
- `apple::tests::the_bar_of_the_pcie_xhci_under_macos_holds_the_words_its_driver_touches`
  (`vmlab-hv-vmm`): the check for no access outside the BAR, made as a
  guest makes it. The BAR is sized and placed through the ECAM and read
  through the window. Under macOS the three offsets are decoded by the
  function and the first byte after the BAR is a master abort. On the
  m1n1 path the three offsets are a master abort. The three offsets and
  `PCIE_XHCI_VENDOR_END` are from our model's log of run `f1`.
- `apple::tests::the_pcie_xhci_under_macos_takes_a_command_through_the_tables_of_its_ports_dart`
  (`vmlab-hv-vmm`): STREAMS_ENABLE of the port's DART at power-on under
  macOS and on the m1n1 path, the halt of the controller while nothing
  translates, and a No Op command that completes after the kernel's
  order of writes, with no invalidation.

## The rows (HM4)

| Part | Mark | What may show it wrong |
|---|---|---|
| A BAR of 64 KiB for the xHCI behind port 1 under a macOS kernel | TR (runs `f1`, `g5`), D for the size | a driver that touches an offset past 0x10000. The real part's BAR size was not read |
| The words past the xHCI registers read 0 and keep nothing | TR (the driver goes on, 24 boots) | a later macOS that checks what it wrote there |
| Stream 1 of `dart-apcie1` enabled at power-on, DMA by a walk | TR (runs `j5`, `j6`), as MC6y's Y2 | a kernel that writes STREAMS_ENABLE itself: the write then decides |

## Seen beside the task

- **F3. D7 ends every boot of `next` at about 11 s** (J1). It is the
  open stop of the display chain, and it hides every stop after it: the
  PCIe xHCI, the GPU's firmware conversation, and the USB input that
  MC7e measured. The measurements of this card needed a scratch build
  for that reason.
- **F4. The Broadcom function behind port 2 has the same two faults
  as Y24.** Its DMA is a window of stream 1 of `dart-apcie2`, and that
  DART has no stream enabled at power-on. No driver was seen using it:
  the kernel sets the port up and nothing more follows in these boots.
  Not changed here.
- **F1 of MC7e is still there**: the restart of the RAM disk system
  ends in a panic at 135 s in run `pc1`.
- **The composed disk** (runs `pa1`, `pa2`, a copy-on-write copy of the
  disk of `b2793/compose-d`, with the scratch build): the PCIe xHCI
  runs the same way (the three words, the command, the port off), and
  the boot then stops at 33.9 s with eight runs on the host, the place
  of S16.

## Risks

- **R1.** Until D7 is passed, `next` does not reach the code that these
  two fixes serve. They are proven by the three tests and by the boots
  of the scratch build, not by a boot of `next` alone.
- **R2.** The three words are unknown registers. A driver that waits
  for a bit of them would stop there. The 13.5 driver does not.
- **R3.** A snapshot of a macOS machine from before this card restores
  with a BAR of the new size at the old address. 0x6c0100000, where the
  kernel puts it, is a multiple of 64 KiB.

## The runs

All on helios, in `b2818`, the 13.5 boot set read in place from
`b2756/set`, 8 GiB, 8 vCPUs, no NIC, a blank disk of 16 GiB on the
ANS2, `gpu = "agx"` unless said. "Loud" is the log filter of #2806 (the
device pages, the GPU, the ASCs, RTKit, the power manager). "Scratch"
is the build described under "G4".

| Run | Build and conditions | Result |
|---|---|---|
| `a1` to `a6` | `next`, loud, six side by side, 30 s asked | D7 at 10.8 to 13.2 s, 6 of 6 |
| `b1` to `b3`, `c1` to `c4` | `next`, the GPU on and off, with and without the input devices, four log filters | D7 at 10.6 to 12.3 s, 7 of 7 |
| `d1` to `d8` | scratch, loud, eight side by side, 50 s | no trap, 8 of 8. 201 write permission faults of the kernel in each, all on RAM |
| `e1` | scratch, 22 s, the walk of the page tables | the mappings of "G4" |
| `f1` | scratch with a BAR of 64 KiB | the three words, then the controller starts |
| `g1` to `g8` | scratch, the 16 KiB BAR, loud, eight side by side, 28 s, the walk | `g5`: G4 at 15.8 s. 7 with no trap |
| `h1` to `h8`, `i1` to `i8` | the fix of G4, scratch, loud, eight side by side | no trap, the three words inside the BAR, 16 of 16 |
| `j1` to `j3` | the same, alone | Y24: the doorbell, 2.0 s, the port off |
| `j4`, `j5` | a trial: the walk without the stream enabled | a DART fault and a panic 2 ms after the doorbell |
| `j6` | both fixes, scratch, alone, 40 s | the command completes, the port off after 2.0 s, in order |
| `k1` | both fixes, scratch, the model's tablet on the controller | enumerated to its address, then Y21 |
| `m1` to `m8`, `n1` to `n8`, `o1` to `o8` | both fixes, scratch, loud, the GPU's coprocessor on, eight side by side, 35 s | 24 of 24: no trap, no data abort, the three words inside the BAR, the command completed, the port turned off |
| `pa1`, `pa2` | the same, the composed disk | the same on the PCIe xHCI, then the stop at 33.9 s |
| `pb1`, `pb2` | the same, with the USB keyboard and the tablet | no trap in 45 s |
| `pc1` | the same, 140 s | the port stays off, F1 at 135 s |
| `pd1` to `pd3` | both fixes, the display nubs as on `next` | D7 at 13.3 to 16.6 s, before the driver reaches the three words |

## Questions for the operator (MC7f)

- **Q54. D7 before the stops behind it.** Every card that measures a
  boot of 13.5 past 11 s now needs a scratch build. Recommended: the
  cards that chain on the GPU, USB or PCIe wait for the fix of D7
  (#2812 and its follow-up), or state the scratch build in their task.
- **Q55. F4, the Broadcom function.** O1: a card that gives it the
  walk and the enabled stream, with a test, before a driver is seen
  using it. O2: wait for a boot that uses the network. Recommended: O1,
  it is the same two lines and one test.
- **Q56. A device on the USB-A ports.** The path works to Y21 with the
  model's tablet (run `k1`). A description key for it is a feature that
  nobody asked for. Recommended: none until USB input under macOS is
  decided (Q51).

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `300ca8789`. Both
are checked again after the last commit, with the result in the card's
report. No file was taken out of the boot set. The composed disk was a
copy-on-write copy of the one of `b2793`, removed after its runs. The
runs, the blank disks, the page table lists and the builds are removed
after the last run. No `vmlab-hv` of the work folder runs.

What left helios: vmlab-hv's own log lines, counts, times, offsets,
the `reg` entries of `/arm-io/pmp` and `/arm-io/apcie` (addresses and
sizes of the public map), the property names and sizes of the nodes
`apcie`, `pci-bridge0`, `pci-bridge1` and `pcie-xhci` with the
`compatible` strings of three of them, the names of
nine kernel extensions in a backtrace, and physical addresses of device
pages. Slips, none in a commit:

- **S4.** The scratch log of the configuration writes of the PCIe xHCI
  printed the bytes that the driver wrote into three configuration
  words (0xf4, 0xf8 and 0x710) into the session. The later reads print
  the offset only.
- **S5.** One summary line printed the value of a register of the
  kernel at a fault (a pointer of the running kernel).

## Sources read (MC7f)

`MC6-REPORT.md` (MC6y, MC7d, MC7e), `MS6-REPORT.md` (YC7) and
`MS7-REPORT.md` (GPU YC4) of this repo, `usb/xhci.rs`, `usb/tests.rs`,
`apple.rs`, `apple/pcie.rs`, `apple/dart.rs`, `apple/macos_tree.rs`.
The registers of the xHCI, the command types and the registers of the
DART are named from the constants and comments of those files, which
give their own sources. No new outside text was read. Our model's
logs, the guest's page tables and the guest's console, on helios.
Nothing was copied.

# MC12i: S22 is passed: the composer makes the volume group of the system and the data volume. The next stop S23 is the kernel's refusal of an unencrypted data volume, and it is measured as far as the open texts reach

Card #2825, 2026-12-19. Base: `next` at `7479c577c`. Work folder on
helios: `b2825`. By V6 and MD10 this section holds names, counts,
sizes, flags and offsets only. No Apple binary was read or patched, and
no setting turns a check of the guest off (ST5). The scratch disks of
the measurements were copies of the composed disk on helios and are in
no commit.

## The result in short

- R1. **S22 is fixed and passed on the real disk** (runs a1, a2). The
  composer puts the system and the data volume into one volume group.
  The 13.5 kernel then says that the root is the read-only system
  volume of a volume group, and the boot task `mount-phase-2` no longer
  remounts the root for writing.
- R2. **The next stop is S23, open**: in `mount-phase-2` the kernel
  panics in the APFS driver, because an unencrypted data volume is not
  allowed. Host time 20.9 s.
- R3. **S23 is measured by scratch boots** (b1, k1 to k7): what the
  kernel asks of an encrypted data volume, step by step, as far as
  made-up bytes in the published layouts go (F1 to F7 below). No key
  store request reached the SEP model in any run.
- R4. **MS5 is not reached.** Two more stops stand between S23 and the
  daemons, both seen in the scratch runs: the SEP model does not reach
  what the kernel calls stage 1 of the SEP's system (S24, a panic 65 s
  after the boot conversation), and the GPU coprocessor's 20 s wait of
  GPU YC4 (#2806, not of this card) at about 29 s of host time, which
  every boot that lives that long meets on `next` as it is.

## Measured for S22 (task 1)

From the open texts:

- T-a. diskdev_cmds, `mount.tproj/mount.c`: phase 2 on macOS hands the
  work to `apfs_boot_util 2` when the sysctl `vfs.generic.apfs.rosp` is
  set, and remounts `/` for writing when it is not.
- T-b. XNU 8796.141.3, `bsd/sys/attr.h`: the capability
  `VOL_CAP_FMT_VOL_GROUPS` says that a volume is part of a volume
  group, "a read-only system volume and a writable data volume".
  `bsd/kern/bsd_init.c` reads it of the root.
  `bsd/vfs/vfs_syscalls.c`: the data volume is mounted by its role
  (`VFS_DATA_ROLE`) from the root's mount, at
  `/System/Volumes/Data` (`bsd/vfs/vfs_subr.c`).
- T-c. The Apple File System Reference, page 59, and linux-apfs-rw
  `apfs_raw.h`: a group is `apfs_volume_group_id` in both superblocks,
  the roles system (0x1) and data (0x40), and the flag
  APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE (0x10). The system volume's
  inode numbers carry UNIFIED_ID_SPACE_MARK. No open text has the
  firmlinks' on-disk form. The APFS driver, which decides the sysctl,
  is closed.

On the composed disk (a scratch test with the reader, flags and counts
only; the system volume's records are the restore image's):

- The system volume has `apfs_features` 0x12 before and after: the
  group flag was set already, with a zero group (O23). Its next object
  identifier carries the mark.
- The firmlink list has 18 lines. 17 of the system paths are on the
  system volume, all 17 are directories with the flag `SF_FIRMLINK`
  (XNU `bsd/sys/stat.h`), the attribute `com.apple.fs.firmlink` and a
  marked inode number. All 18 data targets are on the composed data
  volume.
- The mount points `Data`, `VM`, `Preboot`, `Update`, `xarts`,
  `iSCPreboot` and `Hardware` are under `System/Volumes`, and
  `apfs_boot_util` is at the path of T-a.

So the restore image's system volume is made for a group in every
field but the group identifier, which an installer writes when it
makes the data volume.

## The design (S22)

- **D1.** `disk::compose` gives the system volume it makes again and
  the data volume one group: the one the user's superblock names, and
  where it names none, the system volume's own identifier. The writer
  already sets the flag on both members and refuses a group that is
  not one system and one data volume (`volume::check_groups`).
  `Disk::group` replaces `data_group` and `preboot_group`.
- **Why the system volume's identifier** (mark D): the Preboot
  volume's directory is named by the group, and the loader of the
  first process opens the directory named by the system volume's
  identifier (S13a of MC12e). With this choice the directory, and
  `apfs-preboot-uuid` of the boot stage, stay as they are. The
  reference asks of the group identifier only that it is not zero.
- This reverses O53 of MC12c-w4 for the composer, which keeps no
  superblock since MC12d (it makes the system volume again). `inplace`
  is unchanged.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S22 | `mount` (pid 7) exits 69: the root cannot be remounted for writing | boot task mount-phase-2 | 22.8 s (m1 of MC12g) | **fixed and passed**: the group of D1 (runs a1, a2) |
| S23 | the kernel panics: an unencrypted data volume is not allowed | the APFS driver's mount of the data volume, called by `apfs_boot_util` in boot task mount-phase-2 | 20.9 s (a2); kernel time not read | **open**: Q1 |
| S24 | the kernel panics: the SEP's system failed to boot at stage 1 | the kernel's SEP driver, 65 s after the answer to boot IMG4 | 82.8 s (k7, a scratch form) | **open**, seen only when a boot lives that long: Q2 |
| (YC4) | the GPU coprocessor does not start in 20 s | the kernel, RTBuddy of GFX | 29.0 s (k6) | not of this card (#2806): Q3 |

## Measured for S23 (scratch boots, nothing committed)

Each run is a copy of the composed disk with fields changed by a
script on helios: the data volume's `apfs_fs_flags`, and keybags
written by the published layouts (the reference's chapter
"Encryption": `kb_locker_t`, `keybag_entry_t`, `nx_keylocker`,
`nx_mkb_locker`, AES-XTS with the identifier as both keys). Every key
blob was 40 made-up bytes.

- F1 (b1). The data volume with APFS_FS_ONEKEY in place of
  APFS_FS_UNENCRYPTED and no keybag: the panic of S23 is gone. The
  mount fails: no volume key (error 2), no metadata crypto state.
  `mount-phase-2` exits 74. Before the mount the task tries to migrate
  media keys, the step `APFSContainerMigrateMediaKeys` of T-a, and
  finds none.
- F2 (k2, k3). With a container keybag (`nx_keylocker`), empty or
  with an entry of the volume key (tag 2, the data volume's
  identifier): the kernel asks for a wrapped media key under the
  **container's** identifier with tag 1 (equality checked), the tag
  the reference calls reserved, and does not find it. The mount fails
  as in F1.
- F3 (k4). That entry in the container keybag is not found either.
- F4 (k5). With a media keybag (`nx_mkb_locker`, object type `mkey`)
  encrypted as the container keybag is: the kernel calls it
  malformed.
- F5 (k6). The media keybag **not encrypted**, with the entry of F2:
  no key error is printed any more. The task goes on to the effaceable
  storage (four lines) and then waits. No message reaches the SEP
  model. The run ends at 29.0 s in the GPU's 20 s wait.
- F6 (k7, k6 with the PMP nub's `pre-loaded` removed for the boot, the
  scratch edit NOGPU of MC12g): the task still waits. At 82.8 s the
  kernel panics because the SEP's system failed to boot at stage 1
  (S24), 65.0 s after the model answered boot IMG4. One access of the
  SEP's block past the model's registers is logged at the panic. The
  model logged no message after the discovery.
- F7 (k1). A container keybag with an entry of unlock records (tag 3)
  that names a volume keybag: the kernel takes a data abort at 9.1 s,
  right after the APFS driver loads and before the root mount. The
  cause was not found, and the entry was left out of the later runs.

What this says: on this machine the data volume must be encrypted,
its keys are media keys wrapped in the unencrypted media keybag of
the container, and the step after the keybag goes through the
effaceable storage and then waits on a service that our machine does
not give. That the wait is for the SEP's key store is an inference:
the kernel's own SEP driver gives up on the SEP's system 65 s after
its boot, and the model serves no endpoint past the discovery. The
format of a wrapped media key and of a key store request is in no
open text (T1 calls its SEP notes incomplete). By the card's rule the
chain stops here: the formats wait for the trace of #2815.

## The tests

- `disk_tests` (made-up volumes, the reader and the checker of MC12a,
  written apart from the writer): a disk composed from a lone system
  volume has the system and the data volume in one group, named by the
  system volume's identifier, each with the flag of page 59, the
  Preboot and the VM volume in none, and the checker accepts it. The
  boot stage's `boot_volume` reads the group. A system volume that
  names a group keeps it.
- `template::macos::tests`, on the real image (helios,
  `VMLAB_MACOS_COMPOSE_WORK`): the system and the data volume of the
  composed disk name one group that is not zero.
- The writer's own tests of a group (`volume::check_groups`, the
  space tests) are of MC12b and unchanged.

## The runs

| Run | Disk | End |
|---|---|---|
| a1, a2 | composed at `5a62eb99b` (331 s, the checker: accepted, 0 violations) | S22 passed, S23 at 20.9 s |
| b1 | a2's with the data volume flagged one-key encrypted | F1, exit 74 |
| k1 | b1's with a container keybag (volume key, unlock records) and a volume keybag | F7, data abort at 9.1 s |
| k2 | b1's with an empty container keybag | F2 |
| k3 | b1's with the volume key entry alone | F2 |
| k4 | k3's with the media key entry in the container keybag | F3 |
| k5 | k3's with an encrypted media keybag | F4 |
| k6 | k3's with an unencrypted media keybag | F5, the GPU's wait at 29.0 s |
| k7 | k6's, the scratch tree edit NOGPU | F6, S24 at 82.8 s |

## Questions for the operator (MC12i)

- **Q1 (S23).** The kernel refuses an unencrypted data volume. The
  options:
  - O1. The composer writes an encrypted data volume: the one-key
    flag, the metadata crypto state, the media keybag and its wrapped
    media keys, and the SEP model (with keys of its own, MQ6 = O1)
    serves the key store and what the effaceable storage needs. The
    formats of the wrapped keys and of the key store requests are in
    no open text, so this waits for the trace of #2815. Size L.
  - O2. Find what makes the driver demand encryption (it does not on
    every Mac: a macOS on an external disk of an Apple silicon Mac
    has an unencrypted data volume, *from memory*), by boots with one
    property of the storage path changed at a time. That is a
    measurement card. Whether the form it finds is a description of
    our machine or a check turned off (ST5) is the operator's to
    judge when it is known.
  - Recommendation: O2 first, since it is cheap and needs no trace,
    and O1 when the trace is there.
- **Q2 (S24).** The SEP model answers boot IMG4 and names seven
  endpoints, and the kernel still gives up on the SEP's system after
  65 s. No boot lived that long before this card. What the kernel
  waits for is in no text read so far. A card of the SEP model should
  measure it (which endpoint the kernel listens on after the
  discovery).
- **Q3 (GPU YC4, #2806).** On `next` as it is, a boot that lives 29 s
  of host time panics in the GPU coprocessor's 20 s wait. MS5 cannot
  be reached on `next` until that stop is fixed or the GPU's nub is
  described as before YC3.
- **Q4 (D1).** The group's identifier is the system volume's. Confirm,
  or name another rule (it would move the Preboot directory, S13a).

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `7479c577c`.
  After: see the card's result.
- The composed disk, the boot set, the scratch copies and the logs
  stayed in `b2825` on helios. The disks were removed at the end, and
  the scratch tree edit was taken off the scratch worktree. No VM and
  no daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The tests
  use made-up volumes. The numbers of this section are flags and
  offsets of the published layouts and counts of the firmlink list.
- Slips, none in a commit. (1) Console lines of the APFS driver and of
  the mount tool, with their function names, were printed into the
  session more widely than a question needed, several times (about 30
  lines of run a1, 13 each of k2, k3 and k4, 9 of k5). (2) One filter
  printed 14 lines of the kernel's SEP drivers with their function
  names (run k6). (3) One line of the APFS driver's load carried its
  version and build date. (4) Two filters printed bundle names of
  loaded drivers from a panic's list, some with a version.

## Sources read (MC12i)

- diskdev_cmds (APSL, published): `mount.tproj/mount.c`.
- XNU 8796.141.3 (APSL, published): `bsd/kern/bsd_init.c`,
  `bsd/vfs/vfs_subr.c`, `bsd/vfs/vfs_syscalls.c`,
  `bsd/sys/mount_internal.h`, `bsd/sys/attr.h`, `bsd/sys/stat.h`,
  `bsd/sys/fsctl.h`.
- linux-apfs-rw `apfs_raw.h` (GPL, read for the fields only, nothing
  copied; MQ13).
- The Apple File System Reference (published): page 59 (volume
  groups), the chapter "Encryption" (the keybags, *from memory* of its
  layouts).
- FIPS 197 and IEEE 1619, for the scratch script's AES-XTS.
- `MC6-REPORT.md` (MC12c to MC12g) and `DESIGN.md` of this repo.
- Our model's logs and the guest's console, on helios.

# MC12j: S23 is passed with a container of software cryptography, S25 (the data template) and S26 (room in the B-tree nodes) are fixed, the daemons start. The chain stops at S27, a failed pointer authentication in the kernel, and S24 stays open

Card #2831, 2026-12-19. Base: `next` at `f47158d3b`. Work folder on
helios: `b2831`. By V6 and MD10 this section holds names, counts,
sizes, flags and offsets only. No Apple binary was read or patched. The
scratch disks, the scratch tree edits and the scratch logs of the
measurements were on helios and are in no commit.

## The result in short

- R1. **S23 is fixed and passed on the real disk** (runs c1, d1). The
  composed container says that it uses software cryptography
  (`NX_CRYPTO_SW`). The 13.5 driver then mounts the unencrypted data
  volume. MU15 is answered. The operator is asked to confirm the
  judgement that this is a description of our machine and no check
  turned off (Q1).
- R2. **S25 is fixed and passed** (run d1): the boot task of the time
  zone ended the start, because the data volume had no
  `/var/db/timezone`. The data volume now starts as the data template
  of the user's system volume.
- R3. **S26 is fixed and passed** (runs e1 to f1): the APFS driver
  could not insert a directory entry into a full node of the composed
  data volume. A B-tree node that the writer makes now keeps the room
  that a driver inserts into.
- R4. **The boot now passes the boot tasks, and launchd starts the
  daemons.** MS5 is not reached.
- R5. **The chain stops at S27**, in 7 of 8 runs between 40 s and 122 s
  of host time: the kernel fails a pointer authentication, and the
  panic that follows fails the same way until both stacks are used up.
  No panic text is printed. This is a stop of the CPU model under the
  kernel, not of the composer, the SEP model or a boot task. It is
  measured (below) and not fixed.
- R6. **S24 is measured and stays open.** In the one run that lived
  long enough (e5) the kernel gave up on the SEP's system 65.0 s after
  the boot conversation, as before. The kernel reads the discovery and
  sends nothing. What ends its wait is in no open text read (Q2, Q3).
- R7. The agent of the composed disk did not answer: no run reached a
  state in which the agent's daemon could be asked.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S23 | The driver refuses an unencrypted data volume | `mount-phase-2`, the APFS driver | 19.4 s (a1) | Fixed, `4565f8627`, passed in c1 and d1 |
| S25 | The boot task of the time zone exits 2, launchd ends the start | pid 17, `/var/db/timezone` missing | 28.0 s (c1) | Fixed, `0d455d3d1`, passed in d1 |
| S26 | The driver cannot insert a directory entry: no space in the node, error 28 | the data volume's file system tree, after the daemons start | before 78.4 s (d1) | Fixed, `e3566a857`, passed in e1 to f1 |
| S27 | A failed pointer authentication in the kernel, then a hang with no text | one vCPU, kernel code, 18 to 57 s after the SEP's boot | 39.9 s to 122.1 s (d1, e1 to e4, e6 to f1) | Open, measured |
| S24 | The kernel gives up on the SEP's system at stage 1 | 65.0 s after the boot conversation | 86.7 s (e5), 88.7 s (s0) | Open, measured |

Kernel times are not given: the console of these boots carries no
kernel time stamp on the lines of the stops.

## S23: what demands encryption (task 1 and 2)

- F1. The Apple File System Reference, page 135: hardware encryption is
  used for the internal storage of a device that supports it, with
  keys that the SEP holds, and software encryption for every other
  storage. Page 37: the container flag `NX_CRYPTO_SW` (bit 2 of
  `nx_flags`, offset 1264 of the container superblock) says that the
  container uses software cryptography. Pages 107 and 144: in such a
  container the crypto identifier of an unencrypted extent is the
  placeholder `CRYPTO_SW_ID`, and no crypto state record stands for it.
- F2. One property changed on a scratch copy of the composed disk of
  `next`, the flag alone (run c1): the driver mounts the data volume
  and the boot goes on to the next boot task. The baseline (a1) stops
  at S23 at 19.4 s.
- F3. The rule the form meets: the composer writes no volume with
  hardware encryption (BD5), since the model has no SEP key store. So
  the container is of the kind that page 135 calls software
  encryption, and the flag says so. The volumes stay unencrypted
  (`APFS_FS_UNENCRYPTED`), which the format allows in such a
  container. The flag is a statement of the storage's kind, read by
  the driver to choose the rule for its volumes. It names no check and
  turns none off. That judgement is the author's (Q1).
- F4. The k6 form of #2825 was not needed.
- The design: `ContainerSpec::crypto_sw`. The composer sets it for the
  main container. Every extent and every data stream it writes there
  carries `CRYPTO_SW_ID`. A container that keeps a volume as the image
  holds it refuses the flag by the rule's name, because the kept
  extents carry their own identifiers. The iSC container stays without
  the flag: the guest mounts its volumes so. FB15 of
  `content::FIRST_BOOT` says it.

## S25: the data template

- F5. With S23 passed, the boot task of the time zone exits 2, and
  launchd ends the start (c1, 28.0 s).
- F6. Public descriptions of the data volume since macOS 10.15 say
  that an installer fills a new data volume from the tree
  `System/Library/Templates/Data` of the system volume. No text of
  Apple was found for it. On the real system volume the tree has, by
  counts: 13 entries at its root, 5114 directories, 10836 files (none
  compressed, none hard-linked), 43 symbolic links, 698113946 bytes of
  data, a depth of 16, and two names of extended attributes.
- The design: `content::read_template` reads the tree, with modes,
  owners, file flags, extended attributes and symbolic links, and the
  data volume starts as that tree. The firmlink targets and the
  agent's files come on top. A template entry in the way of the agent
  is refused by its path. The writer gained symbolic links
  (`FileSpec::symlink`, the attribute `com.apple.fs.symlink` of page
  84) and file flags. FB16 says it, FB2, FB3 and FB6 are reworded.
- Passed in d1: every boot task ends, and daemons start.

## S26: room in the nodes

- F7. Run d1: after the daemons start, the driver logs that it finds
  no space in a node of the data volume where there should be some
  (error 28), that the split failed, and that it could not insert a
  directory entry.
- F8. The reference, pages 125 to 134: the table of contents of a node
  grows by `BTREE_TOC_ENTRY_INCREMENT` (8) entries, a node of fixed
  size records has its whole table from the start, and a driver that
  inserts on the way down expects a node to have room for one more
  record of the largest size. The writer packed every node full, with a
  table of the exact length.
- The design (`btree.rs`): a tree with a hash of its nodes (a sealed
  volume) stays packed, since nobody inserts there. A node of variable
  records gets a table rounded up to 8 entries and keeps the room of
  one largest key and value free. A node of fixed records has its
  whole table and is filled to three quarters.
- Passed: the composed disk of `e3566a857` (466 s, the checker accepts
  it with 0 violations) shows none of the three lines in eight boots.
- Seen and not addressed: the driver warns on both containers that the
  checkpoint data block count is larger than it expects (4 against 2),
  1 to 9 times a boot. It goes on.

## S27: a failed pointer authentication in the kernel (open)

Measured with a scratch log in the CPU core's exception entry (never
committed), which names the class, the stack and the low bits of the
address of the last exceptions of one vCPU. Runs e6 to f1, the same
sequence in each:

- F9. A user thread makes system calls, the vCPU takes interrupts in
  kernel code, and then kernel code takes a breakpoint exception whose
  immediate is 0xc472. XNU 8796.141.3 `osfmk/arm64/sleh.c` names the
  immediates from 0xc470 as failed pointer authentications, one a key:
  this one is the key DA.
- F10. Next the kernel takes the debugger trap of a panic
  (`osfmk/kern/debug.c`, `TRAP_DEBUGGER`). Then it takes instruction
  aborts, at level 0 of the translation, on addresses whose low bits
  are those of kernel functions and whose high bits are not an
  address: branch targets whose authentication failed. Each abort's
  handler takes the next one, 5 to 6 deep, until the thread's kernel
  stack is used up (a write abort under the stack).
- F11. The vector then goes on on the exception stack
  (`osfmk/arm64/locore.s`, the check of the kernel stack), and the same
  kind of read abort repeats there 10 times, 0x630 bytes of stack
  apart, until that stack is used up too. The vector's check of the
  exception stack then hangs, as the open source says it does. Seven
  vCPUs stand at one address, the eighth in that loop.
- F12. So from one moment on a vCPU runs kernel code in which
  authentications of data and of code pointers fail, of pointers that
  were good before. That is what keys that do not match look like. The
  moment differs by run (18 to 57 s after the SEP's boot), and one run
  of eight did not meet it in 87 s. The panic of S24 in that run, on
  another vCPU, printed as it should.
- F13. Not found: which change of the keys' state comes before the
  first failure (a thread switch, a return from idle, a return from
  user code). The next measurement is a log of the writes of the key
  registers and of the registers that choose the kernel's keys, per
  vCPU, with the last ones said at the first breakpoint of F9.
- The DCP stop D12 of #2828 and the GPU wait of #2829 are not the
  cause: S27 comes with both held off by scratch tree edits (e4, e6 to
  f1) and with the DCP as `next` has it (e1 to e3).

## S24: what the kernel does after the discovery (task 3, open)

- F14. After the answer to boot IMG4 the kernel reads that answer and
  the seven discovery messages, and it sends nothing more to the SEP
  in 65 s. Then it panics: the SEP's system failed to boot at stage 1.
  At the panic it reads offset 0x8000 of the block once.
- F15. With added discovery messages of type 1 on a scratch model, the
  kernel takes their data as four buffer sizes in pages and checks
  them by assertions that name the limits. With one value for every
  endpoint each of the four values of T1's list fails an assertion of
  some endpoint. With 0x1010101 for `hibe` and 0x2020202 for the six
  others no assertion fails. The kernel still sends nothing, also with
  the control endpoint named and with an echo of a control message,
  and S24 comes 65.0 s after the discovery (s8b, s9).
- F16. T1 (the Asahi text on the SEP) gives the four values and says
  that they are buffer sizes. It gives no type for that message. The
  type 1 is named by a driver that is not on this phase's list of
  sources (Q3). T1, T2 and T4 do not say what a SEP sends, unasked,
  when its system is up, and the Black Hat 2016 slides name the
  control endpoint's operations and no such message.
- Nothing of F15 is committed: the type is from a source that the
  operator has not allowed, the choice of a size per endpoint is from
  the kernel's own assertions and from no text, and it does not move
  the stop.

## The tests

- `data_tests.rs`: a container of software cryptography names the
  placeholder crypto state. Symbolic links and file flags read back on
  every volume.
- `disk_tests.rs`: the composed disk has the flag, unencrypted volumes
  and the placeholder in every extent. The data volume starts as the
  data template of the system volume. A template entry in the way of
  the agent is refused by its path.
- `tests.rs`: a node keeps the room a driver inserts into (the table's
  length, the free room, the fill of fixed nodes, packed sealed trees).
- `src/template/macos.rs`, on the real restore image (helios only):
  the flag, the template's entries on the data volume, and
  `private/var/db/timezone`.
- On helios the APFS tests of `vmlab-hv-firmware`: 175 passed, 0
  failed, at `e3566a857`.

## The runs

| Run | Disk | Change | End |
|---|---|---|---|
| a1 | `next` | none | S23, 19.4 s |
| c1 | `next`, scratch | the flag alone | S25, 28.0 s |
| d1 | `0d455d3d1` | none | S26 lines, then S27, 78.4 s |
| s0 to s9 | `next`, scratch | scratch SEP model, key bag forms of #2825 | S24 and its assertions (F15). s6: a spinlock timeout at 10.8 s, seen once |
| e1, e2, e3 | `e3566a857` | GPU held off | S27 at 86.4 s, 43.7 s, 76.3 s. e3 ran 200 s: no line after the hang |
| e4 | same | GPU and DCP held off | S27, 46.3 s |
| e5 | same | same, scratch log | S24, 86.7 s |
| e6 to e9, f1 | same | same, scratch log | S27 at 70.8 s, 43.3 s, 122.1 s, 41.3 s, 39.9 s |

## Questions for the operator (MC12j)

- **Q1 (S23).** Confirm that `NX_CRYPTO_SW` on the composed container
  is a description of our machine (F3) and not a setting of kind ST5.
  If it is not allowed, the fix `4565f8627` is to be reverted and S23
  waits for an encrypted data volume (O1 of MC12i).
- **Q2 (S24).** No open text read says what ends the kernel's wait for
  the SEP's system. Options: O1, a card that measures it further on
  the scratch model (which register or message the kernel polls in the
  65 s, by a trace of the kernel's reads of the mailbox and the shared
  memory). O2, wait for the trace of #2815 from a real machine.
  Recommendation: O1 first, bounded to one day.
- **Q3 (a new source).** The repository `omacom/linux-aurora`
  (`drivers/soc/apple`, GPL-2.0-only OR MIT by its headers, dated
  2026) holds a SEP driver for Linux that names the discovery's two
  message types, the control endpoint's operations and buffer layouts
  per endpoint. It is not on the list of sources, and how its author
  learned the protocol is not known to me. It was read for this card
  and nothing of it is in a commit. Decide whether it may be used.
- **Q4 (S27).** S27 is in the CPU model (pointer authentication keys
  of a vCPU). It needs a card of its own, with the measurement of F13
  as its first step. MS5 waits for it and for S24.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `f47158d3b`.
  After: see the card's result.
- The composed disks, the boot sets, the scratch copies and the logs
  stayed in `b2831` on helios. The disks were removed at the end, and
  the scratch edits were taken off the scratch worktree. No VM and no
  daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The tests
  use made-up volumes. The numbers of this section are flags and
  offsets of the published layouts, counts of the data template,
  exception classes and stack distances.
- Slips, none in a commit. (1) Console lines were printed into the
  session more widely than a question needed: about 23 lines of run c1
  (the time zone task and the APFS mount, with function names), about
  28 of d1 (the APFS driver, one with a made file name, and unrelated
  driver lines), about 22 of e1 and 14 of e4 (launchd, sensor and APFS
  lines, some with the guest's date and a volume identifier in a
  path), and the first line of the panic of several runs. (2) One
  filter printed 14 lines of the kernel's SEP manager with function
  names and a fragment of a build path (run s8b).

## Sources read (MC12j)

- The Apple File System Reference (published): pages 37, 62, 84, 107,
  125 to 135 and 144.
- XNU 8796.141.3 (APSL, published): `osfmk/arm64/locore.s`,
  `osfmk/arm64/sleh.c`, `osfmk/kern/debug.c`, `osfmk/arm/trap.h`.
- m1n1 (MIT): `proxyclient/m1n1/hv/__init__.py`, for the debugger
  trap's instruction.
- T1, the Asahi text on the SEP (`docs/hw/soc/sep.md`).
- "Demystifying the Secure Enclave Processor" (Black Hat 2016, public
  slides), for the control endpoint.
- `omacom/linux-aurora`, `drivers/soc/apple` (see Q3): read, not used.
- apfsprogs and linux-apfs-rw (GPL, read for the fields only, nothing
  copied; MQ13).
- Public forum texts on the data template of the system volume.
- `MC6-REPORT.md` (MC12c to MC12i) and `DESIGN.md` of this repo.
- Our model's logs and the guest's console, on helios.

# MC12l: S24 is fixed. What ends the kernel's wait is one message of the SEP on the control endpoint, which the model now sends. The chain stops at S27, in the CPU model

Card #2837, 2026-12-19 and 20. Base: `next` at `d40a0a197`. Work folder
on helios: `b2837`. By V6 and MD10 this section holds names, counts,
sizes, offsets and message types only. No Apple binary was read or
patched, and no setting turns a check of the guest off (ST5). The
scratch edits named here (a SEP model that reads its shared memory and
sends timed messages, a count of failed authentications in the CPU
core) were on helios for the measurements and are in no commit.

## The result in short

- R1. **S24 is fixed.** After the answer to boot IMG4 and the discovery
  the 13.5 kernel sleeps until the SEP sends, unasked, one message on
  the control endpoint 0x00 with the type 0xd. The model sends it
  (`sep::alive`, `CONTROL_ALIVE`, mark TR). With it the kernel's SEP
  manager logs that the SEP's system is alive, in 12 of 12 boots, and
  the panic of S24 does not come in the four boots that lived 72 to
  184 s past the SEP's boot.
- R2. **What the kernel polls in the 65 s: nothing.** It reads no
  register of the mailbox, the shared memory does not change, and it
  sends no message. It waits for the interrupt of a message (F1 to F4).
- R3. **The type is in no open text read** (T1, T2, T4). It was found
  by sending the kernel each type from 0 to 0x13 on that endpoint from
  the SEP's side (F7). A public console log of a real T8103 has the
  same order of events (F9). What the trace of #2815 must show is in
  "For the trace of #2815".
- R4. **After the alive message the kernel asks the SEP nothing more**
  in up to 184 s. No key store request was met.
- R5. **The chain stops at S27** (#2835), which is in the CPU model and
  not of this card. Every boot ends there, 21 to 184 s after the SEP's
  boot. Four traced boots end at the same place of the kernel (F11).
  MS5 is not reached: the agent's port had 0 bytes from the guest.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S24 | The kernel gives up on the SEP's system at stage 1 | 65.0 s after the boot conversation (MC12j) | 86.7 s (e5 of MC12j) | **Fixed**, `65d459b12`: passed in y1, z1, z2, z3 |
| S27 | A breakpoint with the immediate 0xc472 in kernel code, then the debugger trap with no text | `__TEXT_EXEC+0x17d104`, one vCPU | 41.6 to 69.7 s without the trace, 152.1 to 270.5 s with it | Open, of #2835 |

Kernel times are not given: the console carries no kernel time stamp
on these lines.

## Measured for S24 (task 1)

The scratch SEP model reads the shared memory through `dart-sep` twice
a second and logs its structure and each change, and it sends messages
from the SEP's side at given times.

- F1. **The mailbox.** After the answer to boot IMG4 the kernel reads
  the eight messages that wait (the answer and seven names) and then
  no register of the block until its panic (MC12j F14). In the runs of
  this card it sent nothing in up to 184 s after the alive message.
- F2. **The two pages of the boot.** Boot IMG4 and the shared memory
  message each carry a page number, both bus addresses of the SEP's
  DART below 8 MiB, in units of 4096 bytes. The kernel sets stream 0 of
  `dart-sep` to translate, gives it a table, sets stream 15 to bypass,
  and never writes the register that enables streams. The model's DART
  therefore translates nothing for the SEP. With stream 0 enabled from
  power-on (scratch), both pages translate. The AES accelerator's
  stream behaves the same way (stop Y2 of MC6y).
- F3. **The shared memory.** Six pages of 16 KiB are mapped (0x18000
  bytes, the size that the public log of F9 names too). It holds a
  table in the form that T2 gives: entries of 16 bytes with a name, a
  size and an offset, and an end mark. Three items: `CINP`, 0x8000
  bytes at 0x4000 (T2: the panic buffer). `GALF`, 0x4000 bytes at
  0xc000. `TOCS`, 0x4000 bytes at 0x10000. T2 names two other items
  for its own boot of a SEP (`OPLA`, `IPIS`), which the 13.5 kernel
  does not write. Each item starts with its length in 4 bytes: 1 for
  the first, 0x20 for the two others.
- F4. **No change in the wait.** No byte of the six pages changed in
  the 20 to 30 s that the first runs lived after the discovery. T1's
  note that a low byte of the buffer goes from 0x02 to 0x1f during the
  endpoint setup was not seen: the first word is the name of the first
  item.
- F5. **The interrupts.** The model raises the line "I2A not empty"
  with each message. The kernel takes a message sent from the SEP's
  side within the same half second at any time of the wait (F7), so
  the line is served and the kernel does not poll.
- F6. **The tree.** The kernel reads no register of the SEP in the
  wait, and its console has no line of a SEP driver between the answer
  to boot IMG4 and the panic. A trace of the property reads in the
  wait was not taken: nothing runs for the SEP in that time.

## The sweeps (task 1 and 2)

Each row is one boot, with messages sent from the SEP's side after the
discovery, one a second or one every two seconds.

- F7. **The control endpoint.** Types 0 to 0x13 on endpoint 0x00 with
  tag, parameter and data 0 (run u4): the kernel logs 15 of them as a
  message that it did not ask for. After the type 0xd its SEP manager
  logs that the SEP's system is alive. After the type 0x11 the kernel
  sends a control message of the type 0x12 (the only message it sent
  in the run). Alone, one boot each: 0xc is logged as not asked for
  (u7), 0xd gives the alive line 3.5 s after the discovery (u9), and
  0x11 before the alive message makes the kernel say that it will not
  send to a SEP in the state 5 (u8).
- F8. **The discovery.** Types 2 to 16 on 0xfd (u1): the kernel's
  discovery handler logs each as an unknown opcode. So the discovery
  has the opcodes 0 and 1 only. Names for the control endpoint, the
  credential manager and HDCP (`cntl`, `scrd`, `hdcp`, from the log of
  F9) and sizes of type 1 for ten endpoints (u2) do not end the wait.
  The HDCP endpoint asserts on the size word 0x2020202. Types 0 to 4
  and 0x10 to 0x1c on 0xfe (u5) and the data 2 in the second answer to
  boot TZ0 (u3) change nothing.
- F9. **A public console log of a real T8103** (a Mac mini, a gist of
  2021 named `tried_to_bring_up_sep.txt`, and a second one of the same
  author): after the line of the accepted IMG4 the SEP manager
  registers eight endpoints (`xars`, `hibe`, `stac`, `cntl`, `xarm`,
  `pnon`, `hdcp`, `scrd`), then logs that the SEP's system is alive,
  then enables endpoints. It also logs the status 2 twice where our
  boot logs 0 and then 2: on the real machine the second answer to
  boot TZ0 seems to carry the status. The log gives the order of the
  events and no message. It is a console log, not a source.
- F10. T1 gives the control endpoint the reply type 1 and no other. T2
  and T4 do not use the endpoint. XNU has no SEP driver.

## The design (S24)

- `sep::CONTROL_ENDPOINT`, `sep::CONTROL_ALIVE` (0xd) and `sep::alive()`.
  The step into the SEP's system now gives the answer to boot IMG4,
  the discovery, and then the alive message, as the last message of
  the boot. The model sends it once. A message of the kernel on the
  control endpoint still gets a log line and no reply.
- Mark TR: the type by the sweep, the place after the discovery by the
  order of F9. Tag, parameter and data are 0 because the sweep sent
  them so and the kernel took the message.
- Not built, each for a reason:
  - The stream of `dart-sep` (F2): the model reads neither page (KX2),
    so nothing uses it yet. A card that serves the shared memory needs
    it.
  - The names `cntl`, `scrd` and `hdcp` and the sizes of type 1 (F8):
    they do not move a stop, and the sizes are in no open text for an
    endpoint. The type 1 is from the source of Q3 of MC12j, which the
    operator allowed (O1, MQ8a of `DESIGN.md`) after this card measured
    it. That source was not used.
  - The answer to the type 0x11 and the status in the second answer
    to boot TZ0 (F7, F9): no stop asks for them.

## S27, as this card met it (not fixed, of #2835)

- F11. With the alive message every boot ends in the debugger trap
  with no panic text. A trace of the first breakpoint exception (four
  runs: y1, z1, z2, z3) gives the same line each time: class 0x3c, the
  immediate 0xc472, in kernel code at `__TEXT_EXEC+0x17d104`, from EL2
  to EL2.
- F12. A scratch count in `helpers::pauth::Controls::auth` saw 0 failed
  authentications in nine runs (w1 to w3, x1, y1, y2, z1 to z3). So the
  breakpoint is the kernel's own check, and the helper of the data keys
  did not refuse a pointer before it. A scratch that passes a failed
  authentication therefore does not hold S27 off, and no other scratch
  was found that does.
- F13. The time of S27 follows the guest's progress and not the host
  clock: 21 to 44 s after the SEP's boot without the trace (11 runs),
  72 to 184 s with it, where the boot is about four times slower.
- The CPU model was not changed.

## For the trace of #2815

What a trace of a real SEP must show to replace the marks TR of this
card and to carry the chain past the SEP's boot:

- T1. The message on endpoint 0x00 that comes before the kernel's alive
  line: its type (0xd here), tag, parameter and data, and whether one
  message or more come.
- T2. The discovery in its order: which endpoints get a name, which
  get a message of type 1, and the data of each (the sizes).
- T3. The control messages of the types 0x11 and 0x12: who sends which
  first, and with what data.
- T4. The data of the second answer to boot TZ0 (F9).
- T5. What changes in the shared memory after the boot, by item and
  offset (F4).
- T6. The first request to the key store and to the xART endpoints, by
  endpoint, type and length.

## The tests

- `sep::tests` (24, one new):
  `after_the_discovery_the_control_endpoint_says_that_the_system_is_up`
  (made-up pages): no stage before the SEP's system says so, the
  message comes once, as the last of the boot and after every name,
  the log names it, and a control message of the kernel gets no reply.
  The two conversation tests, the snapshot test and the reset test
  count the message.
- On helios, `cargo test -p vmlab-hv-devices --lib apple::sep`: 24
  passed, 0 failed.

## The runs

"SEP" is the host time at which the SEP's system came up. All runs use
the disk composed at `d40a0a197` (the checker accepts it).

| Run | Change | End |
|---|---|---|
| t1, t2 | scratch log | S27 at 44.3 s and 51.0 s. The DART's registers (F2) |
| t3 | stream 0 enabled | S27 at 41.6 s. The shared memory (F3) |
| u1 | types 2 to 16 on 0xfd | unknown opcode, 15 times |
| u2 | three names, ten sizes | no alive line. An assertion of the HDCP endpoint at 47.8 s |
| u3, u5 | status 2 in the second TZ0 answer. Types on 0xfe | no alive line |
| u4 | types 0 to 0x13 on 0x00 | the alive line after 0xd, a message of type 0x12 after 0x11 |
| u7, u8, u9 | 0xc, 0x11, 0xd alone | not asked for. Refused in the state 5. The alive line |
| v1, v2, v3 | the model with the alive message, side by side | the alive line. S27 at 67.4, 67.0, 69.7 s (SEP at 25.3 to 25.5 s) |
| w1, w2, w3 | the count of failed authentications, w2 and w3 passing them | 0 counted. S27 at 60.0, 63.8, 63.6 s |
| x1 | the trace on, 110 s asked | no stop in 110 s |
| y2 | no trace, 300 s asked | S27 at 49.0 s |
| y1 | the trace on, 300 s asked | SEP at 80.2 s. S27 at 152.1 s, 71.9 s later |
| z1, z2, z3 | the trace on, the agent's port wired, side by side | SEP at 88.1, 88.2, 86.2 s. S27 at 234.3, 233.5, 270.5 s, 145 to 184 s later. 0 bytes on the agent's port |

## Questions for the operator (MC12l)

- **Q1 (the type 0xd).** The alive message is in the model by a sweep
  against the kernel, as the status values of S20 and the type 0x14
  of S21 are (Q4 of MC12g). Confirm, or name it for removal until the
  trace of #2815.
- **Q2 (the public console logs, F9).** Two public console logs of a
  real T8103 were read for the order of the SEP manager's lines. They
  are logs of a booted machine, not sources, and nothing of them is in
  a commit but the order. Decide whether such logs may be used as a
  source of facts in later cards.
- **Q3 (MS5).** MS5 now waits for S27 alone, as far as this card can
  see. When #2835 lands, one boot of the tip tells whether the agent
  answers. No card of the SEP is needed before that boot.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `d40a0a197`.
  After: see the card's result.
- The composed disk, the boot set, the scratch worktree and the logs
  stayed in `b2837` on helios. The disk and the build folders were
  removed at the end. No VM and no daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The test
  uses made-up pages. The numbers of this section are message types,
  endpoint numbers, sizes and offsets of the shared memory's table,
  register offsets of the DART, and one offset of the kernel's text.
- Slips, none in a commit. (1) While the scripts of `b2831` were
  copied, one saved line of that card was printed: the first words of
  a panic of the kernel with a source file name and line. (2) The
  first eight words of each page of the shared memory were printed in
  hex. Those of the item `TOCS` are 28 bytes of a text that the kernel
  wrote there. (3) Console lines of the SEP drivers were printed with
  function names, addresses masked: 11 lines of the boot conversation
  (t3), the lines of the sweeps (15 of the discovery handler, 16 of
  the control endpoint, one of the refused send, the alive line), one
  panic line of the HDCP endpoint with a source file name and line
  (u2), and 12 lines of a temperature sensor at the end of v1.

## Sources read (MC12l)

- T1, the Asahi text on the SEP (`docs/hw/soc/sep.md`).
- T2, m1n1 v1.9.9: `proxyclient/m1n1/hw/sep.py` (the shared memory's
  table, the boot conversation).
- T4, the Asahi kernel: `drivers/soc/apple/sep.rs`.
- Two public console logs of a real T8103 (gists, see Q2): the order
  of the SEP manager's lines after the accepted IMG4.
- A web search for the panic's text: one public thread of an emulator
  project names the same panic. It was not opened (MQ8).
- `hv/docs/guest-trace.md`, `MC6-REPORT.md` (MC12g, MC12j) and
  `DESIGN.md` of this repo.
- Our model's logs and the guest's console, on helios.

# MC12m: a boot without D2. The compressed files of the system volume stay compressed, sealed by their decoded data, and every boot reaches the stop that the boots with D2 reach. D2 is removed (card #2843)

Card #2843, 2026-12-20. Base: `next` at `51ba23e75`. Work folder on
helios: `b2843`. Source: Q2 of MC12d, decided then as "keep D2 until the
chain is far enough, then test a boot without it". By V6 and MD10 this
section holds names, counts, sizes, offsets and times only. No Apple
binary was read or patched, and no setting turns a check of the guest
off (ST5). The CPU model (#2836) and the m1n1 work (#2840) were not
touched.

## The result in short

- R1. **The seal rule for a compressed file is not the one D2 assumed
  was missing.** A boot with the compressed files kept as the image has
  them and their resource fork streams hashed over the stored bytes ends
  at 11.9 s host time: the APFS driver logs a data hash mismatch for the
  first 16,384 bytes of a compressed data stream, decmpfs logs that the
  verification failed with error 94, and the kernel panics (run n1, F1).
- R2. **The cause** is in open XNU (T3, by MD2): `decmpfs_read_compressed`
  (`bsd/kern/decmpfs.c` of `xnu-8796.141.3`) decodes the pages and hands
  them, at the decoded offset, to `VNOP_VERIFY`. So the driver checks the
  hashes of a compressed file against its decoded data. The stream that
  the driver names is the inode's number plus one, the identifier of the
  resource fork's stream.
- R3. **Fixed (BD10 of `DESIGN.md`).** The composer keeps each compressed
  file of the system volume as the image holds it: the inode with its
  flags, the attribute `com.apple.decmpfs`, the resource fork's stream at
  its blocks. The file data hashes of that stream are those of the
  decoded data, in pieces of 16 KiB from the decoded offset 0, the last
  padded with zeros. The checker of MC12a judges the stream the same way.
- R4. **The boots.** Nine boots of the composed disk of the tip without
  D2 and nine with D2: all eighteen end at the S27 trap of #2835, with 0
  hash mismatches, 0 failed verifications and 0 decmpfs lines. 9 of 9
  with D2 and 8 of 9 without it reach the SEP's alive line first (F4).
- R5. **D2 is removed.** No test needs it. The system volume takes
  5,160,333,312 bytes less on the disk (allocated bytes of the image).

## What D2 was, and what was measured (task 1)

D2 (MC12d) wrote each compressed file of the system volume as plain data.
It rested on the measured fact that the Apple-sealed BaseSystem volume of
the restore image holds no compressed file. MC12e found an Apple-sealed
volume that does (the OS cryptex). The failure that led to D2 (S11) had
the cause of S12, and no boot without D2 ran after the fix of S12.

| Disk | Compose | Disk | Checker of MC12a | Compressed files on the system volume |
|---|---|---|---|---|
| with D2 (`07aed7740`, D2 switched on) | 325 s alone, 596 s beside the other compose | 42,949,672,960 bytes, 25,996,173,312 allocated | accepted, 0 violations, 1 note | none |
| without D2, hashes of the stored bytes (`07aed7740`) | 456 s, beside the other compose | 20,815,319,040 allocated | accepted, 0 violations, 1 note | as below |
| without D2, hashes of the decoded data (`4f7b02858`, the tip) | 303 s, alone | 20,835,840,000 allocated | accepted, 0 violations, 1 note, 28 s | kind 8: 91,362 files, each with a resource fork stream, 4,439,022,128 bytes in all. Kind 9: 17,112 files, no stream |

- Alone on helios the compose takes 325 s with D2 and 303 s without it.
  The compose without D2 still decodes every compressed file once, to
  hash it. It no longer decodes them a second time when the disk is
  written, and it writes 5.16 GB less.
- The counts are of the composed system volume, by decmpfs kind
  (`reseal::compressed_kinds`, printed by the real-image test).

## The boots (task 2)

Each row is one boot of a copy of the composed disk on the tip's
vmlab-hv, eight vCPUs, stopped 4 s after our log names the Undefined
Instruction trap (S27, MC12l), or after 200 to 240 s. "Stop" is the host
time of the trap. Counts are of console lines that hold the word.

| Run | Disk | Stop | Console lines | SEP alive | launchd lines | Boot task lines | Hash mismatch | decmpfs |
|---|---|---|---|---|---|---|---|---|
| n1 | without D2, stored-byte hashes | panic at 11.9 s | 1,491 | 0 | 3 | 0 | 1 | 2 |
| m1 | without D2, decoded-data hashes (scratch) | 90.6 s | 2,014 | 1 | 122 | 67 | 0 | 0 |
| d1 to d9 | with D2 | 39.7 to 108.6 s | 1,797 to 2,015 | 1 each | 122 each | 67 each | 0 | 0 |
| b1 to b6, b8, b9 | the tip, without D2 | 38.8 to 75.1 s | 1,775 to 1,948 | 1 each | 122 each | 67 each | 0 | 0 |
| b7 | the tip, without D2 | 22.6 s | 1,498 | 0 | 12 | 0 | 0 | 0 |

The host times vary with the load of helios: d4, d5 and m1 ran beside a
compose. Up to the trap the console of every boot that reached the
alive line has the same counts of the words that were looked for (apfs,
seal, hash, decompress, library, no such file, EIO, errno), within two
lines, which are the lines of F3.

- F1. **Run n1.** The driver's mismatch line names 16,384 bytes at
  offset 0 of a compressed data stream, then decmpfs's verification
  error 94, then the kernel panics in the start of the first process.
- F2. **Run m1** (the design of R3 as a scratch edit, the checker not yet
  changed) reaches the alive line and S27 with the counts of the D2
  boots. The commit `55613ae08` is that design, with the checker.
- F3. **The HFS probe.** In n1, b1 and b5 the kernel tries the HFS file
  system's mount of the root device before the APFS one (three HFS lines
  and one line of the HFS kext before them), then mounts APFS and goes on
  as in the other boots. It is in 3 of 11 boots without D2, 0 of 9 boots
  with D2 here, and 0 of the 46 boots of `b2831` and `b2837` (all with
  D2) that reached the mount of the root. XNU's `vfs_mountroot` tries
  the file systems in the order in which they were added (`vfs_subr.c`),
  so the order depends on which kext started first. This was not traced
  further. It changes no later count.
- F4. **Run b7** took the trap of S27 (the same instruction in our log)
  before the SEP's alive line, 22.6 s after the start, where every other
  boot took it after the line. Its console up to the trap matches the
  other boots, and after it the kernel's debugger cannot halt the other
  CPUs. MC12l (F13) found that the time of S27 follows the guest's
  progress. Without D2 the guest's kernel decodes the compressed files
  itself on our CPU model, which runs code that a boot with D2 does not
  run. Whether that moves S27 is not known before #2835 is fixed. One
  boot of nine, so not counted as a stop of this card.

## Tests

- `a_compressed_file_of_the_users_volume_stays_compressed_and_sealed`
  (`write/disk_tests.rs`, made-up files): the composed disk keeps a file
  of kind 8 with its fork in a stream of three chunks and two of kind 9,
  each with the compressed flag: the inode's flags and its attributes
  are the source's, it has no data stream, the fork's stream reads back
  as stored, its file data hashes are those of the decoded data, made by
  the test, the checker accepts the disk read through the composer and
  from the written file, and the count by kind is right.
- `a_compressed_files_fork_is_sealed_by_its_decoded_data`
  (`write/seal_tests.rs`): a sealed volume of the caller's records with a
  compressed file whose fork is a stream of two blocks. The checker
  accepts the hashes of the decoded data and refuses the hashes of the
  stored bytes by the rule `file-data-hash`.
- The test of D2, `a_compressed_file_of_the_users_volume_is_written_as_plain_data`,
  is removed with D2.
- On helios, `cargo test -p vmlab-hv-firmware --lib apple::apfs`: 176
  passed, 0 failed. The real-image test
  `the_users_restore_image_composes_a_disk_the_checker_accepts`, release,
  at `4f7b02858`: passed.

## Questions for the operator (MC12m)

- **Q1 (F3).** The HFS probe before the APFS mount comes in 3 of 11 boots
  without D2 and in none of 55 with D2. It does not change where a boot
  ends. Decide whether a card should trace the order in which the file
  systems register.
- **Q2 (F4).** When #2835 fixes S27, the first boots of the tip read many
  compressed files through the kernel's decoder. A difference between a
  disk with and without D2 past S27 would show there first.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `07aed7740`. After:
  see the card's result.
- The composed disks, the boot sets and the logs stayed in `b2843` on
  helios. The disks and the build folders were removed at the end. No VM
  and no daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The tests use
  made-up files. The numbers of this section are counts, sizes, times,
  decmpfs kinds and one error number.
- Slips, none in a commit. (1) The first look at run n1's decmpfs lines
  printed the driver's mismatch line with the expected hash cut at 200
  characters, and a second look printed the first 10 hex digits of the
  computed hash. Both are hashes of 16 KiB of an Apple file. (2) Our
  own log's line of the trap was printed for b6 and b7: it holds the
  32-bit word of the trapping instruction.

## Sources read (MC12m)

- T3, open XNU `xnu-8796.141.3`: `bsd/kern/decmpfs.c`
  (`decmpfs_read_compressed`, `VNOP_VERIFY`), `bsd/vfs/vfs_subr.c`
  (`vfs_mountroot`), and `vfs_bio.c` with `buf.h` searched for a
  function name, which they do not hold.
- `MC6-REPORT.md` (MC12d, MC12e, MC12l) and `DESIGN.md` of this repo.
- Our model's logs and the guest's console, on helios.

# MC12k: S27 is fixed: the kernel clears three key enables of SCTLR for a user address space and runs on, and the model turned the kernel's keys off with them. S28, a lock timeout of the kernel, is fixed too: an exception return lost the event of `WFE`. With S24 fixed in `next` (MC12l) the chain stops at S29, a 60 s busy timeout of the IOKit registry, which is not shown to be of the CPU model

Card #2836, 2026-12-19 and 20. Base: `next` at `d40a0a197`, then
`153eff941` (with MC12l) merged in as `86edc1dfa`. Work folder on
helios: `b2836`. By V6 and MD10 this section holds names, counts, bit
numbers, exception classes and times only. No Apple binary was read or
patched. The scratch logs of the measurements were in a scratch
worktree on helios and are in no commit.

## The result in short

- R1. **S27 is no mismatch of keys.** No key leaks from one vCPU to
  another, none is lost and none is stale. The key registers of the A
  keys are written once on each vCPU and never again (F1). What changes
  is SCTLR: the kernel clears EnIA, EnDA and EnDB for a user address
  space that does not use them and goes on running kernel code (F3).
  The model turned the three keys off at every level, so the kernel's
  next check with the key DA left the code in the pointer (F4).
- R2. **S27 is fixed** (`57f4a2fe6`): on `apple-m1`, while `APCTL_EL1`
  has its bit 0 set (the Apple mode), SCTLR's EnIA, EnDA and EnDB
  enable their keys at EL0 alone. Above EL0 the three keys are on. The
  rule is read in a published XNU text of an older version (F5), and
  the operator is asked to confirm that source (Q1).
- R3. **S27 is gone**: 10 boots of the composed disk of `next` with the
  fix (g1 to g10), and 62 more after them (on `86edc1dfa` too: r1 to
r10, s1 to s4, t1 to t10), show it in none. In
  the boots with the scratch log the kernel clears the three bits 133
  to 1210 times a boot and sets them again, with no failed check.
- R4. **S28, the next stop of the CPU model, is fixed** (`a122cf116`).
  With S27 gone, 4 boots of 42 ended in a lock timeout of the kernel
  between 32 s and 75 s. The line of one says that the lock has no
  owner while the ticket before the waiter's is served (F9): a vCPU
  that was given the lock sleeps in `WFE`. The model ended the
  exclusive mark of a vCPU at an exception return without setting the
  event register, so a store of another vCPU that came while an
  interrupt handler ran was lost, and the `WFE` after the handler
  slept until some interrupt (F10). With the fix no lock timeout
  came in 44 boots (n1 to n20, r1 to r10, s1 to s4, t1 to t10), up
  to 173 s of host time.
- R5. **On the base of the card the chain ended at S24**, the
  kernel's wait for the SEP's system: 14 of n1 to n20 end there, 83 s
  to 105 s of host time. MC12l (#2837) fixed S24 in `next`, and with
  it merged (`86edc1dfa`) no boot ends there.
- R6. **The chain stops at S29** (F12): in 10 of 10 boots that run to
  a panic line (t1 to t10), and in 5 boots before them, the kernel
  panics at 118 s to 180 s of host time on a busy timeout of 60 s of
  the IOKit registry. In 7 of the 15 its line names user clients of
  the root domain and of the audio device. No failed check, no breakpoint above EL0 and no
  lock timeout comes before it. What stays busy is not measured, and
  nothing points at the CPU model, so by the card's limits the chain
  stops here (Q3).
- R7. **A harness fault, not a stop:** the debugger trap word of the
  kernel is also taken where the kernel goes on (F13). Runs that
  paused at its first sight (r1 to r4, r7, r9, r10, and n4, n10, n11,
  n13) looked like a hang with no panic text.
- R8. **Seen, not of the CPU model, not fixed (Q2):** every vCPU of a
  boot stands still in one slice at the same moment, for 1.2 s to
  14 s, in 9 of 24 boots that ran with a detector (F11).

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S27 | The kernel's check with the key DA fails after SCTLR's EnIA, EnDA and EnDB are cleared | one vCPU, kernel code, 37 µs after the guarded level's write of SCTLR | 47.4 s (b1), 69.1 s (a1) | Fixed, `57f4a2fe6`, gone in g1 to g10 |
| S28 | A lock timeout of the kernel: a mutex interlock (0.52 s), a ticket spinlock (0.125 s), a spinlock (0.52 s) | one vCPU waits, another that was given the lock sleeps in `WFE` | 51.1 s (g1), 75.2 s (k4), 32.2 s (m2), 34.8 s (m4) | Fixed, `a122cf116`. None in 44 boots with the fix |
| S24 | The kernel gives up on the SEP's system | 65 s after the boot conversation | 83.6 s to 104.8 s | Fixed by MC12l (#2837), none on `86edc1dfa` |
| S29 | A busy timeout of 60 s of the IOKit registry, in 7 of 15 with user clients of the root domain and of the audio device named | the panic on one vCPU, after the daemons start | 122.4 s to 173.1 s (t1 to t10), 118.3 s to 179.6 s before | Open, not shown to be of the CPU model (Q3) |

Kernel times are not given: the console carries no kernel time stamp
on the lines of the stops.

## S27: what was measured (task 1)

The scratch log named every write of the ten key registers (APIA,
APIB, APDA, APDB and APGA, both halves) that changed the register, of
SCTLR's four enable bits, and of `APCTL_EL1` and the kernel key
registers, with the vCPU, the level, the guarded flag and the host
time. A key value was logged as the number of its first sight, never
as a value. A failed check logged which halves ever written would have
passed it.

- F1. Run a1, 68.8 s: each vCPU writes the two halves of the keys IA,
  DA and GA once, at its start, with the same values on all eight, and
  never again. The keys IB and DB are written 32176 times with 161
  values: a pair for each thread, at the thread switch, as the
  published `osfmk/arm64/cswitch.s` of XNU 8796.141.3 says of the ROP
  key. All writes are at EL2, not guarded.
- F2. `APCTL_EL1`: each vCPU sets bit 0 (the Apple mode) at its
  start. After that only bit 1 changes: the guarded level sets it and clears it again at once,
  about 467 thousand times in a1. The published
  `osfmk/arm/pmap/pmap.c` of 8796 names the place: the guarded code
  signs a user pointer between `ml_enable_user_jop_key` and
  `ml_disable_user_jop_key`. The kernel key registers are written once
  a vCPU.
- F3. SCTLR: each vCPU sets the four enables at its start. Then, once
  in a1 and once in b1, the guarded level of one vCPU writes SCTLR with
  EnIA, EnDA and EnDB clear and EnIB set. The vCPU leaves the guarded
  level and runs kernel code with interrupts on.
- F4. 37 µs of host time after that write (b1) the kernel takes the
  breakpoint exception with the immediate 0xc472 (F9 of MC12j), then
  the debugger trap, then the nested aborts of F10 and F11 of MC12j.
  No failed check is in the log: with EnDA clear the model's `AUTDA`
  does nothing, the pointer keeps its code, and the compiler's own
  test after the instruction takes the breakpoint. So the first change
  of state is this write of SCTLR, and no key was wrong.
- F5. The rule, in a published text. XNU 6153.141.1 (macOS 10.15, the
  same repository as T3, APSL 2.0) still holds the code of Apple's key
  control that later versions leave out. `osfmk/arm64/proc_reg.h`
  names the bits of `APCTL_EL1` for the chips with `APSTS_EL1`: bit 0
  the Apple mode, bit 1 the kernel key, bits 2 and 3 two key enables.
  `osfmk/arm64/start.s` sets the mode at the start of each core.
  `osfmk/arm64/locore.s` has two pieces of code, one that clears
  SCTLR's EnIA, EnDA and EnDB at the return to a user thread without
  them, and one that sets them at the entry from EL0, and both are
  compiled only for chips with neither `APCFG_EL1` nor `APSTS_EL1`.
  The comment in `start.s` says of the other kind that the keys are
  always on for EL1 and that the keys for EL0 are toggled at the
  switch of the address space. The M1 has `APSTS_EL1` (W1, and the
  kernel reads it at its start). So on the M1 the three bits are
  enables of EL0 alone, and the kernel changes them where it switches
  the user address space, which is what F3 shows.
- F6. Which processes are without the keys is not measured. XNU 8796
  `osfmk/arm64/pcb.c` sets the flag for a task whose user code does
  not use them. With the fix the kernel clears and sets the bits 133
  to 1210 times a boot (runs h1 to h12), so S27 came at the first
  thread of such a process, which explains the spread of its time (18
  to 57 s after the SEP's boot) and the one boot of eight without it.
- F7. Not modelled, and not needed by a boot so far: which key the
  kernel level and EL0 compute with (the kernel key, bits 1 and 4 of
  `APCTL_EL1`). Both levels use the keys of the architecture's
  registers. A pointer that the guarded level signs for a user process
  under bit 1 then checks at EL0, since both use the same keys.

## The design of the S27 fix (task 2)

- `State::pac_el0_enables` in the CPU core: while it is set, above EL0
  the keys IA, DA and DB are on whatever SCTLR says, and EnIB stays the
  enable of the key IB at every level. `helpers::pauth::enables` is the
  one place that says which keys are on, for the helper of every PAC
  instruction and for the copies that the inline hint forms read.
- `apple::cpu::Cores::hook`: a write of `APCTL_EL1` under `apple-m1`
  gives the CPU its bit 0. The other bits stay stored.
- The flag is in the snapshot of a vCPU. A snapshot from before it has
  none and reads as off.
- Without the Apple mode, as m1n1 and Linux leave the register,
  nothing changes: SCTLR's bits enable every level.
- Mark D, vmlab-hv's own: that the mode makes the three keys on above
  EL0 also where SCTLR never enabled them, and that EnIB is not part of
  the rule. No guest is known to tell.

## S28: a lock timeout of the kernel

- F8. With S27 gone, 4 boots of 42 on `57f4a2fe6` end in a panic whose
  line has the form of a lock timeout of XNU 8796: g1 at 51.1 s (the
  interlock of a mutex, `osfmk/kern/lock_mtx.c`, a wait of 0.52 s),
  k4 at 75.2 s and m2 at 32.2 s (a ticket spinlock, `lock_ticket.c`,
  in m2 a wait of 0.125 s), m4 at 34.8 s (a
  spinlock, `locks.c`, 0.52 s). k4 and the m runs ran one at a time.
- F9. The line of m2 gives the lock's state: the ticket before the
  one the panicking vCPU waits for is served, and the lock has no
  owner. So the lock was released and handed to the waiter of the
  served ticket, and that vCPU did not take
  it for 0.125 s. In m4 the owner is a thread that runs on CPU 0, and
  it holds the lock for 0.52 s. In m4 no vCPU stood still on the host:
  the detector of F11 shows two slices above 0.1 s in the whole boot,
  of 0.12 s. m2 had slices of up to 7.1 s, and the detector does not
  say whether one of them was at the panic.
- F10. The cause. The kernel's lock wait loads the lock word with a
  load exclusive and waits with `WFE`: the store of the vCPU that
  releases the lock ends the waiter's exclusive mark, and that is the
  waiter's event (card #1607). An exception return ends the mark too.
  The model then set no event. So when a waiter took an interrupt
  between its load and its `WFE`, and the lock was released while the
  handler ran, nothing was left to tell the waiter: the mark was gone
  with the return, the `WFE` found no event and no mark, and the vCPU
  slept until an interrupt line rose. The architecture sets the event
  register at an exception return (general knowledge, as card #1607
  names its sources), and gem5 (S2) does so in the code of its return
  (`src/arch/arm/isa/insts/branch64.isa`), beside the end of the
  exclusive monitor.
- The design: `Side::returned` in the CPU core, what the three places
  of an exception return call (the loop's `ERET`, its checked forms,
  and the compiled code's): the mark ends and the event register is
  set. One `WFE` after a return goes on at once, the next waits again.
- After the fix: no lock timeout in 44 boots (n1 to n20 on the base,
  r1 to r10, s1 to s4 and t1 to t10 on `86edc1dfa`), against 4 of 42
  without it. n1 to n20 end at 83 s to 109 s, the others at 83 s to
  180 s.

## S29 and the trap word (the chain on `86edc1dfa`)

- F12. t1 to t10 ran with a harness that pauses 4 s after the console
  holds a panic line, two boots at a time, up to 420 s. All ten end
  with one panic line at 122.4 s to 173.1 s of host time, and its
  first line holds the words IOKit, IOService, registry, busy and
  timeout and the time 60 s. The only class names in it beside
  `IOKit` and `IOService` are `RootDomainUserClient` (t5 to t8, r5,
  r8, s2) and `IOAudio2DeviceUserClient` (t5, t8, r8, s2). In t1 to t4,
  t9, t10, r6 and s4 the line names no class. So something in the registry
  was busy from about 60 s to 110 s of host time on, the time the
  daemons start. The same panic ended r5, r6, r8, s2 and s4 (118.3 s
  to 179.6 s).
- The scratch build of t1 to t10 and s1 to s4 logged every breakpoint
  above EL0 and every failed authentication: none in any boot. Some
  boots take the undefined Apple instruction of the paragraph below
  at EL0, 1 or 2 times (t1, t5, t6, t8, r6, r8, s2, s4),
  always 30 s or more after the busy time began, so it is not the
  cause. Which service stays busy, and what it waits for, is not
  measured. The services that the line names are of the devices and
  their user processes, whose models this card does not touch.
- F13. The debugger trap word of the kernel is taken at one kernel
  place every 0.5 s or so on one vCPU, which runs user code between
  the traps (s3: four traps on cpu 2 in 1.6 s, exceptions from EL0
  between them). The kernel goes on. A stackshot of XNU enters the
  debugger through the same trap as a panic (`stackshot_trap` and
  `DebuggerTrapWithState`, as the author recalls the published XNU
  text: not read again on this card, and it does not change the
  measurement).
  The harness of the first runs paused 4 s after the first trap, so a
  boot that took a stackshot looked like one that hung in its panic
  with no text: r1 to r4, r7, r9, r10 (94 s to 170 s) and n4, n10,
  n11, n13. t1 to t10 do not stop at the trap.

## Seen beside the task

- F11. A detector of every slice of a vCPU that takes more than 0.1 s
  of host time (scratch, runs h1 to h12 two at a time, m1 to m12 one
  at a time): in 9 of the 24 boots the running vCPUs stand still in
  one slice at the same moment and go on at the same moment, for 1.2 s
  to 14 s (m1: 14.0 s, m5: 11.3 s, h10: 9.3 s, m2: 7.1 s). In the pairs h7 and h8,
  and h9 and h10, both boots stand still at the same time, so the
  cause is outside one process: the host, which had a load of 10 to 21
  from other work, and whose file system holds the disk copies and the
  logs. The guest's counter is the host's clock and runs on. m6, with
  45 slices above 0.1 s, did not reach S24 in 120 s. Not of the CPU model, not fixed (Q2).
- The model logs 110 thousand to 152 thousand warnings a boot from the
  vCPU threads, nearly all the unknown management messages of
  `apple/agx` and `apple/pmp`.
- In 2 boots (c1 at 84.4 s, k3) a vCPU took the Undefined Instruction
  exception once for one instruction word in the range of the
  Apple instructions that the model leaves undefined (AMX, A5f of
  `apple::cpu`). k3 went on to S24. Not followed.
- h9 and h10 took the panic trap at 84.4 s and 87.2 s with no panic
  line on the console in the 4 s after it, after standing still for
  1.2 s and 9.3 s (F11).

## The tests

- `tests/apple_pauth_inline.rs` (the CPU core):
  `the_enables_of_el0_alone_leave_the_keys_ia_da_and_db_on_above_el0`:
  with the flag and SCTLR's bits clear the three keys sign and check
  at EL1 and the key IB does not, at EL0 SCTLR's bits decide, and the
  copies of the inline forms follow. The random test of the inline
  hint forms against the helper sets the flag in one run of three, in
  the interpreter, as compiled code and under the checked mode.
- `apple/cpu/tests.rs` (the machine's hook, from a flat image):
  `the_apple_mode_keeps_the_key_da_on_in_the_kernel_with_its_sctlr_bit_clear`
  is the case of the log: the mode, a signature with the key DA, SCTLR
  with EnIB alone, the check. With the mode the check gives the
  pointer back, on both core types. Without it, and after the mode is
  cleared, the key is off.
  `a_core_that_changes_its_keys_does_not_change_what_another_core_signs_and_checks`
  is the made-up program of task 2: one core writes 200 keys and its
  `APCTL_EL1` and signs, while another checks its one pointer 200
  times, a few instructions at a time in turn. No check fails.
- `tests/wfe.rs` (the CPU core):
  `an_exception_return_sets_the_event_register_so_a_store_during_the_handler_is_not_lost`
  is the case of F10 on two CPUs: a load exclusive, an exception, the
  store of the other CPU while the handler runs, the return, `WFE`.
  The waiter goes on and reads the new word, in the interpreter and as
  compiled code, and a second `WFE` waits. Without the fix the test
  fails: the `WFE` waits.
- On helios at `a122cf116`: `apple_pauth_inline` 5 passed, 0 failed.
  `wfe` 9 passed, 0 failed. `apple::cpu` of `vmlab-hv-vmm` 28 passed,
  0 failed.

## The runs

All on the composed disk of `next` at `d40a0a197` (composed in 708 s,
the checker accepts it), 8 vCPUs, a copy-on-write copy a boot.

| Run | Build | End |
|---|---|---|
| a1 | `next`, scratch key log | S27, 69.1 s. The write of F3 at 68.79 s |
| b1 | `next`, scratch key and event log | S27, 47.4 s. The write of F3 at 47.1639 s, the breakpoint 37 µs later |
| c1 | `57f4a2fe6` | Paused at 84.4 s at the undefined Apple instruction |
| c2 | same | S24, 83.9 s |
| g1 | same, two boots at a time | S28, 51.1 s |
| g2 to g10 | same, two boots at a time | S24, 86.3 s to 93.6 s |
| h1 to h8, h11, h12 | same, scratch logs, two at a time | S24, 86.7 s to 95.7 s. 317 to 1210 clears of the three bits a boot, as many sets or one fewer, no failed check |
| h9, h10 | same | The panic trap with no panic line (see above). 133 and 233 clears, no failed check |
| k1 to k3, k5, k6 | same, one boot at a time | S24, 83.6 s to 91.0 s |
| k4 | same | S28, 75.2 s |
| m1, m3, m5, m7 to m12 | same, the detector of F11, one at a time | S24, 83.6 s to 104.4 s |
| m2, m4 | same | S28, 32.2 s and 34.8 s |
| m6 | same | No stop in 120 s |
| n1 to n20 | `a122cf116`, two at a time, paused at the first trap | S24 in 14 (83.3 s to 104.8 s). n4, n10, n11, n13 paused at the trap with no panic line (86.5 s to 109.0 s, F13). n14 and n15 were cut when the run of the agent stopped |
| r1 to r10 | `86edc1dfa`, two at a time, paused at the first trap | r5, r6, r8: S29 (141.4 s to 179.6 s). The others paused at the trap with no panic line (94.1 s to 169.8 s, F13) |
| s1 to s4 | `86edc1dfa`, scratch ring of exceptions, same harness | s2, s4: S29. s1, s3 paused at the trap (F13). No breakpoint above EL0, no failed check |
| t1 to t10 | `86edc1dfa`, scratch ring, two at a time, paused at a console panic line | S29 in 10 (122.4 s to 173.1 s). No breakpoint above EL0, no failed check, no lock timeout |

## Questions for the operator (MC12k)

- **Q1 (a source).** The rule of the S27 fix is read in XNU
  6153.141.1, another tag of the repository of T3 under the same
  licence. T3 names the tag of 13.5 alone. Confirm that an older
  published tag may be read for facts by MD2. If not: the measurement
  alone (F3, F4, and the 133 to 1210 clears a boot that the kernel
  survives with the fix) still shows that the M1 does not turn the
  kernel's keys off with these bits, and the fix stays as a rule of
  the trace (mark TR).
- **Q2 (F11).** A boot whose vCPUs all stand still for seconds while
  the guest's clock runs on is not a fair boot: the SEP's wait and
  every timeout of the guest count host time. Options: O1, leave it,
  and measure boots on a host without other heavy runs. O2, a card
  that finds what the vCPU threads wait for in such a slice (the
  log's file, the disk copy, a lock of the machine). O3, a card that
  takes the warning floods of `apple/agx` and `apple/pmp` off the vCPU
  threads. Recommendation: O2, bounded to half a day, since MS5 will
  be measured on this host.
- **Q3 (the chain).** S24 was fixed by MC12l. The next stop is S29,
  the busy timeout of the IOKit registry, in 10 of 10 boots. Nothing
  measured points at the CPU model: no failed check, no breakpoint
  above EL0, no lock timeout. Options: O4, a card that names the busy
  services and what each waits for (the registry's busy state is read
  from the guest's memory on helios, names only), then hands the stop
  to the card of its device. O5, take it into the next CPU card. The
  recommendation is O4.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `d40a0a197`.
  After: see the card's result.
- The composed disk, the boot set, the copies and the logs stayed in
  `b2836` on helios. The disks and the build folders were removed at
  the end, and the scratch edits were taken off the scratch worktree.
  No VM and no daemon of this card is left.
- No byte, hash or value of an Apple file is in a commit. The tests
  use made-up programs, keys, pointers and values of `APCTL_EL1`. The
  numbers of this section are bit numbers of registers that published
  texts name, counts of writes, exception classes, durations and host
  times. No value that the guest wrote to a register is given (review
  of 2026-12-20).
- What left helios in the session: counts, times, our model's own log
  lines with addresses masked, the low 16 to 24 bits of some guest
  program counters, bit patterns of `APCTL_EL1` and of SCTLR's enable
  bits, and of the panic lines only the count of their characters,
  which words of a list they hold, and the numbers after the names of
  the published format strings of the lock timeouts. The first run
  printed no line of the console.
- A slip of the second run (2026-12-20): one summary file of the
  first run's harness (n1's) was printed whole into the session. It
  held three console lines of n1 (a return code of a boot task, a
  line that the task is off, and a status line of the dynamic linker
  with path names), counts of console lines by word, and their first
  line numbers. Nothing of it is in a commit or in this section past
  this sentence. After it the second run printed of the panic lines
  only the words of a list, the number of the seconds in parentheses,
  and the CamelCase class names (F12).
- `just ci::apple-assets` after the work: see the card's result.

## Sources read (MC12k)

- XNU 8796.141.3 (T3): `osfmk/arm64/pac_asm.h`, `cswitch.s`,
  `locore.s`, `machine_routines_asm.s`, `machine_routines.c`, `pcb.c`,
  `proc_reg.h`, `osfmk/arm/pmap/pmap.c`, `osfmk/kern/locks.c`,
  `lock_mtx.c`, `lock_ticket.c`, `lock_ptr.c`, `lock_types.h`.
- XNU 6153.141.1 (see Q1): `osfmk/arm64/start.s`, `locore.s`,
  `machine_routines_asm.s`, `proc_reg.h`. XNU 7195.141.2: the same
  files, which no longer hold the code.
- gem5 (S2, BSD-3-Clause): `src/arch/arm/isa/insts/branch64.isa`,
  `misc.isa`, `str64.isa`, `src/arch/arm/faults.cc`, `isa.cc`,
  `utility.cc`, for what sets its event register. Nothing copied.
- T1, the Asahi page "System Registers": the names of the bits of
  `APCTL_EL1` and `APSTS_EL1`, and the Apple instructions.
- `VERIFICATION.md` of the CPU core (card #1607), `MC6-REPORT.md`
  (MC12j) and `DESIGN.md` (P5, ST1, T3) of this repo.
- Our model's logs, on helios.

# MC6q (card #2840): the port controller is satisfied, the fault is between the DWC3 and the connector, a build that tries Linux's PHY bring-up step by step, and one last visit before builds go over a FAT partition

The report of card #2840. Its source is overseer mail 2054 of
2026-12-19 and the worklog of the card: the pages of the role build of
MC6p (card #2813) at W7 and W8 (a), with zeus seeing no USB event. The
method, the operator's steps and the codes `R`, `L`, `N`, `X`, `J`, `V`,
`G` and `MR` are in `M1N1-SETUP.md`, section "The USB 2.0 path after
the port controller, and later builds without a visit". The register
values of the pages are in the card and its worklog and not in this
repo (Q35 = O2); this section names bits. Every *measured* fact is from
helios on 2026-12-19 and 20, as the account vmlab, in the work folder
`b2840`, and from the Mac `m1` over its connection, read-only (one
`diskutil list internal`).

## The result in short

- **F1. The cause of the clear data status of the first page is the
  partner** (R1, R2, L1). The Mac's port was already the device (status
  bit 6 clear) with a Power Delivery contract to zeus's USB-C port, and
  the controller made no data connection. With a USB-A host on the
  same port (W8 (a)) it reports a USB 2.0 connection in the device role
  by itself, with no command. No source read has a data control
  register or a mux command for the CD321x; Linux sends it `SSPS` alone.
- **F2. With the USB-A host the port controller is satisfied and the
  DWC3 never sees the bus** (R3, R6): the DWC3 runs, its link is in the
  high-speed suspend state, its frame number is 0 and it has no event.
  So the fault is between the DWC3 and the connector: the USB 2.0 PHY
  of the type C PHY, the eUSB2 repeater behind it, or the DWC3's PHY
  interface.
- **F3. m1n1 and Linux bring that PHY up differently in six points**
  (L2): m1n1 leaves the PHY's APB reset asserted (bit 2 of `CTL`,
  `usb_phy_bringup`), writes two constants where Linux reads,
  modifies and writes, never powers the ATC core, never clamps the DWC3
  meanwhile, and never sets `SUSPHY`. The sources do not say which one
  the J293 needs, so the cause is named to the PHY, not to one bit
  (L3).
- **F4. The build tries them in turn** (N1 to N3): `hv/scripts/
  m1n1-usb-path/vmlab-usb-path.patch` on top of the screen page and the
  role patches, `VMLAB_USB_PATH=1`. A0 (m1n1 as it is) to A4 (Linux's
  order, iBoot's registers, the ATC core, `SUSPHY`), each cumulative,
  each watched 3 s for a bus reset or a frame, stopping at the first a
  host answers; the page names the attempt. `VMLAB_REBOOT_S=<n>` adds
  a restart after a page with no host.
- **F5. Built on helios** (N4): `/home/vmlab/src/stc/b2840/chain/page/
  m1n1-1.9.9/build/m1n1.bin`, 3,866,624 bytes, SHA-256 `820d44f0`; two
  builds of one commit gave one hash. The stage 1 (N5) builds with
  `CHAINLOADING=1`.
- **F6. Tested in the model** (X1 to X3): with a machine whose USB 2.0
  wires need Linux's power-on (`apple_usb2_phy_gate`), A0 gets no host,
  A1 does, and the host of the model enumerates 1209:316d. A stage 1
  with a partition UUID of ours loads the page build from a FAT32
  partition of the machine's NVMe disk and runs it. No USB device of
  helios was opened.
- **F7. One more visit, then none if one command works** (the section
  "Does a new build need a visit?"): `kmutil` from the stub's Recovery
  is the only way to change the boot object, so the MC6q build needs
  the visit V1 to V5. That visit installs the stage 1, which loads
  `m1n1/boot.bin` from a FAT partition that macOS can rewrite over ssh
  (J1 to J3). Whether macOS can then start the stub once with no hand
  (`bless --nextonly`, J4) is not tested (MR19); with it a later build
  is G1 to G4, without it the startup picker at the Mac.

## The stops (the chain rule)

| Stop | Where | Fix | Test |
|---|---|---|---|
| After m1n1 stops and starts its gadget, it reads stale words of its event buffer and the host never enumerates | the model's DWC3 (`usb/dwc3.rs`) kept the write position of the device's event buffer over a soft reset | `DCTL.CSFTRST` starts the device half over and clears `GEVNTCOUNT` | `a_soft_reset_starts_the_event_buffer_over_and_the_host_enumerates_again` |

One failure that was not a stop of the model: the first chain disk
had a FAT32 of 64 MiB, under the 65525 clusters of FAT32, which m1n1's
FAT reader takes as corrupted. `chain-model.sh` makes 512 MiB with
clusters of one block.

## What was built

| Part | Where | What |
|---|---|---|
| The patch and its build | `hv/scripts/m1n1-usb-path/` | `vmlab-usb-path.patch`, `build.sh` (the page build, and the stage 1 with a partition UUID), `chain-model.sh` (the stage 1 and a disk for the model) |
| The USB 2.0 PHY | `vmlab-hv-devices`, `apple/atcphy.rs` | `Usb2Phy`: the register file m1n1 and Linux write, and a flag for the state of Linux's power-on in the device role |
| The DWC3 | `vmlab-hv-devices`, `usb/dwc3.rs`, `usb/dwc3/device.rs` | The link of the device half gated on that flag when the machine asks; a soft reset starts the device half over |
| The machine | `vmlab-hv-vmm`, `apple.rs`; `vmlab-hv-proto`, `machine.rs` | `apple_usb2_phy_gate`, its check, and the gate on the port of `apple_typec_host` |

`apple_usb2_phy_gate` is a new field of the shared `MachineDescription`
(false by default and off the wire when false); the description
literals of `vmlab` and of the hv crates got `false`. A machine without
it is as before.

The marks: the state that the gate waits for is E (Linux's
`atc.c`); that the J293 needs it is D, the question of the visit. The
soft reset of the event buffer is E (m1n1's driver, the guest).

## The tests

| Test | Crate | What it shows |
|---|---|---|
| `the_usb2_phy_is_powered_for_the_device_role_after_linux_order_only` | `vmlab-hv-devices` | m1n1's five writes leave the flag clear, Linux's order sets it, the host role and a restore clear it |
| `a_soft_reset_starts_the_event_buffer_over_and_the_host_enumerates_again` | `vmlab-hv-devices` | The stop above |
| `the_usb2_phy_gate_needs_a_port_with_a_usb_host` | `vmlab-hv-vmm` | The check of the description, the PHY blocks at m1n1's places |
| `apple_usb2_phy_gate_stays_off_the_wire_when_false` | `vmlab-hv-proto` | An older description means what it meant |
| `m1n1_with_the_path_patch_finds_the_phy_bring_up_that_a_host_answers` | `vmlab-hv-tests`, `s1_apple` | X2, with the Mach-O of F5 in `VMLAB_HV_TEST_APPLE_M1N1_USB_PATH`. Not in the merge bar: it needs the build. Passed on helios |
| `m1n1_stage_1_loads_the_path_build_from_a_fat_partition_of_the_disk` | `vmlab-hv-tests`, `s1_apple` | X3, with the directory of `chain-model.sh` in `VMLAB_HV_TEST_APPLE_M1N1_USB_CHAIN`. Not in the merge bar. Passed on helios |

## Risks

MR19 to MR23 of `M1N1-SETUP.md`. The largest: the page may say `no
host in A0 to A4`. Then the sources read have no further difference,
and the next step is a card of its own (the table "What each line of
the page means").

## The handling of the files

No Apple file was downloaded, opened or handled, and no Apple binary
was disassembled or patched. `just ci::apple-assets` was green before
the work at `f53d83425` (38 tests, `git status --porcelain` empty), and
after it: see the card's result. The folder `/home/vmlab/src/stc/b2840`
on helios holds the source archive of m1n1 v1.9.9, its patched trees
and builds, the stage 1, the chain disk of the model (ours), a cargo
target folder and the logs. No `vmlab-hv` of the card runs. On the Mac
the card read `diskutil list internal` once, from macOS 26.6, and wrote
nothing; `m1-ventura` did not answer. The page values of the card are
in its worklog only.

## Questions for the operator (MC6q, card #2840)

- **Q1.** J1 adds a FAT partition of 512 MB in the free space of the
  internal disk (outside every container) and needs root on m1. Allow
  it, or name another place for `m1n1/boot.bin` (the stage 1 reads FAT
  only).
- **Q2.** The visit V1 to V5 is the last one only if `bless --nextonly`
  works for the stub (J4, MR19). The factory can try J4 before the
  visit with no risk to macOS 26.6: allow it.

## Sources read (MC6q, card #2840)

The list of `M1N1-SETUP.md`, "Sources", for card #2840. Nothing was
copied but the installer's command lines of J1 and J4, and the patch
holds the context lines of m1n1 that its hunks need.

# MC12n: S29 is two driver starts that never end, on `uart2` and `dp2hdmi-gpio`; fixed by the removal table. The chain stops at S30: the registry root stays busy because kernelmanagerd does not check in within the 60 s of watchdogd's wait

Card #2847, 2026-12-20. Base: `next` at `e1498966a`. Work folder on
helios: `b2847`. The disk was composed at that commit (367 s, the
checker accepts it). By V6 and MD10 this section holds names, IOKit
state bits by their names in the open kernel source, counts and host
times only. No Apple binary was read for code, disassembled or patched.
The scratch harness is in the work folder and in no commit.

## The result in short

- R1. **S29 is named** (F1). The panic line of the open kernel's
  `IOService::waitQuietWithOptions` lists each busy leaf of the
  registry with its two state words. In all ten boots of MC12k (t1 to
  t10) the one leaf common to every line is the node `uart2`, with
  `kIOServiceConfigState`, `kIOServiceConfigRunning` and a busy count of
  1: a driver match on it that never ends. On `e1498966a`, with the
  harness that also gives the machine `com2` (the agent's port, as vmlab
  describes a `macos-m1` machine), a second leaf of the same state is
  `dp2hdmi-gpio` (a1, a2). The user clients of MC12k
  (`RootDomainUserClient` in `kIOServiceTermPhase2State`,
  `IOAudio2DeviceUserClient`) are leaves that come and go behind them.
- R2. **What the two starts wait for** (F2, run b1, the guest's RAM at
  the panic, call chains by the names of the collection's entries and
  the open kernel's symbols). `AppleSamsungSerial` on `uart2` waits in
  `IODMAController::getController` for the DMA controller its
  `dma-parent` names, `/arm-io/sio/iop-sio-nub/sio-dma`: the SIO
  coprocessor, which the machine does not model. `AppleMCDP29XXUpdateSupport`
  on `dp2hdmi-gpio` waits in the kernel's wait for a service
  (`checkResources` under its start). Which service was not measured:
  the node names the DCP (`displayport-tx`) and a function of the SMC's
  PMU (`function-reset`).
- R3. **S29 is fixed** by two rows of `macos_tree::REMOVALS` (D1):
  `uart2` keeps its node and loses `dma-parent`, `dma-channels` and
  `dma-types`; `dp2hdmi-gpio` goes whole. In c1, c2, d1, d2, e1, e2,
  f1, f2, g1 and g2 (ten boots) neither is a busy leaf.
- R4. **The chain stops at S30** (F4 to F7): in every boot after the fix
  watchdogd (pid 48 in all) panics after its 60 s wait, at 103 s to
  127 s of host time. The registry root itself stays busy: the kernel
  gives it up only when kernelmanagerd sends its first request
  (`OSKext.cpp`, the handler that ends in `iokitDaemonLaunched`), and in
  no boot does it. kernelmanagerd runs: a sampler saw it on a CPU in 33
  of 174 samples of 8 vCPUs (g1), nearly every sample from 67 s on, half
  of them at EL0 and half in the kernel, there mostly in page faults and
  file reads of APFS. Why it has not checked in by then is not found.
  Two causes fit what is measured (Q2): it is slow under the emulator
  (100 to 230 million instructions a second per vCPU), or it repeats
  work for something the composed disk or the tree lacks.
- R5. Not a stop, not changed: the vCPUs of the second cluster (4 to 7)
  execute 67 million instructions each in 127 s against 10 to 29
  billion on cores 0 to 3 (d1): the guest's scheduler gives them almost
  nothing at this stage of the boot.

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S29 | IOKit busy timeout of 60 s: `uart2` and `dp2hdmi-gpio` in `ConfigRunning` | the starts of `AppleSamsungSerial` (waits for the SIO's DMA controller) and `AppleMCDP29XXUpdateSupport` (waits for a service) | 104 s to 110 s (a1, a2, b1), 122 s to 173 s in MC12k | Fixed by D1, gone in ten boots |
| S30 | IOKit busy timeout of 60 s: the registry root held busy, kernelmanagerd has not checked in (c2, f2); in the other boots user clients in termination hide the root | watchdogd's wait; kernelmanagerd never sends its first request | 103 s to 127 s (c1 to g2) | Open, Q2 |

Kernel times are not given: the panic lines carry none.

## S29 measured (task 1)

- F1. The panic line's leaves, as `'name' (state0, state1)` of
  `waitQuietWithOptions`, read on helios from the consoles of MC12k
  (t1, t2, t5, t6, t8) and of this card: every line is the form for
  several entries, with the depth of the termination queue. `uart2`
  is `kIOServiceRegisteredState | kIOServiceFirstPublishState` in the
  first word and `kIOServiceConfigState | kIOServiceConfigRunning`, busy
  1, in the second, in every line. `RootDomainUserClient` is inactive
  and in `kIOServiceTermPhase2State`; `IOAudio2DeviceUserClient` and
  `IOTimeSyncUserClient` are inactive with a busy count of 1; the
  termination queue holds 0 to 8. In t1, t2 the line names `uart2`
  alone; MC12k's word filter took only CamelCase names, so it read no
  class there.
- F2. The chains (b1, 460 kernel stack pages with four or more frames):
  one ends in `IOService::doServiceMatch` < `probeCandidates` <
  `startCandidate` < `AppleSamsungSerial` <
  `IODMAController::getController` < the kernel's lock sleep; one ends
  in `startCandidate` < `AppleMCDP29XXUpdateSupport` < the same sleep.
  The open `IODMAController::getController` takes the controller's name
  from `dma-parent` and waits for it without a time limit. In the tree
  `uart2`'s `dma-parent` is the phandle of `sio-dma` under the SIO's
  nub.
- F3. The J293 (connection `m1`, macOS 26, `ioreg`, class and property
  names only): `uart0` and `uart2` both have `AppleSamsungSerial` with a
  serial client under it; `uart0` has no DMA property, `uart2` has the
  three. Under `sio` are `AppleASCWrapV4`, the nub, the RTKit endpoints,
  `AppleSmartIO`, `sio-dma` and `AppleSmartIODMAController`, and the
  nub has `pre-loaded`, `segment-names` and `segment-ranges`, which the
  guest's tree lacks: the SIO is a coprocessor with firmware that iBoot
  loads. The model has none of it, and no access to the SIO's registers
  is in the model's log.
- `io=0x800006` (probe and start log, with the busy-timeout panic bit
  that the kernel sets by default kept) printed 8 start lines only: the
  release kernel has no per-match log.

## The design of the S29 fix (task 2)

- D1. `Removal` takes `properties`: empty, the node goes as before; else
  only the named properties of the node go, each named in the boot log
  with the reason. Two rows: `/arm-io/uart2` with its three DMA
  properties (the machine has no SIO model; the same driver serves
  `uart0` by its own transfers, F3), and `/arm-io/dp2hdmi-gpio` whole
  (the converter's firmware update is no part of a headless boot to
  MS5). `uart2` is the agent's port (AT1), so its node stays; Q1 asks
  the operator to confirm that a property row is inside MQ4 = O1.
- Mark D for the `uart2` row: that the driver then serves `uart2` as it
  serves `uart0`. That the agent's bytes pass is not shown yet: no boot
  reached the agent (S30).
- The test: `macos_tree::tests::the_fill_takes_the_dma_properties_of_uart2_and_the_node_dp2hdmi_gpio_out`,
  on a made-up tree (made-up bytes of 3, 4 and 2 for the three
  properties); the old removal test checks the new field of every row.
  On helios at `72b7dfd66`: `cargo test -p vmlab-hv-vmm --lib
  macos_tree`, 40 passed, 0 failed.

## S30 measured

- F4. The panicking task is watchdogd, pid 48, in the three boots read
  for it (b1, c1, c2).
- F5. The line of c2 and f2 is the open kernel's
  `registry root held busy, kernelmanagerd has not checked in`. In the
  other boots the root is hidden by the user clients of F1, which are
  its children. No console of the card holds the kernel's
  `KextLog: waiting for kext receipt to be queried.`, the first line of
  kernelmanagerd's first request on a kernel without mapped kexts, nor
  `deferred rematching count`.
- F6. kernelmanagerd exists: its `struct proc` names are in the RAM of
  d1 and f2, once each. A sampler pauses the machine every 0.5 s to 5 s
  and names the process of each vCPU's current thread (from the thread
  register, the thread's task pointer, and the names beside it):
  kernelmanagerd in 1 of 15 samples in e2 (every 5 s), and in 33 of 174
  in g1 (every 0.5 s, from 38 s, nearly every sample from 67 s), at EL0
  in 19 and in the kernel in 14. Its kernel frames in g2: page faults,
  cluster page-in and page-out through APFS and `IOStorageFamily`.
- F7. Not found: what kernelmanagerd does before its first request. A
  walk of its threads by the task's thread list failed (the list's
  offset was not found from a running thread), and the offline walk of
  the kernel's tables found no reference to its task.

## The runs

All on the composed disk of `e1498966a`, 8 vCPUs, 8 GiB, a
copy-on-write copy a boot, two boots at a time, paused 4 s after the
console's panic line.

| Run | Build and harness | End |
|---|---|---|
| a1 | `e1498966a`, no `com2`, `io=0x800006` | S29, 109.5 s: `uart2`, `dp2hdmi-gpio`, `RootDomainUserClient` |
| a2 | the same with `com2` | S29, 106.8 s: the same and `IOAudio2DeviceUserClient` |
| b1 | `com2`, the RAM kept | S29, 104.0 s: `uart2`, `dp2hdmi-gpio`. F2 |
| c1, c2 | `d8ec5478b` (D1), `com2` | S30, 112.3 s and 112.0 s |
| d1, d2 | the same, the RAM kept | S30, 127.5 s and 118.8 s, depth 8 and 7 |
| e1, e2 | the same, the sampler | S30, 104.3 s and 111.4 s |
| f1, f2 | the same, the sampler and the RAM | S30, 103.0 s and 115.4 s |
| g1, g2 | the same, the sampler every 0.5 s | S30, 117.3 s and 123.8 s. F6 |

## Questions for the operator (MC12n)

- **Q1 (D1).** MQ4 = O1 lets a node of a device outside the goal line
  go. The `uart2` row takes three properties of a node on the goal line
  (the agent's port) that link it to a device outside it (the SIO).
  Confirm, or O2: a card for an SIO model (an RTKit coprocessor, the
  SmartIO endpoint and its DMA of the UART's FIFO).
- **Q2 (S30).** O3: a card that names what kernelmanagerd does before
  its first request (its user-space work, with a sampler of its own
  addresses by the shared cache's image names, or the guest's unified
  log read on helios by counts). O4: a card on the emulator's speed
  (the warning floods of MC12k's F11, the idle second cluster of R5),
  then this chain again. O5: a guest counter that runs slower than the
  host's clock, so that every guest timeout scales with the emulator;
  a design change of the machine. Recommendation: O3 first, bounded to
  a day, since R4 does not yet tell slow from stuck.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `e1498966a`, the
  clean checkout's `git status --porcelain` empty. After: see the
  card's result.
- The composed disk, its copies, the RAM files and the logs stayed in
  `b2847` on helios and are removed at the end. No VM and no daemon of
  the card is left.
- What left helios: counts, host times, IOKit class and node names, the
  panic lines' leaf names with their state words (bits of the open
  source), kext bundle names, open kernel function names, process
  names, property names of the guest's tree and of the J293's registry,
  and the word shapes of two console lines (words replaced by their
  lengths).
- Slips, none in a commit: (S1) the harness's console summary of b1 was
  printed with three lines of the open dyld's console output. (S2) a
  search for process names in d1's RAM printed about one hundred
  strings of up to 16 characters that were not process names, some of
  them from Apple files (source file names and identifiers). Nothing of
  either is in this section.

## Sources read (MC12n)

- XNU 8796.141.3 (T3): `iokit/Kernel/IOService.cpp`
  (`waitQuietWithOptions`, the termination phases, `iokitDaemonLaunched`),
  `IOServicePrivate.h` (the state bits), `IOKitDebug.h`,
  `IOKitDebug.cpp`, `IOUserClient.cpp`, `IOPMrootDomain.cpp`,
  `RootDomainUserClient.cpp`, `libkern/c++/OSKext.cpp`; from memory,
  `IODMAController.cpp` (`getController`).
- The J293's registry through `ioreg`: class and property names.
- `MC6-REPORT.md` (MC12k, MC7e) and `DESIGN.md` of this repo.
- Our model's logs and the guest's console, on helios.

# MC12o: S30 is the SEP endpoints that never start, S31 the DriverKit shared cache that the composer did not graft; both fixed. The chain stops at S32, the GPU's recovery, for a decision

Card #2852, 2026-12-20. Base: `next` at `057426743`. Work folder on
helios: `b2852`. Every boot is on a disk composed on helios, 8 vCPUs,
8 GiB, `com2` given, a copy-on-write copy a boot, run to the console's
panic line. By V6 and MD10 this section holds names, counts, host times,
message types and field values of our model's protocol only. No Apple
binary was read for code, disassembled or patched. The scratch harness
(a system call log of named processes, the RAM inspector, the sweep
switches of the SEP model) is in the work folder and in no commit.

## The result in short

- R1. **S30 is named and fixed** (F1 to F4, D1). kernelmanagerd is not
  slow: from 71 s on it waits in a method of the boot policy's user
  client, which waits for a service named `sep-endpoint,pnon`. The
  guest publishes the service of a SEP endpoint only after the SEP says
  that the endpoint has started, a discovery message that the model did
  not send. With it, kernelmanagerd checks in at 71 s to 96 s and the
  registry root is no longer held.
- R2. **The SEP's control endpoint is answered** (F5, D2). After the
  start of an endpoint with OOL buffers (xarm, skdl, stac) the kernel
  sends four set-up requests each and waits for each answer.
- R3. **S31 is named and fixed** (F6 to F8, D3). The two driver
  extensions that the kernel launches (the serial driver of the dock
  channel, the HID event driver) end at once: their loader finds no
  DriverKit shared cache and ends them because a library is missing.
  The OS cryptex has that cache in a second directory that the
  composer did not graft. With it the extensions run.
- R4. **The chain stops at S32** (F9): at 123 s to 129 s the GPU
  driver panics because it cannot stop the GPU's firmware for a
  recovery. The GPU firmware model of phase asahi does not decode the
  work of the macOS driver. The fix is a decision (Q1).

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S30 | IOKit busy timeout of 60 s, the registry root held: kernelmanagerd has not checked in | kernelmanagerd in the boot policy's user client method, which waits for `sep-endpoint,pnon`; the model's SEP never says that an endpoint has started | 100 s to 120 s (a1 to h1) | Fixed by D1 |
| S31 | IOKit busy timeout of 60 s: `IOHIDInterface` and `IOUserResources` | the servers of `IOUserDockChannelSerial` and `AppleUserHIDDrivers` never check in: both processes end in their loader at about 84 s (no DriverKit shared cache) | 100 s to 120 s (t1 to y1) | Fixed by D3 |
| S32 | The GPU driver panics: it fails to stop the GPU firmware for a recovery | the AGX driver against the GPU firmware model of phase asahi | 123.5 s (z1), 129.2 s (z2) | Open, Q1 |

Kernel times are not given: the panic lines carry none.

## S30 measured (task 1)

- F1. With `kextlog=0x4f` (the open kernel's filter: the IPC flag and
  every level) the console names each request of user space by its
  predicate (b1, b2, c2): `Get Loaded Kext Info` from logd at about 36 s,
  `Get Kexts in Collection` at 62 s to 69 s, `DaemonReady` at 72 s to
  87 s, which the kernel answers that kernelmanagerd is not active, and
  never `LoadFileSetKC`, whose handler ends in `iokitDaemonLaunched` and
  gives the root up.
- F2. A system call log of the processes named kernelmanagerd (e5, e6;
  the scratch reads each thread's process through `t_tro` and the
  process name): it reads its exclusion list and the extensions' code
  signatures until 66 s, sends its kext requests at 50 s and 68 s, then
  gets the IOKit main port, looks up the service of the class
  `BootPolicy`, opens it and calls method 0 at about 71 s. That call
  never returns, and the process makes no other system call.
- F3. The kernel stacks in the guest's RAM at the panic (f1): one thread
  is in the boot policy's method under `IOCommandGate::runAction`, in the
  kernel's wait for a matching service; a second thread waits for the
  same gate. The notifier the waiting stack points at matches the name
  `sep-endpoint,pnon` (g9, decoded on helios).
- F4. The RAM of the guest holds each `sep-endpoint,<name>` string once
  (h1): no endpoint service exists. The J293 (connection `m1`, `ioreg`,
  names only) has `AppleSEPDeviceService` nubs of those names under its
  SEP manager. T1 says that the discovery endpoint also tells the AP
  that an endpoint has come to life, with its OOL buffer sizes in pages
  as the data (0x2020202, 0x1010101, 0 or 0x2020404). A sweep from the
  SEP's side after the message that the system is up (s1 to s8): the
  types 1 to 0xc for `pnon` alone publish its nub and kernelmanagerd
  checks in (s2); 1 to 6 do (s3), 7 to 0xc do not (s4); 1 alone does
  (s5), 2, 3 and 4 to 6 do not (s6 to s8). Type 1 for all seven named
  endpoints: the xART service panics at its start on the data 0x1010101
  (its buffer is larger than the pages allow, s9) and on 0x2020404
  (smaller, s10); with 0x2020202 the hibernation service panics (it
  requires a minimum of one page for what it receives, s11); 0 fails the xART check as 0x1010101
  does (s12).

## The design of the S30 fix (task 2)

- D1. `sep.rs`: after the message that the system is up, the model sends
  for each endpoint that it names the message `DISCOVERY_STARTED` (type
  1) on 0xfd, the endpoint as the parameter and its OOL buffer sizes as
  the data: `OOL_XART` (0x2020202) for xars and xarm, `OOL_ONE`
  (0x1010101) for the five others (`Endpoint::ool`). The message and the
  four values are T1's; the type and each endpoint's value are TR (the
  sweeps of F4). Test:
  `the_discovery_says_that_each_named_endpoint_has_started`; the
  existing boot tests check the order. Boot t1: all seven nubs, the
  check-in at 71 s.
- F5. Then the kernel sends the control endpoint, for xarm, skdl and
  stac, the type 4 with the endpoint as the parameter and a page as the
  data, and waits (t3, x1). T1: the control endpoint answers requests
  that set input or output lengths or pointers with the type 1 and the
  input parameters. Answered with the type 1 and the request's
  parameter, the xART service panics at its start (u1, u2, v1, v4, v5:
  the reply types 1, 5 and 4 with the parameter); with the parameter 0
  the start goes on (v2, v3, v6). Each answer brings the next request:
  4, then 2 (v2), 5 (w1), 3 (x1), and after the fourth the services
  send their first requests to their own endpoints (skdl type 1, stac
  type 0xb), which have no model and get none.
- D2. `sep.rs`: `CONTROL_SETUP` = 4, 2, 5, 3 in the System stage get
  `CONTROL_ACK` (type 1) with the request's tag and data and the
  parameter 0 (TR). The control type 0x14, which the kernel sends once
  with 0, stays unanswered: no boot shows that it waits for it. Test:
  `the_control_endpoint_answers_the_set_up_of_an_endpoints_buffers`.
  That a stop depends on D2 is not shown: S31 was the same with and
  without it (t1, x1).
- Not done: the key store endpoint (0x12). The J293 names it `sks`, with
  `sbio`, `scrd`, `hdcp` and `cntl`. Advertised and started by a scratch
  build (x4), the key store sends a request on 0x12 that no open text
  explains, and logs timeouts every 6 s from 26 s on; S31 is the same.
  Its threads already wait in the RAM of t3 and x3 (AMFI and APFS under
  `AppleSEPKeyStore`); no stop is shown to come from them yet (ST2, ST4).

## S31 measured

- F6. The console (t2, x4): after `loadfilesetkc` (71 s in t2) the kernel
  asks for two extension servers, `com.apple.IOUserDockChannelSerial-<n>`
  and `com.apple.driverkit.AppleUserHIDDrivers-<n>` (a console line
  each that the kernel waits for the server), kernelmanagerd takes the kernel's requests at 72.7 s and
  76.3 s, and the two processes start (at 84 s in y1 and 99 s in x4,
  by their system calls and their shared region lines). In every run from t1 to y1 the panic's leaves are
  `IOHIDInterface` and `IOUserResources`.
- F7. The system call log of the two processes (y1): each opens its
  executable, looks for the DriverKit shared cache in
  `/System/Cryptexes/OS/System/DriverKit/System/Library/dyld/` and in
  `/System/DriverKit/System/Library/dyld/`, then for the DriverKit
  framework's library on disk, writes 13 or 14 lines to its standard
  error and calls `abort_with_payload` with the namespace 6 (the
  loader) and the code 1 (a library is missing).
- F8. The composed disk (the composer's own reader on helios, names
  only): `System/DriverKit/System/Library` has the framework's
  directory without its library and no `dyld`. The OS cryptex's volume
  has `System/DriverKit/System/Library/dyld` with four files (the
  arm64e and the x86_64 cache and their symbol files). The published
  dyld names the directory `DRIVERKIT_DYLD_SHARED_CACHE_DIR`
  (`dyld_cache_format.h`); MC12e grafted `System/Library/dyld` only.

## The design of the S31 fix

- D3. `apfs/write/added.rs`: `DRIVERKIT_CACHE_DIR` beside `CACHE_DIR`,
  each added file with its directory, and `add` walks the path of each
  directory in turn. `disk.rs`: the cryptex's DriverKit directory is
  taken where it exists, after the main one, and a cryptex without it is
  named in the left-out list. The reports name a DriverKit file by its
  path. Tests: `the_system_volume_gains_the_driverkit_cache_of_the_cryptex`
  (a made-up cryptex and system volume: the files, their counts, the
  library directory beside the framework, the seal), and the left-out
  list of `the_system_volume_gains_the_shared_cache_of_the_cryptex`.
  The user's image on helios: the compose test passes in 231 s with 18
  cache files, the four DriverKit ones among them (6.5 MB, 0.4 MB, 7.2
  MB, 0.4 MB).
- Boots z1 and z2 on that disk: the two extensions run (hundreds of
  system calls, no abort), and neither leaf of S31 is in a panic line.

## S32 measured

- F9. z1 and z2 panic in the AGX driver at 123.5 s and 129.2 s: it
  fails to stop the GPU firmware for a recovery. The GPU's ASC model logs, in z1:
  device control 0x1f taken with no effect at 70.5 s; at 108.1 s an
  operation of a microsequence that the Linux driver does not emit; at
  113.1 s a message on endpoint 0x21 that the Linux driver does not
  send; at 120.2 s an unknown message 0x22 to endpoint 1; then 40,969
  RTKit management messages of type 0xf with data 0, from 120.7 s to
  121.2 s, which the model does not know. The same panic was seen in
  c1 at 116 s with `io=0` (the busy timeout's panic off, a measurement
  only), so it is not new with D1 and D3.

## The runs

| Run | Build and harness | End |
|---|---|---|
| a1 | `057426743`, the disk's read map | S30, 115.1 s |
| b1, b2, c2 | `kextlog=0x4f` | S30, 112.3 s, 111.7 s, 107.1 s. F1 |
| c1 | `kextlog=0x4f`, `io=0` | the GPU panic, 116.6 s |
| e5, e6 | the system call log | S30, 101.0 s, 105.5 s. F2 |
| f1, g1 | the RAM at the panic; a scratch removal of a timesync property (no change, reverted) | S30, 100.5 s, 102.9 s. F3 |
| g9, h1 | the RAM inspector | S30, 106.4 s, 105.4 s. F3, F4 |
| s1 | sweep: types 1 to 0xc, all seven endpoints | the panic of a service at 21.1 s |
| s2 to s8 | sweep: `pnon` alone, types 1-0xc, 1-6, 7-0xc, 1, 2, 3, 4-6 | 107.8 s to 125.4 s; check-in with 1 only |
| s9 to s12 | type 1 for all seven, data 0x1010101, 0x2020404, 0x2020202, 0 | a service's start check, 20.6 s to 21.5 s |
| t1, t2, t3 | D1 (t3 with the sampler and the RAM) | S31, 119.7 s, 100.3 s, 109.7 s |
| u1, u2, v1 to v6 | the reply to the control's type 4: type 1, 5 or 4, parameter echoed or 0, tag echoed or 0 | 23.3 s to 32.0 s with the parameter echoed; S31 at 123.5 s to 133.6 s with 0 |
| w1, w2, x1, x2 | D2 with growing sets of answered types | S31, 112.0 s, 120.6 s, 106.8 s, 111.8 s |
| x3, x4 | D2, the RAM; x4 also names the five endpoints of the J293 | S31, 113.9 s, 114.6 s |
| y1 | D2, the system call log of the two extensions | S31, 107.2 s. F7 |
| z1, z2 | D1, D2 and the disk of D3 | S32, 123.5 s, 129.2 s |

## Questions for the operator (MC12o)

- **Q1 (S32).** The macOS GPU driver gives the GPU work that the
  firmware model of phase asahi does not decode, and its recovery then
  fails. O1: a `REMOVALS` row, under MQ4 = O1, that takes `/arm-io/sgx`
  and the GPU's ASC out of the tree of a macOS machine that declares no
  `gpu`, since MS5 is headless (the row would depend on the machine's
  GPU, which the table cannot express yet: a small change of `Removal`).
  O2: a card for the macOS driver's protocol on the GPU firmware model
  (the operation, the endpoint 0x21 message, the endpoint 1 message
  0x22, the management type 0xf), a large one. Recommendation: O1, so
  that the chain reaches the agent; O2 when the screen is a goal.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `057426743`, the
  clean checkout's `git status --porcelain` empty. After: see the
  card's result.
- The restore image's cryptex member was taken out into `b2852/work` on
  helios to list it, and the composed disks, the RAM files and the logs
  stayed in `b2852`; all are removed at the end. No VM and no daemon of
  the card is left.
- What left helios: counts, host times, message types and field values
  of the model's SEP and GPU protocol, IOKit class and node names, the
  panic lines' leaf names, process, extension and directory names, path
  names of the guest's file system, system call numbers and the
  arguments of `abort_with_payload` (namespace, code, size).
- Slips, none in a commit: (S1) the panic line of s9 was printed into
  the session with its source file location, which holds a build path
  of an Apple file. (S2) about forty console lines of the guest's kernel
  log were printed while reading F6 (the kext request lines, the two
  extension lines, the key store's timeout line, the shared region
  lines). Nothing of either is in this section beyond the names it
  gives.

## Sources read (MC12o)

- XNU 8796.141.3 (T3): `libkern/c++/OSKext.cpp` (`requestDaemonLaunch`,
  `pingIOKitDaemon`, the request predicates), `OSKextLib.h`,
  `OSKextLibPrivate.h`, `iokit/Kernel/IOService.cpp`,
  `IOServicePrivate.h`, `IOKitDebug.h`, `IOKitDebug.cpp`, `osfmk/device/device.defs`
  (the message identifiers), `osfmk/kern/thread.h`.
- dyld (published): `cache-builder/dyld_cache_format.h` (the two cache
  directories).
- T1, the Asahi page "SEP": the discovery endpoint, the OOL sizes, the
  control endpoint's replies. T2, m1n1 `proxyclient/m1n1/hw/sep.py`
  (the discovery's name message).
- The J293's registry through `ioreg`: class and node names.
- Our model's logs and the guest's console, on helios.

# MC7g (card #2850): Y21 again on the composed disk that runs daemons. kernelmanagerd starts, but the deferred HID matches do not start before the boot ends at S29, so no HID class request and no interrupt endpoint of the keyboard or the tablet comes. Y21 stands, and its stop is outside the USB path

Card #2850, 2026-12-20. Base: `next` at `5cbd002d7` (with S22 to S28
fixed, MC12k and MC12l). Work folder on helios: `b2850`. The power
management, audio, SMC and registry work of #2847 (MC12n, S29), the
composer, the APFS writer, the SEP device and the boot tasks are not
touched.

By V6 and MD10 this section holds names, counts and host times. No
Apple binary was read or changed (MD2, MD3). What the kernel does is
read from our model's own log and from the console, by counts, by the
words of the open XNU format strings and by class names. No setting
turns a check of the guest off (ST5). No real USB device of helios was
claimed: the devices are the model's hub, keyboard and tablet.

## The result in short

- **H1. kernelmanagerd starts.** On the composed disk of `next` its
  first console line comes at 81.2 s to 87.3 s of host time (runs
  `a1`, `a2`, `b1`, `b2`, `c1`), and a read of the guest's RAM at 100 s
  holds one process of that name (run `c1`). The process sampler of
  #2847, every 2 to 5 s from 30 s on, did not see it on a vCPU in 69
  samples (runs `b1`, `b2`, `c1`).
- **H2. The deferred HID matches do not start.** The kernel prints the
  same three deferral lines as in MC7e (`IOHIDInterface` deferred by
  `AppleUserHIDEventService` at 9.8 s to 11.4 s, `IOUSBHostInterface`
  deferred by `AppleUserHIDDevice` twice at 11.3 s to 12.9 s). Up to the
  end of each boot no request of the HID driver reaches the keyboard or
  the tablet.
- **H3. What the two devices are asked, by name.** Each takes
  `GET_DESCRIPTOR` of the device, of six strings and of the
  configuration (twice), `SET_CONFIGURATION` and `SET_FEATURE`
  (`DEVICE_REMOTE_WAKEUP`), by 11.9 s to 12.1 s. After that: no
  `SET_IDLE`, no `GET_DESCRIPTOR` of the report descriptor, no
  `SET_PROTOCOL`, no `Configure Endpoint` command for their slots and
  no doorbell of an interrupt endpoint (runs `b1`, `b2`, to the panic).
  The hub in front of them, which the kernel's own driver takes, gets
  both: `Configure Endpoint` and its interrupt endpoint's doorbell at
  11.5 s to 12.2 s.
- **H4. The boot ends at S29 first.** Runs `b1` and `b2` end with the
  busy timeout of 60 s of the IOKit registry, `RootDomainUserClient`
  named, at 122.4 s and 107.4 s, the stop that MC12k measured without
  the input devices (122.4 s to 173.1 s). 24 s and 37 s pass from
  kernelmanagerd's first console line to the panic, and in that time
  it does not report in.
- **H5. Y21 stands, and the cause is named:** the kernel starts the
  deferred matches when kernelmanagerd has reported that it loaded its
  drivers' descriptions (`iokitDaemonLaunched`, MC7e), and kernelmanagerd
  has not done so when the boot ends. MC12n (#2847) measured the same
  from the registry's side after its fix of S29: the next stop (its
  S30) names the registry root held busy because kernelmanagerd has
  not checked in. That is outside the USB path: nothing in the model of
  the xHCI, the hub, the HID devices, their DARTs or their interrupts
  is asked anything that it does not answer. No fix was made, and the
  chain rule stops here (Q57).
- **H6. No key press and no tablet move was sent.** With no interrupt
  endpoint open, a key or a pointer event stays in the device model's
  queue: there is nothing to measure in the guest.

## The stops

Times are host times of vmlab-hv from its start, two boots at a time.
The console carries no kernel time on these lines. A console line's
time is the first half-second sample of the console file's size that
holds it.

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| Y21 | no HID class request, no `Configure Endpoint`, no interrupt endpoint of the keyboard and the tablet | the kernel defers the match of both `IOUSBHostInterface`s until kernelmanagerd reports in. It starts (81 s to 87 s) and has not reported in when the boot ends | 11.3 s to 12.9 s (the deferral) to the end | open, outside the USB path (Q57) |
| S29 | busy timeout of 60 s of the IOKit registry, `RootDomainUserClient` | the panic, after the daemons start | 107.4 s (`b2`), 122.4 s (`b1`) | #2847 (MC12n), not touched |

## Measured (task 1)

- **The harness.** The boot script of #2847 (`mboot.py`) with the
  model's hub, USB keyboard and tablet in the description, as MC7e,
  and a sample of the console file's size every 0.5 s. A scratch build
  (in no commit) logged each xHCI command by kind and slot, each SETUP
  stage by request type, request, slot and length (no payload), and
  the first doorbell of each endpoint above the default one.
- **The enumeration** is as in MC7d and MC7e: one `No Op` on each of
  the three xHCIs at 10.4 s to 11.4 s, then on `xhci0` the hub (slot
  1), the keyboard (slot 2) and the tablet (slot 3), each `Enable
  Slot`, `Address Device`, `Stop Endpoint`, `Evaluate Context` and
  `Set TR Dequeue Pointer`. Only slot 1 then takes `Configure
  Endpoint` (twice). Every command completes with success.
- **kernelmanagerd on the console.** One line a boot names it (37
  characters). No console line holds
  the words of the kernel's own line for a daemon's report.
- **The process list.** Run `c1` paused at 100 s and its RAM was read
  on helios for the form in which XNU keeps a process name (#2847's
  `procs.py`): one process `kernelmanagerd`, one `watchdogd`, one
  `kernel_task`. The RAM file was removed after the read.

## The model (task 2)

Nothing was changed. The parts that the DriverKit HID driver will need
once it is started are already tested below the guest:
`usb::tests::a_keyboard_and_a_tablet_behind_a_hub_are_reached_by_their_route_strings`,
`tablet_class_requests_idle_and_snapshot_preserve_input`,
`interrupt_keyboard_reports_wait_for_the_endpoint_service_interval` and
`p4_enumerate_descriptors_and_receive_tablet_input` (`vmlab-hv-devices`).
What that driver asks of the devices on macOS is not known until it
runs.

## The tests

Y21 has no new test: nothing was changed for it.

## The runs

All on helios, in `b2850`, the composed disk of `next` at `5cbd002d7`
(composed in 367 s, the checker accepts it), a copy-on-write copy a
boot, 8 vCPUs, 8 GiB, the display, the hub, the USB keyboard and the
tablet, the scratch build.

| Run | Limit | End |
|---|---|---|
| `a1`, `a2` | 240 s | paused at 91.0 s and 90.4 s by the harness's default stop text (the undefined instruction at EL0 of MC12k, not a stop). Y21, kernelmanagerd at 86.4 s and 87.3 s |
| `b1`, `b2` | 300 s, to a console panic | S29 at 122.4 s and 107.4 s. Y21 with the requests by name |
| `c1` | 100 s, the RAM read | Y21. One process `kernelmanagerd` in RAM. Its console line at 81.2 s |

## Questions for the operator (MC7g)

- **Q57. Y21 (the end of this chain).** The HID path waits for
  kernelmanagerd to report in, which is the S30 of MC12n (#2847).
  Recommended: once a boot lives past kernelmanagerd's report (the
  deferred matches then show as `Configure Endpoint` of slots 2 and 3),
  a card that runs this card's harness again (kept in `b2850`: the
  scripts, no disk) and carries the chain from the first HID class
  request to a key press in the HID event system.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work, on `5cbd002d7`. Both are
checked again after the last commit, with the result in the card's
report. The composed disk, the boot set, the disk copies and the RAM
file of `c1` stayed in `b2850` and are removed at the end. No vmlab-hv
of the work folder runs.

What left helios: vmlab-hv's own log lines (command kinds, slots, the
request types and numbers of USB 2.0 chapter 9 and HID 1.11), counts
and host times, the class names of the three deferral lines and of the
panic's first line, which words of a list the panic lines and the one
kernelmanagerd line hold, their lengths, and the counts of three
process names in RAM. No console line was printed whole.

## Sources read (MC7g)

`MC6-REPORT.md` (MC7d, MC7e, MC7f, MC12k) and the worklog of #2847
(MC12n) of this repo, `usb/xhci.rs`, `usb/attached.rs`,
`usb/keyboard.rs`, `usb/tablet.rs`. The USB 2.0 specification
(chapter 9) and the HID 1.11 specification (the class requests by
name), the xHCI specification (the command TRB types). Our model's
logs and the guest's console, on helios. Nothing was copied.

# MC6s (card #2857): the visit page says that no host reaches the USB 2.0 PHY at all; the next cause is the eUSB2 repeater that the port controller resets on a CC connection, a build that makes a new connection with the PHY off, and tries that restart the Mac by themselves

Card #2857, 2026-12-20. Base: `next` at `2687fb940`. Work folder on
helios: `b2857`. The method, the codes `R8` to `R13`, `L4` to `L9`, `N6`
to `N9`, `X5` to `X7`, `J5`, `G5` to `G11` and `MR24` to `MR27`, and the
operator's steps are in `M1N1-SETUP.md`, section "The visit page read,
the replug build, and tries with no hand". The values of the page are in
the worklog of #2845 and not in this repo (Q35 = O2): this section names
bits and fields.

## The result in short

- **F8. The page:** the port controller of `hpm0` reports a USB 2.0
  connection in the device role with zeus's USB-A host (R8), and in all
  five attempts A0 to A4 the DWC3 of `usb0` sat in the high-speed
  suspend state with the frame number 0 and no event (R10), exactly as
  the DWC3 of `usb1`, which has no cable (R11), while the PHY's clock
  ran. So no signal of the host reaches the USB 2.0 PHY.
- **F9. What that excludes** (L4 to L7): the DWC3 and its PHY
  interface, `SUSPHY`, the PHY's own power-up in Linux's order with its
  APB reset released, iBoot's tune register, the ATC core and the pipe
  handler's mux. The pull-up is asked for (the run bit), and the DWC3
  sees the idle line of a device that no host answers.
- **F10. The next most likely cause: the eUSB2 repeater** (L8). By
  Linux's `dwc3-apple.c` the USB 2.0 wires pass a stateful eUSB2
  repeater that the port controller resets on each CC connection, and
  the PHY must be reset after it. The CC connection of the page was
  made before m1n1 ran and never again; every attempt reset the PHY
  against a repeater reset long before.
- **F11. The build tries it** (N6 to N9): `vmlab-usb-replug.patch`,
  `build.sh <dir> replug`. A0, then A5: the DWC3 held and the PHY off,
  `Gaid` (the soft reset m1n1 v1.9.9 sends to `hpm0` itself) to the
  port's controller, a wait for it to drop and remake the USB 2.0 device
  connection, `SSPS`, then Linux's power-on with the core and `SUSPHY`.
  The page reports when the controller dropped and came back. Built:
  3,866,624 bytes, SHA-256 `4f9e9c38`.
- **F12. It restarts the Mac by itself** (N8): 90 s after the page with
  no host, through m1n1's watchdog restart, unless a host appears
  during the wait; the page says `restart in 90 s`.
- **F13. Tested in the model** (X5 to X7): with a repeater that the
  connection at power-on left out of step, A0 gets no host, A5 does
  (`drop 0 ms back 40 ms`), and the host enumerates 1209:316d; with no
  host the machine restarts 90.1 s after the page.
- **F14. On m1** the new `m1n1/boot.bin` is written and checked (`BUILD
  READY` in the worklog), with nothing restarted. **The stub is still
  the startup disk** (`bless --getBoot`), so a start now would loop
  (MR24): J5, choosing `Macintosh HD` with `Always Use`, is the one
  step at the Mac still owed. After it, a try needs a person only for a
  photo of the page (G5 to G11).

## The stops (the chain rule)

None in the model. Two findings on m1 that change the steps: the FAT
partition is `disk0s4` since the restart (it was `disk0s6` at J1), so
G7 finds it by name; and J4's one-time start was used up by the visit
without leaving macOS as the startup disk (J5).

## What was built

| Part | Where | What |
|---|---|---|
| The patch and its build | `hv/scripts/m1n1-usb-path/` | `vmlab-usb-replug.patch`; `build.sh <dir> replug` (90 s restart by default) |
| The port controller | `vmlab-hv-devices`, `apple/cd321x.rs` | `Gaid`: the reset values, `BOOT` for five reads of `MODE`, the connection away and back; the repeater's flag, in step only when the port's PHY is off at the return |
| The DWC3 | `vmlab-hv-devices`, `usb/dwc3.rs`, `usb/dwc3/device.rs` | The device half's link gated on a list of flags (the PHY's of MC6q, the repeater's) |
| The machine | `vmlab-hv-vmm`, `apple.rs`; `vmlab-hv-proto`, `machine.rs` | `apple_usb2_repeater_gate`, its check, and the gate on the port of `apple_typec_host` |

`apple_usb2_repeater_gate` is a new field of the shared
`MachineDescription` (false by default and off the wire when false);
the description literals of `vmlab` and of the hv crates got `false`.
A machine without it is as before. Marks: the repeater and its order
are E (Linux's `dwc3-apple.c`); what the J293's controller does on
`Gaid` is D, the question of the next try.

## The tests

| Test | Crate | What it shows |
|---|---|---|
| `gaid_drops_the_connection_and_its_return_puts_the_repeater_in_step_with_a_phy_that_is_off` | `vmlab-hv-devices` | X5, and that a snapshot keeps the flag and a reset clears it |
| `the_usb2_repeater_gate_needs_a_port_with_a_usb_host` | `vmlab-hv-vmm` | The check of the description |
| `apple_usb2_repeater_gate_stays_off_the_wire_when_false` | `vmlab-hv-proto` | An older description means what it meant |
| `m1n1_with_the_replug_patch_resets_the_port_controller_and_the_host_answers` | `vmlab-hv-tests`, `s1_apple` | X6, with the Mach-O of N9 in `VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG`. Not in the merge bar. Passed on helios |
| `m1n1_with_the_replug_patch_restarts_the_machine_when_no_host_comes` | `vmlab-hv-tests`, `s1_apple` | X7, the same Mach-O. Not in the merge bar. Passed on helios (the restart 90.1 s after the page) |

The MC6q test `m1n1_with_the_path_patch_finds_the_phy_bring_up_that_a_host_answers`
passed again with the DWC3's gate list.

## The handling of the files

No Apple file was downloaded, opened or handled, and no Apple binary
was disassembled or patched. The page's values stay in the worklog of
#2845. `b2857` on helios holds the m1n1 source archive, the patched
tree and its build, the compressed copy and the logs. On m1 the card
wrote `/Users/vmlab/m1n1-stub/b2857/` (the build and its transfer
files) and `m1n1/boot.bin` of `VMLABBOOT`, read `diskutil list
internal`, `bless --getBoot` and the names of the NVRAM variables, and
restarted nothing. No 26.6 volume or container and no recovery was
written.

## Questions for the operator (MC6s, card #2857)

- **Q1.** J5 at the Mac, or the factory over ssh with `sudo bless
  --mount / --setBoot --user vmlab --stdinpass` (not tested; it sets
  the startup disk of macOS 26.6 and writes no volume). Recommended: J5
  by hand, since the Mac must be in macOS anyway and the picker is the
  tested route.
- **Q2.** The first try (G9) starts the stub with the new build and
  sends `Gaid` to `hpm0` (MR25). Say when someone can watch the page,
  or allow the try with zeus's kernel log alone.
- **Q3.** R12: `usb0` was not running at the end of the MC6q page. If
  A5 finds no host either, a build that prints why
  `usb_iodev_init()` left it stopped is the next small step.

## Sources read (MC6s, card #2857)

The list of `M1N1-SETUP.md`, "Sources", for card #2857. Nothing was
copied.

# MC6t (card #2861): the page is read without a photo, three more builds find no host (a warm and a cold reset of the port controller, and the port's own debug USB, which zeus did not see either), and the next cause is the wires or a port

## The result in short

- **F15. The record works.** A build now writes its page into a file on
  `VMLABBOOT` before it restarts the Mac, and macOS reads it after
  (`vmlab-record.patch`, M1N1-SETUP.md RS1 to RS4). Every try of this
  card was read in full this way, with no photo and no hand at the Mac.
- **F16. Try 1's question is answered** (R14). The warm reset `Gaid`
  does drop and remake the connection of `hpm0` with the PHY off, and
  still no host reaches the DWC3. L8 of MC6s is not the cause, or not
  the whole cause.
- **F17. A cold reset is no better** (T3, R15): `GAID` boots the
  controller again and the result is the same.
- **F18. macOS holds the port's data restricted** while nobody is logged
  in (R16), which explains why zeus sees nothing under macOS. If the
  restriction were kept in the controller's RAM, T3 would have cleared
  it.
- **F19. T4 took the SoC out of the path.** The port controller accepted
  m1n1's own debug USB steps and put the DFU port's wires on its debug
  device for 20 s. zeus saw nothing: the overseer's reading of its
  kernel log from 09:11 to 09:19:18 UTC has firewall lines only, no USB
  connect, no new device. The operator checked the cable by hand
  afterwards: it is seated at both ends. So the next cause is the wires
  or a port (the Mac's DFU port, the cable, zeus's port 3-7), not the
  SoC's side; the hand steps are in M1N1-SETUP.md, "The causes".
- **F20. R12 of MC6s is explained** (R17): after the attempts the DWC3
  of `usb0` fails its first endpoint command for want of the PHY's
  clock, so the proxy never ran on `usb0` on any page.

USB does not work yet; `#2815` stays on hold.

## The stops (the chain rule)

| Try | Build | Cause | Result |
|---|---|---|---|
| T1 (#2857) | replug | L8 | not read |
| T2 | record (`3b741a1d`) | L8, read | `Gaid` drop 10 ms, back 170 ms, no host |
| T3 | cold (`1848b9ad`) | C10 | `GAID` drop 10 ms, back 450 ms, no host |
| T4 | kis (`3ebfb139`) | C11 | debug USB accepted for 20 s, then `GAID`; no host on the DWC3; zeus: nothing (overseer, 09:19) |

Each build restarted the Mac by itself and macOS answered ssh by 4 min
10 s after the restart.

## What was built

| Part | Where | What |
|---|---|---|
| The record | `hv/scripts/m1n1-usb-path/vmlab-record.patch`, `build.sh <dir> record` | `nvme_write`; the header check of three given blocks; m1n1's console buffer written at the wait and before the restart; with a host, 20 s of enumeration, `USB WORKS`, the record, a restart |
| A6, the cold reset | `vmlab-usb-cold.patch`, `build.sh <dir> cold` | `GAID` in place of `Gaid`, a wait of 10 s |
| A7, the debug USB | `vmlab-usb-kis.patch`, `build.sh <dir> kis` | m1n1's `enter_kis` steps on `hpm0`, 20 s held, then A6 |
| The port controller | `vmlab-hv-devices`, `apple/cd321x.rs` | `GAID` taken as `Gaid` (mark D) |

No shared interface changed. The record's block numbers and tag are the
Mac's and go to `build.sh` in its environment only.

## The tests

| Test | Crate | What it shows |
|---|---|---|
| `gaid_in_capitals_is_the_cold_reset_and_boots_the_controller_again` | `vmlab-hv-devices` | `GAID` in the model |
| `m1n1_with_the_record_patch_writes_the_page_into_the_record_file_and_restarts` | `vmlab-hv-tests`, `s1_apple` | The page in the three blocks (one gap, as on the J293), twice, the restart, and no other block of the disk changed |
| `m1n1_with_the_record_patch_writes_nothing_when_a_block_lacks_its_header` | `s1_apple` | MR28: one block without its header, and the disk is unchanged |
| `m1n1_with_the_record_patch_records_the_enumeration_of_a_host_and_restarts` | `s1_apple` | With the repeater gate the host answers at A5, gets an address, `USB WORKS` is in the record, and the Mac restarts |
| `m1n1_with_the_cold_patch_sends_gaid_in_capitals_and_the_host_answers` | `s1_apple` | A6 in the model |
| `m1n1_with_the_kis_patch_asks_for_the_debug_usb_then_resets_the_controller` | `s1_apple` | A7: the model refuses `LOCK`, nothing more of the debug USB is sent, `GAID` follows |

The `s1_apple` tests need the builds (`VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD`,
`_COLD`, `_KIS`, made with the test's own block numbers `64,66,67` and
tag) and are not in the merge bar. All passed on helios.

## The handling of the files

No Apple file was downloaded, opened or handled, and no Apple binary was
disassembled or patched. The records hold m1n1's console (register words
of the SoC's USB blocks and of the port controllers); they stay on m1
(`/Users/vmlab/m1n1-stub/b2861/*.rec`) and in the card's worklog, not in
the repo. On m1 the card wrote `/Users/vmlab/m1n1-stub/b2861/`,
`m1n1/boot.bin` and `m1n1/rec.bin` of `VMLABBOOT`, ran `bless --nextonly`
to the stub and `shutdown -r` four times, and read `ioreg`, `diskutil`
and the raw `VMLABBOOT` partition. No 26.6 volume or container and no
recovery was written; the startup disk stayed `Macintosh HD`.

## Questions for the operator (MC6t, card #2861)

- **Q6.** The next steps need a hand (M1N1-SETUP.md, "The causes"):
  the cable in another USB-A port of zeus, then the cable and the
  charger swapped between the Mac's ports, then another cable proven
  with the phone, each followed by the kis build again. Say when
  someone can do the first one. zeus's reading of T4 (the overseer,
  09:19) and the cable check (the operator, 09:2x) are already in the
  card's worklog; zeus is read over the overseer's lease.

## Sources read (MC6t, card #2861)

The list of `M1N1-SETUP.md`, "Sources", for card #2861.

# MC7h (card #2866): Y21 passes once a boot lives past kernelmanagerd's check-in. The deferred HID matches start, both interrupt endpoints open, and a key tap and a tablet move from vmlab's input path reach the guest's HID event system, shown through the agent by `HIDIdleTime`. No stop of the input path was found in the model

Card #2866, 2026-12-20. Base: `next` at `a293e4fc4`; the scratch builds
were made from `1e1d87e54` (the two commits between change the GPU and
m1n1 work only). Work folder on helios: `b2866`. The timer, the AIC, the
vCPU scheduling, the GPU firmware model and the m1n1 work are not
touched.

By V6 and MD10 this section holds names, counts and host times. No
Apple binary was read or changed (MD2, MD3). What the guest does is
read from our model's own log, from the console by counts and by words
of a list, and from the agent's exec output on helios, of which only
the number of `HIDIdleTime` left helios. No setting turns a check of
the guest off (ST5). No real USB device of helios was claimed: the
devices are the model's hub, keyboard and tablet.

## The result in short

- **J1. Y21 passes.** In each boot that lives past kernelmanagerd's
  check-in, the deferred matches of both `IOUSBHostInterface`s start.
  Run `a3`: the tablet (slot 3) takes `Configure Endpoint` at 109.28 s,
  `GET_DESCRIPTOR` of its report descriptor at 109.35 s and the doorbell
  of its interrupt endpoint at 109.42 s; the keyboard (slot 2)
  `Configure Endpoint` at 109.52 s, its report descriptor at 109.58 s,
  `SET_IDLE` at 109.63 s, `SET_PROTOCOL` at 109.64 s and
  its interrupt doorbell at 109.66 s. Every command completes with
  success. The keyboard then answers the idle rate: 4593 reports of 8
  bytes to 234.2 s. The first interrupt doorbells of both devices come
  at 98.2 s to 117.8 s in the later runs (`e3`, `e4`, `e5`, `g1`, `j1`).
- **J2. The input reaches the guest's HID driver.** vmlab's RFB input
  (`vnc.sock`) goes to the keyboard and the tablet behind the hub, and
  the guest takes every report from the interrupt endpoints at the
  time it is sent (the scratch log's resolution, 0.1 s): in `e4`, `e5`,
  `g1` and `j1` 3 or 4 tablet reports and 2 or 3 key-down and as many
  key-up reports, none left in a queue.
- **J3. The input reaches the HID event system.** Run `j1`: the agent
  answered at about 380 s, and one exec sampled `HIDIdleTime` of
  `IOHIDSystem` with `ioreg` in a loop (a sample took about 10 to 30 s
  in the loaded guest). The RFB client sent tablet moves only, then two
  key taps only 122 s later, then one tablet move 122 s after that. The
  idle time read 386.6 s and 392.1 s (no HID event since the boot),
  then fell to 17.0 s after the moves, grew to 108.0 s and fell to
  1.2 s after the key taps, grew to 117.0 s and fell to 23.2 s after
  the move. It fell nowhere else. So each tablet move and each key tap
  is an event of the HID event system, and nothing else is. One sample
  read 0.0 s between two that run on (45.9 s, then 64.5 s); it is not a
  reset and is left unexplained. `g1` sent the same input with a
  sampler whose output was lost when the run ended (the client did not
  flush its file).
- **J4. No fix was needed.** Nothing in the model of the xHCI, the hub,
  the HID devices, their DARTs or their interrupts was asked anything
  it did not answer. No commit changes code; the tests named in MC7g
  cover the path.
- **J5. Most boots still end at the timing stops first**, outside the
  USB path (#2865, MS5b): of 16 complete boots with the input devices
  (this card's runs `c1` to `j6`, the ones it stopped early not
  counted), 11 ended at S30 or S31 at 115.0 s to 158.6 s, 5 passed the
  busy window, and of those 4 reached the agent and 1 ended at S35.
  With the devices attached the busy timeout names both
  `IOUSBHostInterface`s among its leaves (`a4` to `a6`), because their
  matches wait for kernelmanagerd too.

## The stops

Times are host times of vmlab-hv from its start.

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| Y21 | no HID class request and no interrupt endpoint of the keyboard and the tablet | the kernel defers both matches until kernelmanagerd checks in | deferred to 98 s to 118 s | passes in every boot that lives past the check-in |
| S30, S31 | the 60 s busy timeout of the IOKit registry (root busy, or the `IOKit` form with its leaves) | the panic, the guest too slow for the limit | 115.0 s to 158.6 s | MS5b (#2865), not touched |
| S35 | a watchdog timeout of a user-space daemon (the words `watchdog`, `timeout`, `userspace`; `a3` named configd as the daemon with no check-ins) | the panic | 236.5 s (`a3`), 233.6 s (`g2`) | timing, for MS5b, not touched |

## Measured (task 1)

- **The harness.** The boot script of #2847 (`mboot.py`) with com2, the
  display, the model's hub, USB keyboard and tablet, as MC7g. A scratch
  build (in no commit) logged each xHCI command by kind and slot, each
  SETUP stage by request type, request, value, index and length, the
  first doorbell of each endpoint above the default one, and each
  keyboard or tablet report taken from the device's queue (the count of
  keys held, no key code). From run `d1` on, the scratch tree also had
  the MS5b flush fix (`47ce79696` of #2865) as a measurement aid, to
  remove the host-sync stalls; it is in no commit of this card.
- **The clients.** An RFB client sent pointer and key events (keysyms
  `a`, `b`, `c` and Caps Lock) on the run's `vnc.sock`, in runs `e` once
  both interrupt doorbells were logged, in runs `g` and `j` once the
  agent had answered. An agent client said hello on com2's socket and
  ran the execs; their output stayed on helios.

## The model (task 2)

Nothing was changed. The tests that cover the path are those of MC7g:
`usb::tests::a_keyboard_and_a_tablet_behind_a_hub_are_reached_by_their_route_strings`,
`tablet_class_requests_idle_and_snapshot_preserve_input`,
`interrupt_keyboard_reports_wait_for_the_endpoint_service_interval` and
`p4_enumerate_descriptors_and_receive_tablet_input` (`vmlab-hv-devices`).

## The tests

No new test: no fix was made.

## The runs

All on helios, in `b2866`, the composed disk of the card's base, a
copy-on-write copy a boot, 8 vCPUs, 8 GiB, com2, the display, the hub,
the keyboard and the tablet, the scratch build, one or two boots at a
time beside other load (load average 10 to 26).

| Run | Build | End |
|---|---|---|
| `a1`, `a2`, `a4` to `a8` | scratch | S30 or S31 at 123.0 s to 192.7 s |
| `a3` | scratch | Y21 passes (J1); S35 at 236.5 s, before the agent |
| `c1`, `c2` | scratch, input logs | S30 at 119.8 s and 140.2 s |
| `d1` | plus the flush fix | S30 at 145.7 s |
| `e1` to `e3` | plus the flush fix | S31 at 115.0 s, 127.8 s and 120.6 s (`e3` after both doorbells) |
| `e4`, `e5` | plus the flush fix | input taken (J2); the agent at about 421 s and 434 s; one `HIDIdleTime` sample each; the time limit |
| `g1` | plus the flush fix | input taken after the agent (about 441 s); the sampler's output lost |
| `g2` | plus the flush fix | S35 at 233.6 s |
| `g4`, `g6`, `j2`, `j4`, `j6` | plus the flush fix | S31 at 121.6 s, 118.4 s, 122.9 s; S30 at 120.4 s and 158.6 s |
| `j1` | plus the flush fix | the agent at about 380 s; the `HIDIdleTime` samples of J3; the time limit (1200 s) |

`a9` and `b1` to `b8` (before a pause of the card) and `e6`, `e7`,
`g3`, `g5`, `j3` and `j5` (stopped by the worker when the clients
changed) are not counted.

## Questions for the operator (MC7h)

- **Q58. The next step of the input path.** The input reaches the HID
  event system; what is left is the guest's speed (MS5b's Q1).
  Recommended: no further USB card until a boot reaches the agent
  reliably; then, if wanted, a check that a key tap reaches a window
  of the console session (a GUI login), which needs the display stack
  of MS7.

## F5 step 2, and the handling of the files

`git status --porcelain` of the card's checkout on helios was empty and
`just ci::apple-assets` passed before the work. Both are checked again
after the last commit, with the result in the card's report. The
composed disk and the disk copies stayed in `b2866` and were removed at
the end. No vmlab-hv of the work folder runs.

What left helios: vmlab-hv's own log lines (command kinds, slots, the
request types and numbers of USB 2.0 chapter 9 and HID 1.11, report
counts), counts and host times, the class names of the deferral lines
and the busy leaves, which words of a list the panic lines hold and
their lengths, the agent's feature list (our protocol), exec exit codes
and byte counts, and the numbers of `HIDIdleTime`. No console line and
no exec output was printed whole.

## Sources read (MC7h)

`MC6-REPORT.md` (MC7g), `MS5-REPORT.md` and the worklog of #2865
(MS5b) of this repo, `usb/xhci.rs`, `usb/hub.rs`, `usb/keyboard.rs`,
`usb/tablet.rs`, `apple.rs` (the input devices behind the hub). The USB
2.0 specification (chapter 9), the HID 1.11 specification and the RFB
protocol (RFC 6143). Our model's logs, the guest's console and the
agent's exec output, on helios. Nothing was copied.

# MC6u (card #2863): the USB-A cable carried no data; on a USB-C to USB-C cable the port controller turns data host in power state 0 and rejects SWUF; kept out of power state 0, m1n1's own USB path works: USB WORKS on usb0

Card #2863, 2026-12-20. Base: `next` at `a293e4fc4` (merged). The method,
the tries `T5` to `T7`, the causes `C13` and `C14` and the proxy setup
are in `M1N1-SETUP.md`, section "The wire, the data role, and USB WORKS".

## The result in short

- **F21. The old wire carried no data.** The DFU test (the operator and
  the overseer) found no device on zeus over the USB-A to USB-C cable
  at zeus port 3-7, not even a phone; over a USB-C to USB-C cable to
  zeus usb 3-6 zeus enumerated the Mac in DFU mode. Tries 1 to 4 of
  #2857 and #2861 had no working wire.
- **F22. On the USB-C to USB-C cable the data role flips** (T5, the
  overseer's run of the kis build): `hpm0` is the USB 2.0 device before
  m1n1, and the data host right after `usb_init()` takes its controller
  to the system power state 0. The attempts are gated on the device
  role, so none ran.
- **F23. `SWUF` is rejected** (T6, the swuf build): the role step's
  swap and three more were answered "rejected"; the port stayed the
  data host.
- **F24. USB WORKS** (T7, the nos0 build, SHA-256 `4ef05eb4`): with
  `hpm0` left out of power state 0 the port stays the device, A0 (m1n1
  v1.9.9's own bring-up) got a bus reset from zeus at once, zeus gave
  the device an address, and the record says `vmlab: USB WORKS on
  usb0`. The Mac came back to macOS by itself.
- **F25. The conclusions of MC6s and MC6t on the Mac are withdrawn**
  (L8, C10, C11): they came from tries with no wire. None of A1 to A7 is
  needed.

`#2815` (the SEP trace) can come off hold: what it needs first is a
proxy build that stays (the nos0 change without the record and the
restart), and a zeus lease to run the proxy client.

## The stops (the chain rule)

| Try | Build | Cause | Result |
|---|---|---|---|
| T5 (overseer) | kis (`3ebfb139`) | the new wire | data host after `usb_init()`, no attempt |
| T6 | swuf (`b35a5d6a`) | C13 | `SWUF` rejected four times, no attempt |
| T7 | nos0 (`4ef05eb4`) | C14 | host at A0, address given, `USB WORKS on usb0` |

A first nos0 build (`85e27798`) lacked the build configuration in
`usb.c`, so its change had no effect; the model test caught it, and it
never ran on the Mac.

## What was built

| Part | Where | What |
|---|---|---|
| The swuf watch | `hv/scripts/m1n1-usb-path/vmlab-usb-swuf.patch`, `build.sh <dir> swuf` | the record build with 3 s of watching `hpm0`'s data role before the gate, `SWUF` sent at most three times when the port has a USB 2.0 connection without the device role, and `ds0`, `swuf`, `res` and `flips` on the page |
| C14 | `vmlab-usb-nos0.patch`, `build.sh <dir> nos0` | the swuf build with `usb_init()` leaving `hpm0` out of `SSPS` |

No shared interface changed. The record's block numbers and tag are the
Mac's and go to `build.sh` in its environment only.

## The tests

| Test | Crate | What it shows |
|---|---|---|
| `m1n1_with_the_swuf_patch_watches_the_data_role_then_runs_the_attempts` | `vmlab-hv-tests`, `s1_apple` | In the model the port stays the device after the role step: the watch sends no `SWUF`, and the host answers at A5 as in the record build |
| `m1n1_with_the_nos0_patch_leaves_hpm0_out_of_power_state_0` | `s1_apple` | `SSPS` goes to `hpm1` only, and the host still answers |

They need the builds (`VMLAB_HV_TEST_APPLE_M1N1_USB_SWUF`, `_NOS0`, made
with the test's block numbers `64,66,67` and tag) and are not in the
merge bar. Both passed on helios. The model has no controller that turns
data host in power state 0, so T6 and T7 are measured on the Mac only.

## The handling of the files

No Apple file was opened or handled, and no Apple binary was
disassembled or patched. The records hold m1n1's console; they stay on
m1 and in the card's worklog. On m1 the card wrote
`/Users/vmlab/m1n1-stub/b2863/`, `m1n1/boot.bin` and `m1n1/rec.bin` of
`VMLABBOOT`, ran `bless --nextonly` to the stub and `shutdown -r`, and
read `ioreg`, `diskutil` and `VMLABBOOT` read-only. No 26.6 volume or
container and no recovery was written; `bless --getBoot` named
`Macintosh HD` before each try. The DFU device's serial string is not
written anywhere.

## Questions for the operator (MC6u, card #2863)

- **Q8.** A read-only zeus lease for the next worker on #2815, to read
  the m1n1 device on zeus (`lsusb`, `ls /dev/ttyACM*`) and run the proxy
  client; this card had none and read T7 from the m1n1 side.

# MC12h (card #2815): the real SEP under the m1n1 hypervisor. macOS 13.7.8 reaches its login window, the SEP speaks 600 messages on twelve endpoints, and the list of requests that the SEP model must answer

Card #2815, 2026-12-21. The trace of the real SEP that the operator's
answer O1 to Q1 of MC12f asks for (MQ9, MQ11): macOS 13.7.8 (the
volume `vmlab-ventura` of the Mac `m1`) booted under the m1n1 v1.9.9
hypervisor, driven from zeus over m1n1's USB proxy (MC6u), with every
access to the SEP's mailbox page and to the PMP's mailbox taken in sync
mode. How the boot was made to work (a panic and a trapped `msr` of the
hypervisor's own setup, both fixed in the run tooling) is in
`M1N1-SETUP.md`, section MC12h, H7 to H11. By Q35 = O2, V6 and MD10 this
section holds endpoint numbers, endpoint names as the discovery
announces them, message types, directions, counts, host times and
offsets only: no data word, no payload byte, no key, no identity value.
The raw logs stay in the work folder on zeus.

The fields are those of the model's `sep.rs` (T1, T2, T4): the endpoint
in bits 7 to 0, a tag in bits 15 to 8, the type in bits 23 to 16, a
parameter in bits 31 to 24 and data in bits 63 to 32. `>` is a message
of the AP to the SEP, `<` one of the SEP to the AP. Times are seconds
after the first SEP message, on the host, with every mailbox access
trapped, so they are stretched against a boot without the hypervisor.

## The result in short

- R1. **The trace is taken**: one boot of 13.7.8 to its login window
  (run 6, 08:59 UTC; ssh to the guest at five minutes showed
  `loginwindow` running), 2,113 accesses of the SEP's mailbox, 600
  messages over 372 s, and the PMP page of #2871 at `Configure_Ack` and
  again at the end.
- R2. **Twelve endpoints are announced**, in two waves: `hibe`, `stac`,
  `cntl`, `xars`, `xarm`, `pnon`, `hdcp` at 1.49 s, after the answer to
  boot IMG4; `sbio`, `skdl`, `sse `, `scrd` at 3.63 s to 3.66 s and
  `sks ` at 4.06 s, after the xART manager's first exchanges. Nine of
  them carry traffic; `xars`, `sse ` and `hibe` carry none in this boot.
- R3. **The key store (`sks `, endpoint 0x12) is the largest service**:
  104 requests of 14 kinds, each answered, plus 6 messages the SEP sends
  by itself. Its layout differs from the other endpoints' (T9).
- R4. **The model differs from the real SEP** in the order of the boot
  conversation, the second wave of the discovery, the set-up of eight
  endpoints rather than three, and every service; the list in "The
  requests that the SEP model must answer" has each step, and "The cards
  that follow" the work.

## The trace (T)

- T1. **The boot conversation** (endpoints 0xff and 0xfe, 0 s to
  1.11 s), in order: `>` 0x1b, `<` 0x7f; `>` 0x02, `<` 0x66; `>` 0x05,
  `<` 0x69; `>` 0x02, `<` 0xd2, `<` 0x66; `>` 0x06 (boot IMG4);
  `>` 0x1c on endpoint 0xfe (the shared memory); `<` 0x6a. The
  invalidation of the HMAC (0x1b and 0x7f) is the first message of the
  boot, not the last step of the lockdown as on the model with 13.5
  (MC6g). The shared memory goes on endpoint 0xfe with the type 0x1c,
  where Linux uses 0x18 and the 13.5 kernel on the model 0x14.
- T2. **The discovery** (endpoint 0xfd, 24 messages): for each endpoint
  the type 0 (the name, the endpoint as the parameter) at once followed
  by the type 1 (started), in the order of R2. There is no third type.
- T3. **The control endpoint** (`cntl`, 0x00): right after the first
  wave the SEP sends `<` 0x0d (the system is up, the model's
  `CONTROL_ALIVE`) and `<` 0x29; then the AP sends `>` 0x14, answered
  `<` 0x01, and `<` 0x10 comes once with the first set-up. Before the
  first message to each of eight endpoints the AP sets up its buffers
  with `>` 0x04, 0x02, 0x05, 0x03, each answered `<` 0x01, in this
  order of endpoints: `hdcp` 1.75 s, `xarm` 1.85 s, `stac` 1.87 s,
  `skdl` 3.68 s, `sbio` 3.71 s, `sks ` 4.07 s, `scrd` 6.00 s, `pnon`
  6.94 s. 32 set-up requests, 33 acknowledgements.
- T4. **HDCP** (`hdcp`, 0x0e, 1.78 s to 1.83 s): eight requests
  `>` 0x00; the first is answered `<` 0x00, the seven others `<` 0x08.
- T5. **The trusted accessory endpoint** (`stac`, 0x18): `>` 0x0f is
  returned as it is (the model's `STAC_PING`), then `>` 0x0b at 1.92 s,
  answered `<` 0x0b only at 3.76 s, after the xART manager has fetched.
- T6. **The xART manager** (`xarm`, 0x13, 1.52 s to 7.02 s; the xART
  and its gigalocker). The SEP sends `<` 0x0e once by itself (1.52 s,
  before the control's `alive`). From 3.25 s the AP sends `>` 0x00 (a
  fetch request in the model's table) 20 times, and the SEP answers
  with `<` 0x05 (done) 15 times, `<` 0x00 twice, `<` 0x13 once and
  `<` 0x07 (an error) once. The SEP also sends `<` 0x1d five times at
  3.63 s to 3.66 s, among the four names `sbio`, `skdl`, `sse `,
  `scrd` of the second wave, and the AP sends `>` 0x16 five times
  between 3.64 s and 3.75 s. `xars` (0x10) is announced and never
  used.
- T7. **`skdl`** (0x17): the AP
  sends `>` 0x01 at 3.74 s, the SEP answers `<` 0x01 at 4.06 s, then
  `>` 0x06 and `<` 0x06.
- T8. **Secure biometrics** (`sbio`, 0x08, 7.56 s to 8.99 s): 60
  requests of 29 types, each answered with the type of its request, and
  one `<` 0x00 that nobody asked for. The types and their counts: 0x01
  2, 0x15 2, 0x16 2, 0x17 2, 0x18 2, 0x19 1, 0x1f 2, 0x28 1, 0x2b 2,
  0x2d 1, 0x31 3, 0x32 3, 0x33 1, 0x36 1, 0x39 1, 0x42 2, 0x48 1, 0x5b
  4, 0x5c 2, 0x5d 2, 0x5f 4, 0x63 5, 0x6a 2, 0x6b 3, 0x6e 1, 0x6f 1,
  0x73 1, 0x79 3, 0x7c 3. The run from 0x17 to 0x1f comes twice.
- T9. **The key store** (`sks `, 0x12, 4.10 s to 372 s). In this
  endpoint the second byte is the command (the reply has it with bit 7
  set), the third byte a sequence number that rises by one per request
  and is the same in its reply, and the fourth byte of the reply its
  status (0 for success). The 14 commands, with their requests and the
  status of their replies: 0x48 31 (all 0), 0x04 25 (all 0xfd), 0x19
  12 (all 0xfd), 0x41 7 (5 0, 2 0xfb), 0x32 6 (0), 0x47 5 (0), 0x10 5
  (4 0, 1 0xfe), 0x45 4 (3 0xfe, 1 0xed), 0x22 3 (0), 0x44 2 (0), 0x4d
  1 (0), 0x2a 1 (0), 0x0a 1 (0xff), 0x09 1 (0). The SEP sends six
  messages by itself with the command 0 (four with status 1, one with
  0) or 0x09.
  The order, as runs of one command: 0x4d, 0x2a, 0x22 x2, 0x0a, 0x32,
  0x48 x3 (4.10 s to 4.17 s); 0x41, 0x48, 0x47, 0x10 x2 (4.78 s); then
  to 9.2 s 0x48 and 0x32 alternate several times, and the group 0x41,
  0x48, 0x47, a message of the SEP, then 0x10 comes three times (6.79 s
  to 7.33 s); 0x22 once;
  the first 0x04 and 0x19 at 7.33 s and 7.93 s; 0x44 x2, 0x41 x2 (0xfb)
  and 0x19 x4 at 8.9 s to 9.2 s. From 41 s on 0x04 comes about every
  30 s. At 124 s and 312 s two bursts: 0x19, 0x04 and 0x45 (0xfe) at
  124 s, 0x48 at 135 s, 0x09 at 145 s; 0x41, three messages of the SEP,
  0x19 x6 and 0x04 x6, 0x48 and 0x45 (0xed) at 312 s.
  The guest's console names the same kind of work in the key store's
  driver: the data volume's mapping (four times), a command answered 0
  (four times), and refusals of its user client to processes that ask
  with no user session, as a login window has none.
- T10. **The credential manager** (`scrd`, 0x0a, 6.02 s to 9.90 s): 24
  requests (`>` 0x08 2, 0x09 5, 0x0c 8, 0x17 1, 0x18 5, 0x42 2, 0x55 1)
  and 24 messages of the SEP (`<` 0x00 10, 0x01 6, 0x15 4, 0x43 1, 0xb0
  3).
- T11. **The boot policy** (`pnon`, 0x15, 6.96 s to 11.09 s): 19
  requests (`>` 0x20 10, 0x24 1, 0x28 1, 0x30 7) and 19 messages of the
  SEP (`<` 0x20 2, 0x24 3, 0x50 14).
- T12. **The PMP page of #2871** (its O3, the layout only): the page
  that `Configure_Ack` names, read at the acknowledgement (93 nonzero
  words) and at the end (126): +0x0 is zero both times; of +0x400 to
  +0x413 the words at +0x400 and +0x410 are nonzero, +0x404 to +0x40f
  zero; +0x800 to +0x80f nonzero; +0xa00 to +0xa03 zero, so +0xa02 is
  0. The nonzero words of the first read lie at +0x20 to +0xab, +0x400
  to +0x557, +0x800 to +0x80f, +0x848 to +0x957, +0xa38 to +0xa57 and
  +0xb0c to +0xc0b; between the two reads only words in +0x8 to +0xaf,
  +0x208 to +0x21f, +0x270 to +0x2a7 changed. The `Configure` message's
  value is an I/O address through `dart-pmp`, not a page number: read
  as an address it gives 64 KiB (1,063 nonzero words, of which only
  +0x43b0 to +0x444f changed by the end), read as a page it faults. The
  PMP mailbox had 352 messages on endpoint 0x20, among them 153 of the
  type 0x20f and 72 pairs 0x204 and 0x205 (the type as bits 44 to 56 of
  the message, as `pmp_trace.py` reads it).

## The requests that the SEP model must answer

In the order of the trace. Each step names the request, the answer the
real SEP gave, and what the model does today (`sep.rs` at `next`).

1. `>` 0xff 0x1b (HMAC invalidation) as the first message: `<` 0x7f.
   The model answers it in every stage, so the order needs no change.
2. `>` 0xff 0x02 (status): `<` 0x66. Model: the same.
3. `>` 0xff 0x05 (boot TZ0): `<` 0x69. Model: `<` 0x69 then `<` 0xd2
   at once. The real SEP sends 0xd2 only after the next status request,
   followed by a second 0x66.
4. `>` 0xff 0x02: `<` 0xd2, `<` 0x66. Model: `<` 0x66.
5. `>` 0xff 0x06 (boot IMG4) and `>` 0xfe 0x1c (shared memory): `<`
   0x6a. Model: takes 0x18 and 0x14, not 0x1c (the 13.5 kernel on the
   model sends 0x14; 13.7.8 sends 0x1c).
6. The discovery of the first wave, the type 0 and the type 1 per
   endpoint: `hibe`, `stac`, `cntl`, `xars`, `xarm`, `pnon`, `hdcp`.
   Model: announces every endpoint with a name in one wave.
7. `<` 0x13 0x0e, then `<` 0x00 0x0d (alive) and `<` 0x00 0x29.
   Model: sends 0x0d only.
8. `>` 0x00 0x14: `<` 0x01. Model: no answer (a log line).
9. The set-up of `hdcp`, `xarm`, `stac` (four requests each, each `<`
   0x01). Model: answers the four set-up requests on any endpoint.
10. `hdcp`: eight `>` 0x00, answered `<` 0x08 (seven) and `<` 0x00
    (one). Model: no answer.
11. `stac`: `>` 0x0f returned; `>` 0x0b answered `<` 0x0b after the
    xART fetch. Model: answers 0x0f only.
12. `xarm`: the SEP's `<` 0x0e at the start; the AP's 20 fetch
    requests `>` 0x00, answered 0x05, 0x00, 0x13 or 0x07 as in T6; the
    five `<` 0x1d among the names of the second wave, and the AP's five
    `>` 0x16. Model: answers nothing on `xarm`.
13. The second wave: `sbio`, `skdl`, `sse `, `scrd` (among the five
    0x1d of `xarm`), then `sks ` after more `xarm` fetches.
14. The set-up of `skdl`, `sbio`, `sks `, `scrd`, `pnon`, each before
    its first request.
15. `skdl`: `>` 0x01, `<` 0x01; `>` 0x06, `<` 0x06.
16. `sks `: the 104 requests of T9, each answered with its command
    and bit 7, the same sequence number and a status.
17. `scrd`: the 24 requests of T10.
18. `pnon`: the 19 requests of T11.
19. `sbio`: the 60 requests of T8, each answered with its own type.
20. `sks ` again from 41 s: 0x04 about every 30 s, and the bursts of
    124 s and 312 s.

The trace gives the order, the types, the counts and the statuses. It
does not give what a request carries or what an answer must carry: the
data words and the out-of-line buffers were not read out (Q35 = O2).

## The cards that follow (for the leader to file)

- K1. **The boot conversation and the discovery of 13.7.8** (steps 1
  to 9, 13 and 14): the order of 0xd2, the shared memory's 0x1c, the
  discovery in two waves with the second after the xART fetch, the
  control's 0x29 and its answer to 0x14. It needs the model's kernel
  version decided first: the model boots 13.5 and the trace is of
  13.7.8 (K7).
- K2. **The xART manager and its storage** (step 12): the fetch
  conversation on `xarm` and the five 0x1d around the second wave.
  The model must keep the xART's store per machine (MQ6 = O1). It
  needs the content of the fetch, which this trace does not have (K7).
- K3. **The key store** (steps 16 and 20): the 14 commands of `sks `
  with the trace's statuses, the sequence byte and the six messages of
  the SEP, so that the data volume mounts and the data protection
  starts. The largest card; it needs the formats of the requests (K7).
- K4. **The small services** (steps 10, 11, 15): `hdcp`'s eight
  requests, `stac`'s 0x0b and `skdl`'s two pairs, answered with the
  trace's types.
- K5. **The boot policy, the credential manager and secure
  biometrics** (steps 17 to 19): `pnon`, `scrd` and `sbio` with the
  trace's types and counts. `pnon` first: kernelmanagerd waits on it
  (MC12o, S30).
- K6. **The m1n1 hypervisor fixes as a patch** (H9, H10 of
  `M1N1-SETUP.md`): the guest's `phys_base` below m1n1 with iBoot's
  data mapped through, the shadow of a trapped `msr` that m1n1 cannot
  pass, and no disassembly in the context print, in the repo beside the
  proxy build, so that the next trace runs from the repo.
- K7. **A question for the operator**: the model needs what the
  requests carry (K2, K3). Q35 = O2 keeps payload bytes on zeus and
  helios. The options are a second trace whose summary gives the
  structure of each request's data and buffers (lengths, which words
  are constant, which are addresses) and no value, or a run of the
  model against the trace's order with the kernel's own logs as the
  only check.

## The handling of the files

The 13.7.8 kernel collection went from m1 to zeus as before (Q11, P3 of
`M1N1-SETUP.md`), SHA-256 equal on both sides, the copy on m1 removed;
it and its two unpacked forms were removed from zeus at the end. The raw
logs (the mailbox accesses, the hypervisor's log, the guest's console,
the PMP pages) stay in `/home/wil/b2815/raw*` on zeus and left it for no
other machine; only the summaries above came into the session. No
Apple binary was disassembled or patched. The guest's console was read
for the panic line, the names at the start of its lines and the counts
of its key store lines. The panic's address was compared with the
hypervisor's layout on zeus, and only the result came out. No 26.6
volume was written; `bless --nextonly` to `vmlab-ventura` before each
run, and macOS 26.6 started after each.

## Sources read (MC12h)

m1n1 v1.9.9 and its main branch at `1c6e5d8` (MIT):
`proxyclient/m1n1/hv/__init__.py` (`load_raw`, `handle_msr`,
`handle_impdef`, `bt`), `proxyclient/tools/run_guest.py`,
`proxyclient/m1n1/adt.py`, `proxyclient/m1n1/proxyutils.py`,
`src/heapblock.c`, `src/cpu_regs.h` (the CTRR register names). XNU
8796.141.3 (open source), `osfmk/arm64/arm_vm_init.c` (`phystokv`).
`sep.rs` of this repo and MC12g and MC12o of this report. Nothing was
copied.

# MC12q (card #2907): the SEP model answers in the order and with the types of the real SEP's trace (MC12h); the answer of the kext deny list is left out because it holds a driver start, and 5 of 5 boots reach the agent

Card #2907, 2026-12-21. Base: `next` at `1f6336f6f`. The list "The
requests that the SEP model must answer" of MC12h (card #2815, read
from that branch's checkout on helios, as it is not yet on `next`) gives
the requests, and this card made `sep.rs` answer them where the trace
gives enough. Work folder on helios: `b2907`; the pairs of request and
reply were read from the raw trace on zeus by our own scripts in
`/home/wil/b2907`, which print endpoint numbers, tags, types, counts,
orders and yes or no answers only (Q35 = O2). By V6 and MD10 this
section holds those, host times and the model's own log. No data word of
the trace is in it or in the code.

## The result in short

- R1. **The premise of the card differs in two points.** Helios has only
  the 13.5 restore image (`apple-assets/macos/13.5`), so the boots ran
  the 13.5 composed disk, whose kernel is not the kernel of the trace.
  The operator allowed a download of the 13.7.8 (22H730) restore image
  (worklog, 10:44), but Apple published no restore image of it: for the
  J293, the J274 and the J313 the newest macOS 13 restore image that
  api.ipsw.me lists is 13.6 (22G120), Apple's macOS restore image feed
  on `mesu.apple.com` and its software update catalog have no build
  22H730, and the 13.7.8 of the trace was installed on `m1` from
  `Install macOS Ventura.app`, not from a restore image (`M1N1-SETUP.md`,
  "The install of macOS 13.7.8 (I)"). The composer takes a restore
  image only (Q2). The operator chose O1 of Q2 (2026-12-21): the 13.7.8
  disk is made from the installer on `m1` by card #2911, and this card
  is judged on 13.5 (the leader's hand-off of 2026-12-21). R6 lists the
  answers of the trace that the 13.5 boots do not exercise. And S24 and
  S27 are fixed on `next` (MC12l, MC12k), and MS5e reached the agent 20
  of 20.
- R2. **5 of 5 boots reach the agent** (r1 to r5, the tip `f1b162634`,
  8 vCPUs, 8 GiB, no display, no `gpu`, one at a time): `hello` at
  237.0 s to 277.0 s (median 246.6 s), `/bin/echo` exits 0 in each, no
  panic line. S24 and S27 do not come. MS5e had 181.6 s to 248.5 s (median
  216.0 s) at a host load of 3 to 9; this card's boots ran at 10 to 13,
  and the baseline of `next` (n1, alone, load 14 to 16) had no agent by
  330 s.
- R3. **The model now follows the trace** in the boot conversation (the
  0xd2 after the next get status, the shared memory as 0x1c), the
  discovery (twelve names in two waves, each name at once followed by
  its start, the sizes of the trace), the control endpoint (0x0d and
  0x29, the answer to 0x14, the 0x10 of the first set-up), the xART
  manager's first message, and an answer of the trace's type to each
  request of `hdcp`, `stac`, `sbio`, `scrd`, `pnon` and `sks `.
- R4. **One answer is left out (D3):** the kext deny list's echo of
  0x01, which the real SEP sends, holds a driver start of the 13.5 kernel
  without end, and the boot panics with the IOKit busy timeout at about
  110 s (e1, i1). Without it (j1, k1, r1 to r5) the boot reaches the
  agent.
- R5. **The services answer, and the kernel does not go on as with the
  real SEP**, because the answers carry no data (F4). The kernel needs
  what the answers carry (K7 of MC12h).
- R6. **What the 13.5 boots do not exercise** (from the model's log of
  r1 to r5, below). These answers are tested by the unit tests of D1
  only, until the 13.7.8 boots of #2911:
  - the shared memory as 0x1c: the 13.5 kernel sends 0x14;
  - the kext deny list: D3 is measured on 13.5 only, so whether the
    13.7.8 kernel needs the echo of 0x01 that the real SEP sends is open;
  - `hdcp`: requests 2 to 8 of T4 (13.5 sends one);
  - `scrd`: 0x17, 0x18, 0x42 and 0x55 of T10 (13.5 sends 0x08, 0x09 and
    0x0c);
  - `pnon`: 0x24, 0x28 and 0x30 of T11 (13.5 sends only 0x20);
  - `sks `: 8 of the 14 commands of T9, among them 0x48, 0x32 and 0x41
    (13.5 sends 6);
  - `sbio`: all 29 types of T8 (13.5 sends no request);
  - `xarm`: only its first message is modelled (D2), and 13.5 answers it.
  Some of these may stay away on 13.7.8 too, because the answers carry
  no data (R5).

## What the trace gives beyond the list (F)

Read on zeus from `b2815/raw/sep-mmio.jsonl` (run 6 of MC12h):

- F1. Every reply of the SEP keeps the tag of its request, except
  HDCP's, whose replies have tag 0, and the xART manager, where the SEP
  sends and the AP answers with the type 0 and the SEP's tag: the SEP
  leads that conversation (tags 1 to 0x14).
- F2. The 0xd2 of the boot ROM has tag 0. The control endpoint's 0x0d,
  0x29 and 0x10 have tag, parameter and data 0. The xART manager's 0x0e
  has tag 2 and data 0.
- F3. The sizes of the discovery's start message: 0 for `cntl`, T1's
  0x2020202 for `xars`, `xarm` and `stac`, T1's 0x1010101 for `hibe`,
  `sse `, `hdcp`, `sbio`, `scrd` and `skdl`, and two sizes T1 does not
  list: 2, 1, 2, 1 pages for `sks ` and 5, 5, 7, 7 for `pnon`.
- F4. Where the trace has data: the answer to the control's 0x14 has a
  small nonzero word; HDCP's first answer has one; every successful
  answer of `sks ` has a word of at least 0x10000, every failed one 0.
  `sbio`, `scrd` and `pnon` answer with data 0. The model's answers have
  data 0 throughout (mark D).
- F5. Answers by type: `pnon` 0x20 to 0x50, 0x24 to 0x20, 0x28 to 0x24,
  0x30 to 0x50 (4 of 7; the others 0x24 and 0x20); `scrd` 0x08 to 0x00
  (one of two; the other 0x43), 0x09 to 0x01, 0x0c to 0x15 (4 of 8; 3
  0x00, 1 0x01), 0x17 and 0x18 to 0x00, 0x42 and 0x55 to 0xb0. `sbio`
  answers each type with its own. Where the trace has more than one
  answer to a type the model gives the most frequent one (mark D).

## The changes (`sep.rs`; the tests in `sep/tests.rs`)

- D1. `4d991b5b7` and `35b119dc4`: the order and types of MC12h items 1 to
  19, as R3 says, each with a test written from the trace's structure:
  `the_conversation_of_the_13_7_8_kernel_follows_the_real_seps_order`
  (the 12 messages of T1), the table `TRACE_INTO_SYSTEM` (the 27
  messages after the answer to boot IMG4),
  `the_discovery_names_the_twelve_endpoints_of_the_trace`,
  `the_discovery_says_that_each_named_endpoint_has_started` (F3),
  `the_control_endpoint_answers_the_set_up_of_an_endpoints_buffers`
  (32 requests and 33 messages of T3, the trace's order of endpoints),
  `hdcp_answers_its_eight_requests_as_the_trace_does` (T4),
  `secure_biometrics_answers_each_request_with_its_own_type` (T8, 29
  types, 60 requests),
  `the_credential_manager_and_the_boot_policy_answer_by_type` (T10,
  T11) and
  `the_key_store_answers_each_command_with_its_sequence_and_status`
  (T9, 14 commands, 104 requests, the first 14 in the trace's order).
- D2. Not modelled: the xART manager's fetch after its first message (the
  SEP leads it with data the trace does not have, K2), the second wave's
  wait for that fetch (the model names the second wave at once), and the
  six messages the key store sends by itself.
- D3. `f1b162634`: the kext deny list gets no answer (R4), test
  `the_trusted_accessory_returns_its_requests_and_the_kext_deny_list_gets_none`.

## The runs

The 13.5 disk composed on helios from the branch (the checker: 0
violations), a copy-on-write copy a boot, 8 vCPUs, 8 GiB, `com2`, no
display, no `gpu`. The client of MS5e says `hello` from 8 s and runs
`/bin/echo`. Scratch switches of the model (never committed) for the
bisection. Times are host seconds from the start of vmlab-hv.

| Run | Model | Alone | End |
|---|---|---|---|
| a1 | D1 (`35b119dc4`) | yes | no agent by 330 s, no panic, 5,240 console lines |
| n1 | `next` at `5ae1bbd97` | yes | no agent by 330 s, no panic, 6,664 console lines (load 14 to 16) |
| c1, c2, d1, d2 | D1 with parts off | two at a time | IOKit busy timeout at 116 to 129 s; not comparable |
| e1 | D1, the old 7 names, no service answers | yes | IOKit busy timeout, 109.6 s |
| f1 | e1 without stac 0x0b, the skdl echo, the 0x14 answer, 0x10, 0x29, the xART 0x0e | yes | agent at 261.3 s |
| g1, h1 | e1 without (stac 0x0b, skdl, 0x14), without (skdl, 0x14) | yes | no panic at 200 s and 170 s, stopped |
| i1 | e1 without the 0x14 answer | yes | IOKit busy timeout, 102.6 s |
| j1 | e1 without the skdl echo | yes | agent at 248.2 s |
| k1 | D1 without the skdl echo | yes | agent at 226.9 s |
| r1 | D3 (`f1b162634`) | yes | agent at 277.0 s, exit 0, no panic |
| r2 | D3 | yes | agent at 244.8 s, exit 0, no panic |
| r3 | D3 | yes | agent at 237.0 s, exit 0, no panic |
| r4 | D3 | yes | agent at 254.5 s, exit 0, no panic |
| r5 | D3 | yes | agent at 246.6 s, exit 0, no panic |

## The SEP's endpoints in r1 to r5 (the model's log)

The same in each run but the counts of `sks ` and `pnon`:

- The boot ROM: 0x1b, 0x02 twice, 0x05, 0x06, each answered; the shared
  memory as 0x14 (the 13.5 kernel), answered with 0x6a.
- The control endpoint: 0x14 answered, 8 set-ups of 4 requests, each
  answered.
- `stac`: 0x0f and 0x0b, answered. `skdl`: 0x01, no answer (D3).
  `xarm`: the AP's answer to the SEP's 0x0e, one message, taken.
- `hdcp`: one request, answered with 0x00; no second request.
- `scrd`: 0x08, 0x09, 0x0c, answered; no fourth.
- `pnon`: 0x20 15 or 16 times, each answered with 0x50; never 0x28 or
  0x30 as in the trace.
- `sks `: 9 to 12 requests of the commands 0x4d, 0x2a, 0x22, 0x04, 0x44
  and 0x19, each answered; never 0x48, 0x32 or 0x41, which come early in
  the trace.
- `sbio`: no request.

So with answers of the right type and no data the kernel's clients stop
or ask again where the trace's AP went on. That is K7 of MC12h.

## For the operator

- **Q1 (K7 of MC12h).** The services need what the answers carry: the
  data word of the control's 0x14, of HDCP's first answer, of each
  successful `sks ` answer, the out-of-line buffers, and the xART
  fetch. The trace of Q35 = O2 has none of it. The options are those of
  K7: a second trace whose summary gives the structure of each answer's
  data and buffers (lengths, which words are constant, which are
  addresses), with no value; or the model as it stands, with the
  kernel's own logs as the only check.
- **Q2 (answered).** No restore image of 13.7.8 exists to download
  (R1). The options were: O1, take the 13.7.8 boot files and system from
  the installer on `m1` to helios and give the composer a reader of the
  installer's format; O2, compose 13.6 (22G120); O3, keep 13.5. The
  operator chose O1 (2026-12-21). It is card #2911, and the 13.7.8 boots
  of this model follow there, with the answers of R6.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `35b119dc4`, the
  clean checkout's `git status --porcelain` empty. After the work: exit
  0 at `a6c94795a`, `git status --porcelain` empty.
- The composed disk, the boot set, the runs and their logs stayed in
  `b2907` on helios and are removed at the end; no VM of the card is
  left. The raw trace stayed in `b2815` on zeus; only the summaries of
  F1 to F5 left it.
- No Apple binary was read for code, disassembled or patched (MD2, MD3),
  and no setting turns a check of the guest off (ST5).

## Sources read (MC12q)

None outside the repo: `sep.rs`, sections MC12g, MC12l, MC12o and MS5e
of the reports, MC12h on the branch of card #2815, and the trace's
structure through our own scripts.

# MC12r (card #2911): a 13.7.8 disk composed on helios from the Ventura install on m1. All three boots reach the agent, with no stop

Card #2911, 2026-12-21, Q2 of #2907 = O1. Base: `next` at `5ae1bbd97`.
Work folder on helios: `b2911`. By Q35 = O2, V6 and MD10 this section
holds names, counts, sizes and host times only: no digest, no identity
value, no part number of an Apple file, no byte or string of one. Apple
publishes no restore image of 13.7.8, so the composer now also reads an
**install folder**: the files of a version taken from its installer and
from a system that installer installed.

## The result in short

- R1. **The map** (task 1): of the five things the composer reads from
  the 13.5 restore image, the installer app on m1 holds the boot set and
  the root hash file; the system volume and the OS cryptex exist only in
  the installed `vmlab-ventura` (M1 to M5).
- R2. **The copy** (task 2): `/home/vmlab/apple-assets/macos/13.7.8` on
  helios holds the seven files of an install folder and their
  `SHA256SUMS`, read-only, beside `13.5`, which is unchanged. Each file
  taken as a file is equal on helios to the digest m1 took of its source.
- R3. **The reader and the selector** (task 3): `template::macos`'s
  `Version` (13.5, the default, or 13.7.8; `VMLAB_MACOS_VERSION` in the
  tests), `InstallFolder` and `compose_install`/`prepare_install`, with
  four unit tests on made-up files.
- R4. **The disk** (task 4): composed on helios in 296 s, 48 GiB, the
  checker of MC12a accepts it (0 violations), 18 cache files of the OS
  cryptex on the system volume (10.9 GB), the four DriverKit ones among
  them.
- R5. **The boots**: three boots, 8 vCPUs, 8 GiB, `com2`, no display and
  no `gpu`. Each reaches the agent: hello at 241.9 s, 185.0 s and 194.8 s
  after the start of the boot, `ps` through the agent counts 142, 137
  and 133 processes, and no boot writes a panic line (r1 to 900 s, r2
  and r3 to 600 s). No stop was found.

## The map (task 1)

| | What the composer reads | 13.5: the restore image | 13.7.8: the source on m1 |
|---|---|---|---|
| M1 | The boot set of the J274 (kernel file, device tree, static trust cache, SEP firmware) | members of the IPSW | `AssetData/boot` of the zip in the installer's `SharedSupport.dmg`: the same four members of the J274's build identity |
| M2 | The root hash file of the OS image | a member of the IPSW | `AssetData/boot/Firmware` of the same zip, the file of the identity's `OS` image |
| M3 | The system volume, an APFS container | the `OS` member, a UDIF image | **not in the installer**: its `OS` image is not in the zip, which carries the system as `payloadv2` archives. Taken from the installed `vmlab-ventura` (T2) |
| M4 | The OS cryptex, an APFS container | a member of the IPSW | **not in the installer** as an image. Taken from `cryptex1/current` of `vmlab-ventura`'s folder on the shared Preboot volume, a raw APFS container (4.5 GB) |
| M5 | The agent of MC13 | the build's | the same |

The source of each file: the installer app (`/Applications/Install macOS
Ventura.app`, its `SharedSupport.dmg` attached read-only) for M1 and M2;
the installed system `vmlab-ventura` for M3 and its Preboot for M4.

## The copy (task 2)

- T1. **The route.** m1 reaches helios directly. An unprivileged `smbd`
  of the vmlab account on helios (`10.3.0.2:4911`, allowed from m1's two
  addresses only, one share in `b2911/xfer`, one account with a password
  made for the card) was mounted on m1 with `mount_smbfs` at
  `/tmp/b2911m`. Every file went from m1 to that share and to no other
  machine; zeus was not used.
- T2. **The system volume is encrypted at rest** (`diskutil apfs list`:
  `FileVault: No (Encrypted at rest)`), so a copy of the raw blocks of
  the container gives no readable volume, and the container also holds
  the volumes of 26.6. The volume group was read through APFS instead:
  `hdiutil create` made a UDIF read/write image of 40 GiB (GPT, one APFS
  container) on the share, and `asr restore --source
  /Volumes/vmlab-ventura --target <the image's volume> --erase` (as root)
  replicated the group into it: `Restore completed successfully`. A
  sparse bundle on the share failed (`RPC version wrong`); a UDIF
  read/write image works and stays sparse on helios (26 GB allocated).
  The replica's container has four volumes (System, Data, Preboot,
  Recovery), none encrypted; its system volume says `Sealed: Broken`,
  which the composer does not need, since it seals the volume again
  (`reseal.rs`).
- T3. **The checks**, on helios: each of the five boot files and the
  cryptex is equal by SHA-256 to the digest m1 computed of its source
  (the zip member, the Preboot file) as it sent it. The replica is a
  written target with no source file, so it has no such check; the
  composer's reader and the checker judge it. `SHA256SUMS` of the folder
  was made on helios and is checked by every compose. The SEP firmware
  of 13.7.8 has the size of 13.5's, and is another file.
- T4. **The rate**: about 4 MB/s for the replica over the share, 75
  minutes for 26 GB; the cryptex went faster once alone.

## The reader and the selector (task 3)

- D1. `Version` in `src/template/macos.rs`: `13.5` (the default) or
  `13.7.8`, `parse` refusing another name with the list, `from_env` for
  `VMLAB_MACOS_VERSION`, `folder` (`macos/<version>`) and `from_install`
  (13.7.8). The template build (`prepare`) stays on 13.5.
- D2. `InstallFolder`: the folder's files under fixed names of ours
  (`macos-kernelcache.im4p`, `macos-devicetree.im4p`,
  `macos-static.trustcache`, `macos-sep-firmware.im4p`, the names the
  boot set is sealed under; `os.root_hash`; `system.dmg`;
  `os-cryptex.dmg`) and the list `SHA256SUMS`. `open` refuses a folder
  without its list, a file its list does not name and an absent file, by
  name; `check` compares each file with the list (the two images only in
  a full check). No size or digest of a 13.7.8 file is in the repository:
  the folder carries them. `INSTALL_SET` is `BOOT_SET` without facts, the
  trust cache on the Preboot volume under the folder's own image name.
- D3. `compose_install` reads the system image through
  `disk::user_container` (raw or UDIF, a GPT with one APFS container),
  takes its one volume of the system role, and the cryptex and the root
  hash file from the folder; `compose_disk` and it share
  `compose_container`. `prepare_install` checks the folder, copies the
  boot set beside the disk and composes it.
- D4. The tests: `the_version_selector_defaults_to_13_5_and_takes_13_7_8`,
  `the_install_set_carries_the_sealed_names_and_no_facts`,
  `a_build_from_an_install_folder_runs_through_the_composer` (the system
  image raw and in UDIF; the checker, the system volume, the cryptex's
  cache, the boot set and the root hash file on the Preboot volume, the
  boot volume's seal), `an_install_folder_that_lacks_or_differs_is_refused_by_name`.
  On the user's files, `the_users_restore_image_composes_a_disk_the_checker_accepts`
  composes the install folder with `VMLAB_MACOS_VERSION=13.7.8`
  (`VMLAB_MACOS_DISK` gives its size), and its checks after the compose
  are shared by both versions.

## The boots (task 4)

The disk of R4, a copy-on-write copy a boot, the boot set of the folder,
the harness of b2906 (`mboot.py`, `agent2.py`, the jobs `ps` and
`echo`), vmlab-hv of the card's tip, stop at a panic line or at the time.

| Run | Hello of the agent | `ps` count | End |
|---|---|---|---|
| r1 | 241.9 s | 142 | the time, 900 s, no panic line |
| r2 | 185.0 s | 137 | the time, 600 s, no panic line |
| r3 | 194.8 s | 133 | the time, 600 s, no panic line |

Times are host seconds after the start of the boot. No first stop was
seen, so none is named; the SEP, PMP and GPU work of #2907, #2871 and
#2906 is outside this card.

## Questions for the operator (MC12r)

- Q1. The 13.7.8 folder is not an entry of `hv/apple-assets/MANIFEST.toml`:
  it is a folder made on a Mac by a route, not a file a user downloads,
  and the manifest's check wants each entry's path named in the manual
  and PRD §22.9. O1: leave it out until 13.7.8 is a version users build
  (recommended). O2: an entry for the folder now, with the manual's and
  the PRD's lines.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `5ae1bbd97`,
  `git status --porcelain` of the clean checkout empty. After: see the
  card's result.
- On m1 nothing was written to a volume of 26.6, to `vmlab-ventura` or
  to a recovery container but the mount point `/tmp/b2911m` (removed)
  and two small lists in `/tmp` (removed). The installer's image was
  attached read-only and detached; the replica's image was detached.
- On helios the Apple files are in `/home/vmlab/apple-assets/macos/13.7.8`
  and, while the card ran, in `b2911/xfer` and `b2911/compose`; the share,
  `smbd` and its account are gone, and the composed disk and the runs are
  removed at the end. No VM or daemon of the card is left.
- What left helios and m1: names, counts, sizes, host times, `diskutil`'s
  role, seal and encryption words, `asr`'s progress lines, and equal or
  different for each digest.
- Slips, none in a commit: (S1) a `diskutil apfs list` printed the
  volume identifiers of m1's container into the session. (S2) a listing
  of `cryptex1/current` printed its file names into the session. Neither
  is in this section.

## Sources read (MC12r)

The composer of this repo (`template/macos.rs`,
`apfs/write/disk.rs`, `reseal.rs`, `udif.rs`) and its tests;
`smb/config.rs` of this repo for an unprivileged `smbd`. `hdiutil`,
`asr`, `mount_smbfs`, `diskutil` and `plutil` on m1 were used with their
common options, from memory; no text of them was read. Nothing was
copied.

# MC12s (card #2913): the SEP model on the 13.7.8 disk. Of the answers that 13.5 did not exercise, 13.7.8 exercises two: the credential manager's first 0x0c now has the trace's answer, and the kext deny list's echo, which the real SEP sends, is back, because D3 of MC12q was the load-bound IOKit busy timeout

Card #2913, 2026-12-21, R6 of MC12q (card #2907). Base: `next` at
`fdd3c4937`. Work folder on helios: `b2913`; the trace's structure was
read on zeus by our own scripts in `/home/wil/b2913`, which print endpoint
numbers, types, counts, orders and yes or no answers only (Q35 = O2). By
V6 and MD10 this section holds those, host times and the model's own log:
no data word, no value of an Apple file.

## The result in short

- R1. **The 13.7.8 disk on `next`'s model** (r1 to r5, task 1): 4 of 5
  boots reach the agent, hello at 246.9 s to 269.4 s (median 260.2 s),
  `/bin/echo` exits 0 in each. r5 panics with the IOKit busy timeout at
  106.4 s (stop S1 below).
- R2. **13.7.8 sends on the model what 13.5 sends**, request for request,
  on every endpoint of R6 (the table below), so none of the answers that
  13.5 left untested comes into use: no 0x1c, no second HDCP request, no
  fourth credential request, no 0x24, 0x28 or 0x30, none of the 8 key
  store commands, no biometrics request, no xART fetch. The kernel's
  clients stop at the same requests as 13.5's: the answers carry no data
  (R5 and Q1 of MC12q, K7 of MC12h).
- R3. **The shared memory comes as 0x14 from 13.7.8 too.** The boot set
  is the 13.7.8 folder's (`cmp` of the kernel collection, the SEP
  firmware and the device tree: equal), and the kernel sends 0x14 on the
  model, where it sent 0x1c to the real SEP under the m1n1 hypervisor
  (MC12h T1). The type is not the version's. The model takes both.
- R4. **Two answers differed from the trace, and are fixed** (task 2,
  D1 and D2): the credential manager's answer to its first 0x0c (0x15,
  the most frequent of the trace's; the trace's first is 0x01), and the
  kext deny list's echo of 0x01, which MC12q's D3 left out.
- R5. **D3 of MC12q does not hold.** With the echo of 0x01, three boots
  of 13.5 (e1 to e3) and three of 13.7.8 (x2, x2b, x2c) reach the agent,
  and the kernel sends no 0x06 after it. The IOKit busy timeout at about
  105 s, which MC12q's e1 and i1 took for the echo's, also comes without
  the echo when helios is loaded (r5, load 11; x1, load 12.6).
- R6. **The key store does not go on with a data word of ours** (x3:
  0x10000 in each successful answer, the trace's answers having one of at
  least 0x10000): the kernel sends the same commands as without it.

## The R6 items on 13.7.8 (task 1)

From the model's log of r1 to r5 (`morder.py`, the AP's requests per
endpoint in order) and the trace's order (`order.py` on zeus over
`b2815/raw/sep-mmio.jsonl`, types and counts only):

| R6 item | 13.7.8 on the model sends | The model answered (`next`) | The trace |
|---|---|---|---|
| The shared memory | 0x14, once | 0x6a after boot IMG4 | 0x1c, once (R3) |
| The kext deny list | 0x01, no 0x06 | nothing (D3) | `>` 0x01 `<` 0x01, `>` 0x06 `<` 0x06 |
| HDCP | one 0x00 | 0x00, tag 0 | eight 0x00: 0x00, then 0x08 seven times |
| The credential manager | 0x08, 0x09, 0x0c, then nothing | 0x00, 0x01, 0x15 | 0x08 0x00, 0x09 0x01, 0x0c **0x01**, then 0x08 again (0x43) and 20 more |
| The boot policy | 0x20 15 times | 0x50 each | 0x20 0x50, then 0x28 0x24, then 0x20 and 0x30 alternating |
| The key store | 0x4d, 0x2a, 0x22 twice, then 0x04, 0x19, 0x44 from 159 s (6 of 14 commands) | each with the trace's status | 0x4d, 0x2a, 0x22 twice, then **0x0a, 0x32, 0x48** three times, 0x41, 0x47, 0x10 |
| Secure biometrics | no request | | 60 requests from 7.6 s |
| The xART manager | `>` 0x00 after the SEP's 0x0e | nothing (D2 of MC12q) | `<` 0x0e `>` 0x00, then `<` 0x13 and the fetch |

The commands of the key store that 13.7.8 does not send on the model are
those 13.5 did not: 0x48, 0x32, 0x41, 0x47, 0x10, 0x45, 0x0a and 0x09.
The order of the other endpoints is the trace's up to the request after
which the kernel stops.

## What the trace gives beyond MC12q's F (G)

Read on zeus (`probe.py`, `probe2.py`, `probe3.py`; yes or no and counts):

- G1. Every message of the SEP has a second half whose low word is 0 and
  whose high word is not; every message of the AP has 0 as its second
  half. The high word is no clock (247 rises and 54 falls in 317
  messages, and it does not follow host time). The model sends 0 there.
  What it means is in no text read.
- G2. The key store's successful answers carry 11 distinct data words in
  104 answers; the 31 answers to 0x48 have one word, as have those to
  0x32, 0x44 and 0x47. None is a word of a set-up request of the control
  endpoint. The credential manager's and the boot policy's answers carry
  data 0, and their requests too.

## The stops

- S1. **The IOKit busy timeout under load** (r5, x1): the boot panics at
  about 105 s with the IOKit busy timeout; the console's lines around the
  panic name the NVMe driver among the words of a fixed list. The boot ran
  slow: the boot policy's first request came 78 s after the SEP's first
  message, against 58 s in r1. Load at the end: 11 (r5), 12.6 (x1);
  boots at 6 to 9 reach the agent. This is the busy timeout of MS5c
  (half speed). It is the cause of D3 of MC12q (R5).

## The changes (`sep.rs`; the tests in `sep/tests.rs`)

- D1. `70b8a77a6`: the credential manager answers each type in the
  trace's order (`CREDENTIAL_ORDER`, seven types, the counts of T10),
  past the trace's count with the most frequent answer as before; the
  counts are in the boot's state and its snapshot. Test
  `the_credential_manager_answers_in_the_order_of_the_trace` (the 24
  requests of T10 in the trace's order). On 13.7.8 the first 0x0c now
  gets 0x01; the kernel still sends no fourth request (x1, x1b).
- D2. `f7233e344`: the kext deny list returns 0x01 and 0x06 as they are
  (`SKDL_REQUESTS`, T7), test
  `the_trusted_accessory_and_the_kext_deny_list_return_their_requests`.
- Not changed: HDCP, the boot policy, the key store and secure biometrics
  answer as the trace does the requests that come; the requests the trace
  has and 13.7.8 does not send cannot be checked on the model. The boot
  policy's answers to 0x30 in the trace's order (0x24 twice, 0x20, then
  0x50) were in scratch x1 and are not committed: 13.7.8 sends no 0x30.

## The runs

The 13.7.8 disk composed on helios from the install folder by MC12r's
selector (the checker: 0 violations), the 13.5 disk from the restore
image (0 violations), a copy-on-write copy a boot, 8 vCPUs, 8 GiB,
`com2`, no display, no `gpu`, one boot at a time. The client of MS5e says
`hello` from 8 s and runs `/bin/echo`. x and e runs use scratch switches
of the model (never committed). Times are host seconds from the start of
vmlab-hv; load is helios's 1-minute load at the end.

| Run | Disk | Model | Hello | End | Load |
|---|---|---|---|---|---|
| r1 | 13.7.8 | `next` `fdd3c4937` | 259.8 s | exit 0, no panic | 8.1 |
| r2 | 13.7.8 | `next` | 260.6 s | exit 0, no panic | 8.0 |
| r3 | 13.7.8 | `next` | 246.9 s | exit 0, no panic | 6.9 |
| r4 | 13.7.8 | `next` | 269.4 s | exit 0, no panic | 8.3 |
| r5 | 13.7.8 | `next` | none | IOKit busy timeout, 106.4 s | 11.0 |
| x1 | 13.7.8 | scrd and pnon in the trace's order | none | IOKit busy timeout, 105.3 s | 12.6 |
| x2 | 13.7.8 | the skdl echo | 365.6 s | exit 0, no panic | 9.2 |
| x3 | 13.7.8 | sks data 0x10000 | 318.9 s | exit 0, no panic | 7.6 |
| x1b | 13.7.8 | as x1 | 224.0 s | exit 0, no panic | 7.8 |
| x2b | 13.7.8 | as x2 | 235.0 s | exit 0, no panic | 7.1 |
| x2c | 13.7.8 | as x2 | 241.1 s | exit 0, no panic | 6.8 |
| e1 | 13.5 | as x2 | 268.2 s | exit 0, no panic | 6.8 |
| e2 | 13.5 | as x2 | 271.5 s | exit 0, no panic | 6.9 |
| e3 | 13.5 | as x2 | 182.4 s | exit 0, no panic | 6.6 |
| n1 | 13.5 | `next` | 295.6 s | exit 0, no panic | 8.0 |
| f1 | 13.7.8 | the tip `f7233e344` (D1, D2) | 283.3 s | exit 0, no panic | 7.8 |
| f2 | 13.7.8 | the tip | 300.4 s | exit 0, no panic | 7.9 |
| f3 | 13.7.8 | the tip | 221.4 s | exit 0, no panic | 7.5 |
| f4 | 13.7.8 | the tip | 294.5 s | exit 0, no panic | 7.8 |
| f5 | 13.7.8 | the tip | 189.0 s | exit 0, no panic | 7.4 |

In f1 to f5 the kext deny list answers 0x01 and gets no 0x06, the
credential manager answers 0x08, 0x09 and 0x0c and gets no fourth
request, and the other endpoints send what they sent in r1 to r5.

**The hello times** (task 3): the tip's 13.7.8 boots f1 to f5 had 189.0 s to
300.4 s (median 283.3 s, 5 of 5), `next`'s r1 to r4 246.9 s to 269.4 s. MC12q's 13.5 boots had 237.0 s
to 277.0 s (median 246.6 s), MS5e's 181.6 s to 248.5 s (median 216.0 s),
MC12r's 13.7.8 boots 185.0 s to 241.9 s. The boot rate on `next` was 4
of 5, and the one stop is the load's (S1).

## For the operator

- Q1 (as Q1 of MC12q, K7 of MC12h). 13.7.8 stops at the same requests as
  13.5, so a second kernel gives the model nothing more without what the
  answers carry: the key store's data words and out-of-line buffers, the
  credential manager's and the boot policy's buffers, HDCP's first data
  word, the xART fetch, and the second half of each SEP message (G1).
  The options stay those of K7.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `fdd3c4937`, the
  clean checkout's `git status --porcelain` empty. After: see the card's result.
- The composed disks, the boot sets, the runs and their logs stayed in
  `b2913` on helios and are removed at the end; no VM of the card is
  left. The raw trace stayed in `b2815` on zeus; only the counts and yes
  or no answers above left it. The console was read for the panic line
  and for words of a fixed list in the lines around it, as yes or no.
- No Apple binary was read for code, disassembled or patched (MD2, MD3),
  and no setting turns a check of the guest off (ST5).

## Sources read (MC12s)

None outside the repo: `sep.rs`, sections MC12h, MC12q, MC12r and MS5e of
this report, and the trace's structure through our own scripts.
