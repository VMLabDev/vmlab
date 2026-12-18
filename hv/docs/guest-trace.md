# The guest trace

A debug tool of vmlab-hv for an emulated aarch64 machine (phase macos-m1,
card MC6b, #2702). It answers one question: when the guest takes an
exception, which code ran just before it, what did that code load and
store, and from where. It is for a stop that touches no register and no
device, where the loud log of P2 has nothing to say, such as a data abort
at address 0 inside the kernel.

The trace records addresses and the loaded and stored values of the
running guest. It does not decode or print a word of the guest's code, so
it stays inside MD2 and MD3 of phase macos-m1. The values in a trace of an
Apple guest are run-time data of that guest: the lines stay on the build
host, and a report carries names, offsets and counts only (V6, MD10).

## Turning it on

```
vmlab-hv --machine machine.json --control control.sock --trace <spec>
```

`<spec>` is `key=value` pairs separated by commas. Every key is optional.

| Key | Meaning | Default |
|---|---|---|
| `blocks` | the length of the ring of block start addresses | 64 |
| `loads` | the length of the ring of loads | 64 |
| `stores` | the length of the ring of stores | 32 |
| `class` | the trigger's exception class, ESR bits 31 to 26 | any |
| `far` | the trigger's FAR, a place | any |
| `pc` | the trigger's PC, the instruction that took the exception, a place | any |
| `at` | the block trigger: a block that starts at this place | none |
| `span` | with `at`: the block may start up to this many bytes before the place | 0 |
| `count` | how many matches write the rings | 1 |
| `watch` | a place whose stores each give a line when they happen; may repeat | none |
| `read` | the load trigger: a load that covers this place | none |
| `after` | with `at` or `read`: write the rings this many blocks after the match | 0 |

A place is a number (`0`, `0x1000`) or `<region>+<offset>`
(`__TEXT_EXEC+0x719f8c`). A number takes `0x` and `_`. An unknown key or a
bad number refuses the start. An exception matches when every part of the
trigger that the spec gives matches. With no part, the first synchronous
exception of each vCPU writes the rings, which is rarely useful: give at
least `class`.

`at` is for a stop that is no exception, such as a panic, which the 13.5
kernel reaches without a trap. A block that starts at the place writes the
rings before it runs. A panic's text names its caller, the return address
of the call to `panic`: the call is the last instruction of a block, so
`at=<caller less 4>` with a `span` of some tens of bytes matches the block
that calls. With `at`, an exception writes the rings only when the spec
also gives `class`, `far` or `pc`. (The panic of that kernel does trap
later, inside `panic`, with an undefined instruction, class `0x00`, and
not with a `BRK`: `class=0` catches that, a little after the call.)

`read` is for code whose address is not known, where a text or a cell
that it reads is (card #2739): the format of a line that the kernel
prints, found in the guest's memory, gives the place, and the load of its
first byte matches. The rings are written when the next block starts.
With `after=<n>` they are written n blocks later, so the load ring holds
what the guest read after the match: the names of the properties that a
driver asks for after its start line, up to the one it stops at. `after`
delays the block trigger in the same way. With `read`, as with `at`, an
exception writes the rings only when the spec gives a part of the
exception trigger.

Examples:

- `class=0x25,far=0`: the first data abort from the current level at
  address 0.
- `class=0x25,pc=__TEXT_EXEC+0x719f8c,blocks=4096,loads=8192,stores=4096`:
  the abort at one instruction, with long rings.
- `class=0x25,far=0,watch=__DATA+0x4fd38`: the same, and a line for every
  store to one cell of the kernel's data.
- `at=__TEXT_EXEC+0x2a4b1f8,span=0x80,blocks=20000,loads=30000`: the block
  that calls `panic`, from the caller of a panic's text.
- `read=__PRELINK_TEXT+0x1000,after=150000,blocks=1,loads=250000,stores=0`:
  what the guest loads in the 150000 blocks after it reads one text.

## Regions

A machine names ranges of guest addresses, and the trace writes an address
or a value inside one as `<region>+<offset>`. The apple machine names the
segments of the kernel collection at their slid addresses at each boot
(`apple::kernel_collection::trace_regions`): `__TEXT`, `__PRELINK_TEXT`,
`__DATA_CONST`, `__TEXT_EXEC`, `__PRELINK_INFO`, `__DATA`, `__LINKEDIT`.
The slide is random in each run, and the offsets are not, so two runs
compare. `__TEXT_EXEC+<offset>` is the offset from the `Kernel text exec
base` of a panic. Other machines name no region yet, and their addresses
are absolute. An address outside every region (the heap, a stack, the
copy of the device tree) is absolute too and differs between runs.

## What it writes

The lines go to the log of the run at the level `warn`, from the target
`vmlab_hv_vmm::vcpu::emulated`, each with the prefix `vcpu <n>: guest
trace: `. The regions are logged at `info` from
`vmlab_hv_vmm::guest_trace`. A matching exception writes, in order:

```
trace 1 of 1: exception class 0x25 (ESR 0x96000005) at <pc> from EL<a> to EL<b>, FAR <far>, in block #<n> at <start>
registers: x0 <value> x1 <value> x2 <value> x3 <value>      (8 lines, x0 to x30, after the entry)
the last <k> blocks, oldest first
block #<n> at <start>
the last <k> loads, oldest first
load block #<n> [<address>] <bytes> bytes <value>
the last <k> stores, oldest first
store block #<n> [<address>] <bytes> bytes <value>
end of the trace
```

A block trigger writes the same lines under the head `trace 1 of 1: block
#<n> starts at <start> at EL<a>`, with the registers as they are before
the block runs.

A load trigger writes them under the head `trace 1 of 1: block #<n> at
<start> loads <bytes> bytes at <address>, written before block #<m> at
<start>`, with the registers as they are before block m runs. A delayed
block trigger has the same tail.

A watched place writes `watch: block #<n> at <start> stores <bytes> bytes
<value> at <address>` at the time of the store, at most 4096 lines in a
run.

A block is a straight run of instructions up to a branch. The block number
counts the blocks of the vCPU from the start of the trace, and it ties a
load or a store to the block that made it. A pair load or store of two
registers is one access of 16 bytes: the first register is the low half of
the value.

## How to read one

1. The last block is the one that faulted. Its loads, in the last lines of
   the load ring, give the pointer: the load whose value is the FAR (or
   the FAR less a small offset), and the address it came from.
2. That address is a field of an object, a cell of the kernel's data
   (`__DATA+<offset>`) or a slot of a stack. Search the store ring for the
   last store to it. No store in the ring means it was written earlier
   than the ring reaches, or never: run again with longer rings, or with
   `watch=` on the address when it is in a region.
3. The blocks before the fault name the path by offsets. A function of the
   open XNU source can often be recognised by what its blocks load: a
   kernel reads the names of device-tree properties as strings, and those
   loads pass through the ring. The loads from the copy of the device tree
   that follow a name are that property's value.
4. Compare two runs by offsets only.

`hv/docs/plans/phase-macos-m1/MC6-REPORT.md`, section MC6b, is a worked
case.

## The physical place of an address

The trace has virtual addresses, and a device's log has offsets. To tie a
load to a register, pause the machine while the page tables are as the
traced code used them (right after `end of the trace`, or after the
exception), and ask the control protocol's debug request `read_memory`
for one byte at the virtual address, with the space `virtual` and the
vCPU that wrote the rings. vmlab-hv translates with that vCPU's MMU. An
address of RAM answers with the byte. An address of a device answers with
the error `<physical> is not guest RAM or firmware ROM`, and the number
in it is the physical address. One request for each page of the rings is
enough: the offset in the page is the same on both sides. A tool that
waits for a line of the log to pause must keep the rings below the log's
limit of 64 MiB (the limits at the end of this document), or the line
never comes.

`MC6-REPORT.md`, section MC6k, is a worked case: the load that an
assertion tests is placed at one register of the memory controller.

## The cost

Off, the trace costs a test of an `Option` for each block that the run
loop dispatches, and nothing in compiled code. On, the CPU keeps every
access and runs one block per dispatch: no chaining, no jump cache and no
superblocks, under the JIT and the interpreter alike, so that every block
start is seen. The 13.5 boot reaches its stop after 3 s of host time
without the trace and after 18 s with it. Timing of the guest moves with
it: a race may not show under the trace.

## The code and its tests

- `vmlab-hv-tcg-aarch64/src/trace.rs`: the spec, the rings and the lines.
  `Cpu::set_trace` turns it on and off.
- `trace/tests.rs`: a made-up guest that stores 0 into a cell, loads it and
  loads through it. The interpreter and the JIT give the same lines.
- `vmlab-hv-vmm/src/guest_trace.rs`: the spec of the run and the regions.
  `vcpu/emulated.rs` gives every emulated aarch64 vCPU its trace and
  writes its lines after each run of the vCPU.
- `vmlab-hv/src/main.rs`: `--trace`.

Limits: aarch64 emulated machines only. A KVM machine has no trace. The
triggers are a synchronous exception and a block start: an interrupt
writes nothing. The rings
are per vCPU. The lines go to the log of vmlab-hv, which stops at 64 MiB:
that is about 400,000 lines, so rings that are longer in sum are cut at
their end, where the newest accesses are (card MC6c). A `DC ZVA` is in the store ring as stores of 16 bytes of
zeros.

## Which devices a guest uses

The trace above is for a stop that touches no device. For the opposite
question, which devices an Apple guest uses and when, the apple machine
has three log targets (card #2738, MC6p). They are off by default, hold
no word of the guest's code, and are turned on in `VMLAB_HV_LOG`:

| Target and level | A line for |
|---|---|
| `vmlab_hv_vmm::apple::touch=debug` | the first read and the first write of each 16 KiB page that a device of the machine decodes, with the address and the node of the user's tree that names it |
| `vmlab_hv_devices::apple::aic=debug` | each write of the AIC that unmasks lines, with the line numbers |
| `vmlab_hv_devices::apple::aic=trace`, `vmlab_hv_devices::apple::spmi=trace` | each access of the AIC or of an SPMI controller: offset, size and value |

An access that no device decodes is logged at `info` without them
(`vmlab_hv_vmm::apple`), once for each page. The values in the lines of
an Apple guest stay on the build host, as for the trace.
