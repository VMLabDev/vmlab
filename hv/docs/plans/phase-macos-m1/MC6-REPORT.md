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
- **Q8. The boot nonce hash of AppleImage4.** The kext panics at its start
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
